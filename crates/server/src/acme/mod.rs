mod dns;
pub mod enrollment;
mod http;

use instant_acme::{
    Account, AccountBuilder, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt,
    NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use rmail_tls::{Certificate, CertificateValidity, RenewalState};
use std::{
    fs,
    io::{self, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;
use tokio::{net::TcpListener, sync::watch};

pub enum Validation {
    Http(SocketAddr),
    Dns(PathBuf),
}

enum Responder {
    Http(SocketAddr),
    Dns(dns::Hook),
}

pub struct Manager {
    hostnames: Vec<String>,
    responder: Responder,
    directory: String,
    #[cfg(test)]
    root: Option<PathBuf>,
    account_file: PathBuf,
    identity: PathBuf,
    temporary: PathBuf,
}

impl Manager {
    pub fn new(
        data: &Path,
        hostname: &str,
        other_names: &[String],
        validation: Validation,
        staging: bool,
    ) -> io::Result<Self> {
        let mut hostnames = Vec::new();
        for name in std::iter::once(hostname).chain(other_names.iter().map(String::as_str)) {
            if !rmail_core::valid_hostname(name)
                || !name.contains('.')
                || name.parse::<std::net::IpAddr>().is_ok()
            {
                return Err(io::Error::other(
                    "ACME requires fully qualified DNS hostnames",
                ));
            }
            hostnames.push(name.to_ascii_lowercase());
        }
        hostnames.sort_unstable();
        hostnames.dedup();
        let (mode, ca) = if staging {
            ("staging", LetsEncrypt::Staging)
        } else {
            ("production", LetsEncrypt::Production)
        };
        Ok(Self {
            hostnames,
            responder: match validation {
                Validation::Http(address) => Responder::Http(address),
                Validation::Dns(path) => Responder::Dns(dns::Hook::new(path, data)?),
            },
            directory: ca.url().to_owned(),
            #[cfg(test)]
            root: None,
            account_file: data.join("keys").join(format!("acme-{mode}.json")),
            identity: data.join("certificates").join(format!("acme-{mode}.pem")),
            temporary: data.join("temporary"),
        })
    }

    pub fn hostnames(&self) -> &[String] {
        &self.hostnames
    }

    fn cached(&self) -> io::Result<Option<Certificate>> {
        if !self.identity.try_exists()? {
            return Ok(None);
        }
        let identity = Certificate::load(&self.identity, &self.identity)?;
        Ok(
            (identity.dns_names()? == self.hostnames && identity.validate_dates().is_ok())
                .then_some(identity),
        )
    }

    pub async fn initial(&self) -> io::Result<Certificate> {
        if let Some(identity) = self.cached()? {
            return Ok(identity);
        }
        self.issue().await?;
        Certificate::load(&self.identity, &self.identity)
    }

    async fn account(&self, builder: AccountBuilder) -> io::Result<Account> {
        match fs::File::open(&self.account_file) {
            Ok(file) => builder
                .from_credentials(serde_json::from_reader(file)?)
                .await
                .map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let (account, credentials) = builder
                    .create(
                        &NewAccount {
                            contact: &[],
                            terms_of_service_agreed: true,
                            only_return_existing: false,
                        },
                        self.directory.to_owned(),
                        None,
                    )
                    .await
                    .map_err(io::Error::other)?;
                let file = NamedTempFile::new_in(&self.temporary)?;
                serde_json::to_writer(&file, &credentials)?;
                file.as_file().sync_all()?;
                file.persist_noclobber(&self.account_file)?;
                sync_parent(&self.account_file)?;
                Ok(account)
            }
            Err(e) => Err(e),
        }
    }

    async fn issue(&self) -> io::Result<()> {
        #[cfg(test)]
        let builder = match &self.root {
            Some(path) => Account::builder_with_root(path),
            None => Account::builder(),
        };
        #[cfg(not(test))]
        let builder = Account::builder();
        let builder = builder.map_err(io::Error::other)?;
        if let Responder::Dns(hook) = &self.responder {
            hook.cleanup().await?;
        }
        let result = tokio::time::timeout(Duration::from_secs(600), self.order(builder))
            .await
            .map_err(io::Error::from)
            .and_then(|result| result);
        if let Responder::Dns(hook) = &self.responder {
            if let Err(error) = hook.cleanup().await {
                tracing::warn!(%error, "ACME DNS cleanup remains pending");
            }
        }
        result
    }

    async fn order(&self, builder: AccountBuilder) -> io::Result<()> {
        let account = self.account(builder).await?;
        let identifiers: Vec<_> = self
            .hostnames
            .iter()
            .cloned()
            .map(Identifier::Dns)
            .collect();
        let mut order = account
            .new_order(&NewOrder::new(&identifiers))
            .await
            .map_err(io::Error::other)?;
        let mut challenges = tokio::task::JoinSet::new();
        let (routes, reader) = watch::channel(Vec::new());
        let mut authorizations = order.authorizations();
        while let Some(next) = authorizations.next().await {
            let mut auth = next.map_err(io::Error::other)?;
            match auth.status {
                AuthorizationStatus::Valid => continue,
                AuthorizationStatus::Pending => {}
                _ => return Err(io::Error::other("ACME authorization unavailable")),
            }
            let kind = match self.responder {
                Responder::Http(_) => ChallengeType::Http01,
                Responder::Dns(_) => ChallengeType::Dns01,
            };
            let mut challenge = auth
                .challenge(kind)
                .ok_or_else(|| io::Error::other("Selected ACME challenge unavailable"))?;
            let host = challenge.identifier().to_string().to_ascii_lowercase();
            if !self.hostnames.contains(&host) {
                return Err(io::Error::other("Unexpected ACME authorization hostname"));
            }
            match &self.responder {
                Responder::Dns(hook) => {
                    hook.present(&host, challenge.key_authorization().dns_value())
                        .await?
                }
                Responder::Http(address) => {
                    let responder = http::Challenge::new(
                        &host,
                        &challenge.token,
                        challenge.key_authorization().as_str(),
                    );
                    routes.send_modify(|pending| pending.push(responder));
                    if challenges.is_empty() {
                        let listener = TcpListener::bind(address).await?;
                        tracing::info!(address=%listener.local_addr()?, "Serving ACME HTTP-01 challenges");
                        challenges.spawn(http::serve(listener, reader.clone()));
                    }
                }
            }
            challenge.set_ready().await.map_err(io::Error::other)?;
        }
        let retry = RetryPolicy::new().timeout(Duration::from_secs(240));
        let state = tokio::select! {
            result = order.poll_ready(&retry) => result.map_err(io::Error::other)?,
            Some(result) = challenges.join_next(), if !challenges.is_empty() => {
                result??;
                return Err(io::Error::other("ACME validation listener stopped"));
            }
        };
        drop(challenges);
        if state != OrderStatus::Ready {
            return Err(io::Error::other("ACME order did not become ready"));
        }
        let key = order.finalize().await.map_err(io::Error::other)?;
        let chain = order
            .poll_certificate(&retry)
            .await
            .map_err(io::Error::other)?;
        let mut staged = NamedTempFile::new_in(&self.temporary)?;
        writeln!(staged, "{chain}")?;
        staged.write_all(key.as_bytes())?;
        staged.as_file().sync_all()?;
        let next = Certificate::load(staged.path(), staged.path())?;
        next.validate_dates()?;
        let validity = next.validity()?;
        if next.dns_names()? != self.hostnames {
            return Err(io::Error::other("ACME returned an unusable certificate"));
        }
        staged.persist(&self.identity)?;
        sync_parent(&self.identity)?;
        tracing::info!(hostnames=?self.hostnames, expires_at=validity.expires_at,"ACME certificate saved");
        Ok(())
    }

    pub async fn renew(
        self,
        identity: Certificate,
        status: watch::Sender<RenewalState>,
        mut stop: watch::Receiver<bool>,
    ) -> io::Result<()> {
        loop {
            let validity = identity.validity()?;
            status.send_replace(RenewalState::Scheduled {
                at: renewal_time(&validity),
            });
            let remaining = until_renewal(&validity, now_seconds());
            let mut check = Duration::from_secs(86400);
            if !remaining.is_zero()
                && let Responder::Dns(hook) = &self.responder
            {
                tokio::select! {
                    _ = stop.changed() => return Ok(()),
                    result = hook.cleanup() => if let Err(error) = result {
                        tracing::warn!(%error, "Pending ACME DNS cleanup will retry in one hour");
                        check = Duration::from_secs(3600);
                    }
                }
            }
            tokio::select! {
                _ = stop.changed() => return Ok(()),
                _ = tokio::time::sleep(remaining.min(check)) => {}
            }
            if !until_renewal(&identity.validity()?, now_seconds()).is_zero() {
                continue;
            }
            status.send_replace(RenewalState::Renewing);
            let renewal = async {
                self.issue().await?;
                identity.reload(&self.identity, &self.identity)
            };
            tokio::select! {
                _ = stop.changed() => return Ok(()),
                result = renewal => if let Err(error) = result {
                    status.send_replace(RenewalState::Retry { at: now_seconds()+3600 });
                    tracing::warn!(%error, "ACME renewal failed; retrying in one hour");
                    tokio::select! {
                        _ = stop.changed() => return Ok(()),
                        _ = tokio::time::sleep(Duration::from_secs(3600)) => {}
                    }
                }
            }
        }
    }
}

pub fn renewal_time(validity: &CertificateValidity) -> i64 {
    let margin = (validity.expires_at - validity.not_before) / 3;
    validity.expires_at - margin
}

fn until_renewal(validity: &CertificateValidity, now: i64) -> Duration {
    Duration::from_secs((renewal_time(validity) - now).max(0) as u64)
}

fn sync_parent(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(path.parent().unwrap())?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn now_seconds() -> i64 {
    chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()).timestamp()
}

#[cfg(test)]
mod tests;
