//! Dashboard HTTP-01 enrollment shares the CLI certificate issuer and renewal worker.
use super::{Manager, Validation, now_seconds, sync_parent};
use rmail_tls::{AcmeConfig, Certificate, RenewalState};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;

use rmail_web::ManagedCertificate;

const DESIRED: &str = "keys/dashboard-acme.json";
const ACTIVE: &str = "dashboard-acme-active.json";

pub fn saved(data: &Path) -> io::Result<Option<AcmeConfig>> {
    read(&data.join(DESIRED))
}

fn read(path: &Path) -> io::Result<Option<AcmeConfig>> {
    match File::open(path) {
        Ok(file) => Ok(Some(serde_json::from_reader(file)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn persist(path: &Path, config: &AcmeConfig) -> io::Result<()> {
    let file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    serde_json::to_writer(&file, config)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    sync_parent(path)
}

fn manager(data: &Path, config: &AcmeConfig) -> io::Result<Manager> {
    let (first, rest) = config
        .hostnames
        .split_first()
        .ok_or_else(|| io::Error::other("Missing ACME hostname"))?;
    let address = config
        .http_challenge_address
        .ok_or_else(|| io::Error::other("Missing HTTP-01 listener"))?;
    Manager::new(data, first, rest, Validation::Http(address), config.staging)
}

pub fn active(data: &Path) -> io::Result<Option<Certificate>> {
    let previous = read(&data.join("keys").join(ACTIVE))?;
    if let Some(config) = &previous
        && let Some(identity) = manager(data, config)?.cached()?
    {
        return Ok(Some(identity));
    }
    // The issuer publishes the PEM before the worker commits its active settings.
    if let Some(requested) = saved(data)?
        && previous.as_ref() != Some(&requested)
    {
        return manager(data, &requested)?.cached();
    }
    Ok(None)
}

pub struct Enrollment {
    data: PathBuf,
    configuration: watch::Sender<Option<AcmeConfig>>,
}

impl Enrollment {
    pub fn open(data: &Path, clients: &mut rmail_web::ClientListeners) -> io::Result<Self> {
        let path = data.join(DESIRED);
        let (configuration, _) = watch::channel(saved(data)?);
        let sender = configuration.clone();
        let directory = data.to_owned();
        clients.enroll_certificate = Some(Arc::new(move |names, address, staging| {
            let (first, rest) = names.split_first().ok_or(rmail_core::Error::Invalid)?;
            if names.len() > 100 || address.port() == 0 {
                return Err(rmail_core::Error::Invalid);
            }
            let manager = Manager::new(&directory, first, rest, Validation::Http(address), staging)
                .map_err(|_| rmail_core::Error::InvalidMailHostname)?;
            let config = AcmeConfig {
                hostnames: manager.hostnames,
                http_challenge_address: Some(address),
                staging,
            };
            let mut error = None;
            sender.send_if_modified(|current| {
                if current.as_ref() == Some(&config) {
                    return false;
                }
                match persist(&path, &config) {
                    Ok(()) => {
                        *current = Some(config);
                        true
                    }
                    Err(e) => {
                        error = Some(e);
                        false
                    }
                }
            });
            if let Some(error) = error {
                tracing::warn!(%error, "Cannot persist dashboard ACME settings");
                return Err(rmail_core::Error::Storage);
            }
            Ok(())
        }));
        Ok(Self {
            data: data.into(),
            configuration,
        })
    }

    pub async fn run(
        self,
        identity: Certificate,
        status: watch::Sender<Option<ManagedCertificate>>,
        mut stop: watch::Receiver<bool>,
    ) -> io::Result<()> {
        let mut settings = self.configuration.subscribe();
        loop {
            let config = settings.borrow_and_update().clone();
            let renewal_stop = stop.clone();
            tokio::select! {
                _ = stop.changed() => return Ok(()),
                _ = settings.changed() => continue,
                result = self.apply(config, &identity, &status, renewal_stop) => return result,
            }
        }
    }

    async fn apply(
        &self,
        config: Option<AcmeConfig>,
        identity: &Certificate,
        status: &watch::Sender<Option<ManagedCertificate>>,
        stop: watch::Receiver<bool>,
    ) -> io::Result<()> {
        let Some(config) = config else {
            return std::future::pending().await;
        };
        let manager = manager(&self.data, &config)?;
        activate(manager, config, identity, status, stop).await
    }
}

pub(super) async fn activate(
    manager: Manager,
    config: AcmeConfig,
    identity: &Certificate,
    status: &watch::Sender<Option<ManagedCertificate>>,
    stop: watch::Receiver<bool>,
) -> io::Result<()> {
    let config = Arc::new(config);
    let (state, feed) = watch::channel(RenewalState::Issuing);
    status.send_replace(Some((config.clone(), feed)));
    loop {
        state.send_replace(RenewalState::Issuing);
        let attempt = async {
            manager.initial().await?;
            persist(&manager.account_file.with_file_name(ACTIVE), &config)?;
            identity.reload(&manager.identity, &manager.identity)
        }
        .await;
        match attempt {
            Ok(_) => break,
            Err(error) => {
                tracing::warn!(%error, "ACME enrollment failed; retrying in one hour");
                state.send_replace(RenewalState::Retry {
                    at: now_seconds() + 3600,
                });
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
        }
    }
    manager.renew(identity.clone(), state, stop).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_recovers_the_issued_chain_before_activation_metadata_is_published() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path();
        for directory in ["keys", "certificates"] {
            std::fs::create_dir(root.join(directory)).unwrap();
        }
        let previous = AcmeConfig {
            hostnames: vec!["old.example.org".into()],
            http_challenge_address: Some("127.0.0.1:8080".parse().unwrap()),
            staging: true,
        };
        let requested = AcmeConfig {
            hostnames: vec!["new.example.org".into()],
            ..previous.clone()
        };
        persist(&root.join(DESIRED), &requested).unwrap();
        let pem = manager(root, &requested).unwrap().identity;
        let issue = |names: Vec<String>| {
            let cert = rcgen::generate_simple_self_signed(names).unwrap();
            std::fs::write(&pem, cert.cert.pem() + &cert.signing_key.serialize_pem()).unwrap();
        };
        issue(requested.hostnames.clone());
        // First issuance can be interrupted before there is an active marker.
        assert_eq!(
            active(root).unwrap().unwrap().dns_names().unwrap(),
            requested.hostnames
        );
        persist(&root.join("keys").join(ACTIVE), &previous).unwrap();
        // The CA environment shares one PEM across successive hostname changes.
        assert_eq!(
            active(root).unwrap().unwrap().dns_names().unwrap(),
            requested.hostnames
        );
        issue(previous.hostnames.clone());
        assert_eq!(
            active(root).unwrap().unwrap().dns_names().unwrap(),
            previous.hostnames
        );
        issue(vec!["unrelated.example.org".into()]);
        assert!(active(root).unwrap().is_none());
    }

    #[test]
    fn settings_survive_restart_and_identical_submissions_are_idempotent() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(data.path().join("keys")).unwrap();
        let mut clients = rmail_web::ClientListeners::default();
        let worker = Enrollment::open(data.path(), &mut clients).unwrap();
        let mut changes = worker.configuration.subscribe();
        let enroll = clients.enroll_certificate.unwrap();
        let address = "127.0.0.1:8080".parse().unwrap();
        assert!(enroll(vec!["127.0.0.1".into()], address, true).is_err());
        assert!(saved(data.path()).unwrap().is_none());
        enroll(
            vec!["MAIL.example.org".into(), "mail.example.org".into()],
            address,
            true,
        )
        .unwrap();
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        enroll(vec!["mail.example.org".into()], address, true).unwrap();
        assert!(!changes.has_changed().unwrap());
        let config = saved(data.path()).unwrap().unwrap();
        assert_eq!(config.hostnames, ["mail.example.org"]);
        assert_eq!(config.http_challenge_address, Some(address));
        assert!(config.staging);
        let mut restarted = rmail_web::ClientListeners::default();
        let worker = Enrollment::open(data.path(), &mut restarted).unwrap();
        assert!(worker.configuration.borrow().as_ref() == Some(&config));
        persist(&data.path().join("keys").join(ACTIVE), &config).unwrap();
        assert!(active(data.path()).unwrap().is_none());
    }
}
