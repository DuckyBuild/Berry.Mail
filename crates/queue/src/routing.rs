use super::{Relay, begin_data, reply_code, send_body, temporary_failure};
use mail_send::{SmtpClient, smtp::AssertReply};
use rmail_core::{DeliveryJob, DeliveryOutcome, valid_hostname};
use rmail_dns::{MailDns, RoutingError};
use std::{collections::BTreeMap, fs::File, io, net::SocketAddr, sync::OnceLock, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::OnceCell,
    time::{Instant, timeout_at},
};
use tokio_rustls::TlsConnector;

enum MxGreeting {
    Ready(SmtpClient<Box<dyn MailStream>>, Option<usize>),
    MailRefused(DeliveryOutcome),
}

pub enum Route {
    Direct,
    Relay(Relay),
}

impl Route {
    fn mode(&self) -> rmail_core::DeliveryMode {
        match self {
            Self::Direct => rmail_core::DeliveryMode::DirectMx,
            Self::Relay(_) => rmail_core::DeliveryMode::Relay,
        }
    }
}

/// The envelope sender is authorized by Mail Core before the job is enqueued.
pub struct Routes {
    pub(crate) hostname: String,
    default: Route,
    overrides: BTreeMap<String, Route>,
    dns: OnceCell<MailDns>,
    connector: OnceLock<TlsConnector>,
    mx_port: u16,
}
impl Routes {
    pub fn new(hostname: String, default: Route) -> io::Result<Self> {
        if !valid_hostname(&hostname) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid sending hostname",
            ));
        }
        Ok(Self {
            hostname,
            default,
            overrides: BTreeMap::new(),
            dns: OnceCell::new(),
            connector: OnceLock::new(),
            mx_port: 25,
        })
    }
    pub fn set_domain(&mut self, domain: &str, route: Route) -> io::Result<()> {
        let domain = domain.trim_end_matches('.').to_ascii_lowercase();
        if !valid_hostname(&domain) || self.overrides.contains_key(&domain) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid or duplicate sender domain",
            ));
        }
        self.overrides.insert(domain, route);
        Ok(())
    }

    pub fn delivery_modes(&self) -> rmail_core::DeliveryModes {
        rmail_core::DeliveryModes {
            default_delivery: self.default.mode(),
            domain_delivery: self
                .overrides
                .iter()
                .map(|(domain, route)| (domain.clone(), route.mode()))
                .collect(),
        }
    }

    fn route_for_domain(&self, domain: Option<&str>) -> &Route {
        domain
            .and_then(|name| self.overrides.get(&name.to_ascii_lowercase()))
            .unwrap_or(&self.default)
    }

    pub async fn test_relay(&self, domain: Option<&str>) -> io::Result<()> {
        let domain = domain.map(|name| name.strip_suffix('.').unwrap_or(name));
        if domain.is_some_and(|name| !valid_hostname(name)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid sender domain",
            ));
        }
        match self.route_for_domain(domain) {
            Route::Relay(relay) => relay.test_connection().await,
            Route::Direct => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Selected route uses direct MX delivery",
            )),
        }
    }

    pub(crate) async fn deliver(
        &self,
        job: &DeliveryJob,
        file: File,
        signature: &str,
    ) -> DeliveryOutcome {
        match self.route_for_domain(job.sender.rsplit_once('@').map(|(_, domain)| domain)) {
            Route::Relay(relay) => relay.deliver(job, file, signature).await,
            Route::Direct => match self
                .direct_session(job, super::message_size(&file, signature))
                .await
            {
                Ok(session) => send_body(session, file, signature).await,
                Err(outcome) => outcome,
            },
        }
    }

    async fn direct_session(
        &self,
        job: &DeliveryJob,
        size: Option<u64>,
    ) -> Result<(SmtpClient<Box<dyn MailStream>>, super::Permit), DeliveryOutcome> {
        let Some((_, domain)) = job.recipient.rsplit_once('@') else {
            return Err(routing_failure(1, 3));
        };
        let deadline = Instant::now() + Duration::from_secs(600);
        let lookup = async {
            let dns = self
                .dns
                .get_or_try_init(|| async { tokio::task::spawn_blocking(MailDns::system).await? })
                .await
                .map_err(|_| RoutingError::Temporary)?;
            let hosts = dns.exchanges(domain, &self.hostname).await?;
            Ok((dns, hosts))
        };
        let (dns, hosts) = match timeout_at(deadline, lookup).await {
            Ok(Ok(result)) => result,
            Ok(Err(RoutingError::NoMail)) => return Err(routing_failure(1, 10)),
            Ok(Err(RoutingError::UnknownDomain)) => return Err(routing_failure(1, 2)),
            Ok(Err(RoutingError::Loop)) => return Err(routing_failure(4, 6)),
            Ok(Err(RoutingError::Temporary)) | Err(_) => {
                return Err(DeliveryOutcome::Temporary(None));
            }
        };
        let mut last_failure = DeliveryOutcome::Temporary(None);
        let mut refusal = None;
        let mut retry = false;
        for host in hosts {
            let addresses = match timeout_at(deadline, dns.addresses(&host)).await {
                Ok(Ok(addresses)) if !addresses.is_empty() => addresses,
                Ok(_) => {
                    retry = true;
                    continue;
                }
                Err(_) => return Err(last_failure),
            };
            for ip in addresses {
                let remote = SocketAddr::new(ip, self.mx_port);
                if Instant::now() >= deadline {
                    return Err(last_failure);
                }
                let (client, limit) = match timeout_at(deadline, self.connect(remote, &host)).await
                {
                    Ok(Ok(MxGreeting::Ready(client, limit))) => (client, limit),
                    Ok(Ok(MxGreeting::MailRefused(outcome))) => {
                        refusal = Some(outcome);
                        last_failure = DeliveryOutcome::Temporary(Some(521));
                        continue;
                    }
                    Err(_) => return Err(last_failure),
                    Ok(Err(error)) => {
                        // A greeting or TLS negotiation failure applies to this exchange.
                        retry = true;
                        if reply_code(&error).is_some() {
                            last_failure = temporary_failure(&error);
                        }
                        continue;
                    }
                };
                // The MX discovery budget ends once connected. SMTP commands
                // retain their own deadlines for a slow but responsive peer.
                match begin_data(client, job, size, limit, false).await {
                    Ok(session) => return Ok(session),
                    Err(
                        outcome @ DeliveryOutcome::PermanentWithStatus {
                            code: None,
                            subject: 3,
                            detail: 4,
                        },
                    ) => {
                        // A fixed EHLO limit applies only to this MX.
                        refusal = Some(outcome);
                    }
                    Err(DeliveryOutcome::Temporary(None)) => retry = true,
                    Err(
                        outcome @ (DeliveryOutcome::Temporary(Some(_))
                        | DeliveryOutcome::TemporaryWithStatus { .. }),
                    ) => {
                        retry = true;
                        last_failure = outcome;
                    }
                    Err(outcome) => return Err(outcome),
                }
            }
        }
        // A greeting refusal or fixed SIZE limit describes only one exchange.
        if !retry && let Some(outcome) = refusal {
            return Err(outcome);
        }
        Err(last_failure)
    }

    async fn connect(&self, remote: SocketAddr, host: &str) -> mail_send::Result<MxGreeting> {
        let timeout = Duration::from_secs(30);
        let mut client = SmtpClient::connect(remote, timeout).await?;
        // A busy MX may delay its banner after accepting TCP (RFC 5321 section 4.5.3.2.1).
        let greeting = tokio::time::timeout(Duration::from_secs(300), client.read())
            .await
            .map_err(|_| mail_send::Error::Timeout)??;
        if greeting.code == 521 {
            return Ok(MxGreeting::MailRefused(super::smtp_failure(
                mail_send::Error::UnexpectedReply(greeting),
            )));
        }
        greeting.assert_code(220)?;
        let mut capabilities = match client.ehlo(&self.hostname).await {
            Ok(capabilities) => capabilities,
            Err(mail_send::Error::UnexpectedReply(reply))
                if matches!(reply.code, 500 | 502 | 504) =>
            {
                client
                    .cmd(format!("HELO {}\r\n", self.hostname))
                    .await?
                    .assert_code(250)?;
                Default::default()
            }
            Err(error) => return Err(error),
        };
        let stream: Box<dyn MailStream> = if capabilities.has_capability(smtp_proto::EXT_START_TLS)
        {
            if self.connector.get().is_none() {
                let tls =
                    mail_send::smtp::tls::build_tls_connector(false).map_err(io::Error::other)?;
                let _ = self.connector.set(tls);
            }
            let mut client = client
                .start_tls(
                    self.connector.get().expect("initialized TLS connector"),
                    host,
                )
                .await?;
            capabilities = client.ehlo(&self.hostname).await?;
            Box::new(client.stream)
        } else {
            Box::new(client.stream)
        };
        Ok(MxGreeting::Ready(
            SmtpClient { stream, timeout },
            super::advertised_limit(&capabilities),
        ))
    }
}
// No SMTP peer has replied when local address validation or MX resolution fails.
fn routing_failure(subject: u8, detail: u8) -> DeliveryOutcome {
    DeliveryOutcome::PermanentWithStatus {
        code: None,
        subject,
        detail,
    }
}

trait MailStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> MailStream for T {}

#[cfg(test)]
mod tests;
