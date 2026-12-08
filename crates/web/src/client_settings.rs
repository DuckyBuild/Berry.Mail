use super::{Api, token, work};
use axum::{Extension, Json, extract::State, http::HeaderMap};
use rmail_core::{MailCore, Store};
use serde::Serialize;
use std::net::SocketAddr;

type BackupExport = std::sync::Arc<
    dyn Fn(Option<rmail_core::BackupScope<'_>>) -> rmail_core::Result<std::fs::File> + Send + Sync,
>;

pub type ManagedCertificate = (
    std::sync::Arc<rmail_tls::AcmeConfig>,
    tokio::sync::watch::Receiver<rmail_tls::RenewalState>,
);
type EnrollCertificate =
    std::sync::Arc<dyn Fn(Vec<String>, SocketAddr, bool) -> rmail_core::Result<()> + Send + Sync>;

#[derive(Clone, Default)]
pub struct ClientListeners {
    pub encrypted_export: Option<BackupExport>,
    pub backup_activity: Option<tokio::sync::watch::Receiver<rmail_core::BackupActivity>>,
    pub scheduled_backup_recipient: Option<String>,
    pub cli_backup_schedule: Option<rmail_core::BackupSchedule>,
    pub acme: Option<ManagedCertificate>,
    pub dashboard_acme: Option<tokio::sync::watch::Receiver<Option<ManagedCertificate>>>,
    pub enroll_certificate: Option<EnrollCertificate>,
    pub outbound: Option<std::sync::Arc<rmail_queue::Routes>>,
    pub delivery: std::sync::Arc<rmail_core::DeliveryModes>,
    pub mail_certificate: Option<rmail_tls::Certificate>,
    pub(super) inbound_smtp: Option<BoundListener>,
    imap: Vec<Listener>,
    submission: Vec<Listener>,
}

#[derive(Clone, Copy, Serialize)]
pub(super) struct BoundListener {
    port: u16,
    loopback: bool,
}

#[derive(Serialize)]
pub(super) struct ClientListenerStatus {
    #[serde(flatten)]
    bound: BoundListener,
    implicit_tls: bool,
}

#[derive(Serialize)]
pub(super) struct ClientServiceStatus {
    imap: Vec<ClientListenerStatus>,
    submission: Vec<ClientListenerStatus>,
}

#[derive(Clone, Serialize)]
struct Listener {
    port: u16,
    implicit_tls: bool,
    local_host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bound_host: Option<String>,
}
#[derive(Serialize)]
struct Endpoint {
    #[serde(flatten)]
    listener: Listener,
    hostname: Option<String>,
    mail_tls: Option<super::mail_tls::MailTls>,
}

impl Listener {
    fn bound(address: SocketAddr, implicit_tls: bool) -> Self {
        let ip = address.ip().to_canonical();
        Self {
            port: address.port(),
            implicit_tls,
            local_host: ip.is_loopback().then(|| ip.to_string()),
            bound_host: (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string()),
        }
    }
    fn endpoint(
        mut self,
        domain_host: Option<&str>,
        cert: Option<&rmail_tls::Certificate>,
    ) -> Endpoint {
        if let Some(cert) = cert {
            self.use_certificate_name(cert);
        }
        let mut hostname = self
            .local_host
            .as_deref()
            .or(domain_host)
            .or(self.bound_host.as_deref());
        let mut mail_tls = hostname.map(|host| super::mail_tls::MailTls::inspect(cert, host));
        if let (
            Some(bound),
            Some(super::mail_tls::MailTls::Active {
                hostname_matches: false,
                ..
            }),
        ) = (self.bound_host.as_deref(), &mail_tls)
            && hostname != Some(bound)
        {
            let bound_tls = super::mail_tls::MailTls::inspect(cert, bound);
            if matches!(
                bound_tls,
                super::mail_tls::MailTls::Active {
                    hostname_matches: true,
                    ..
                }
            ) {
                hostname = Some(bound);
                mail_tls = Some(bound_tls);
            }
        }
        Endpoint {
            hostname: hostname.map(str::to_owned),
            mail_tls,
            listener: self,
        }
    }
    fn use_certificate_name(&mut self, cert: &rmail_tls::Certificate) {
        let Some(ip @ ("127.0.0.1" | "::1")) = self.local_host.as_deref() else {
            return;
        };
        if matches!(cert.inspect_hostname(ip), Ok((_, false)))
            && matches!(cert.inspect_hostname("localhost"), Ok((_, true)))
        {
            self.local_host = Some("localhost".into());
        }
    }
}
impl ClientListeners {
    pub(super) fn client_service_status(&self) -> ClientServiceStatus {
        let statuses = |rows: &[Listener]| {
            rows.iter()
                .map(|row| ClientListenerStatus {
                    bound: BoundListener {
                        port: row.port,
                        loopback: row.local_host.is_some(),
                    },
                    implicit_tls: row.implicit_tls,
                })
                .collect()
        };
        ClientServiceStatus {
            imap: statuses(&self.imap),
            submission: statuses(&self.submission),
        }
    }

    pub fn inbound(&mut self, address: SocketAddr) {
        self.inbound_smtp = Some(BoundListener {
            port: address.port(),
            loopback: address.ip().to_canonical().is_loopback(),
        });
    }
    pub fn imap(&mut self, address: SocketAddr, implicit_tls: bool) {
        self.imap.push(Listener::bound(address, implicit_tls));
    }
    pub fn submission(&mut self, address: SocketAddr, implicit_tls: bool) {
        self.submission.push(Listener::bound(address, implicit_tls));
    }
}

pub(super) async fn settings<S: Store>(
    State(core): State<MailCore<S>>,
    Extension(listeners): Extension<ClientListeners>,
    headers: HeaderMap,
) -> Api<Json<serde_json::Value>> {
    let session = token(&headers)?;
    work(move || {
        let (email, hostname) = core.client_identity(&session)?;
        let quota = core.mailbox_quota(&session)?;
        let app_password_required = core.two_factor_enabled(&session)?;
        let endpoints = |rows: Vec<Listener>| {
            rows.into_iter()
                .map(|listener| {
                    listener.endpoint(hostname.as_deref(), listeners.mail_certificate.as_ref())
                })
                .collect::<Vec<_>>()
        };
        Ok(Json(serde_json::json!({"email":email,"hostname":hostname, "app_password_required":app_password_required,
            "storage":{"used":quota.used.to_string(),"limit":quota.limit.map(|n| n.to_string())},
            "imap":endpoints(listeners.imap),"submission":endpoints(listeners.submission)})))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn network_endpoint_reports_certificate_for_the_recommended_host() {
        let dir = tempfile::tempdir().unwrap();
        let identity = rmail_tls::LocalIdentity::load(dir.path()).unwrap();
        let listener = Listener::bound("0.0.0.0:993".parse().unwrap(), true);
        let endpoint = listener
            .clone()
            .endpoint(Some("mail.example.org"), Some(&identity.certificate));
        assert_eq!(endpoint.hostname.as_deref(), Some("mail.example.org"));
        assert!(matches!(
            endpoint.mail_tls,
            Some(super::super::mail_tls::MailTls::Active {
                hostname_matches: false,
                ..
            })
        ));
        let missing = listener.endpoint(None, Some(&identity.certificate));
        assert!(missing.hostname.is_none() && missing.mail_tls.is_none());
    }
    #[test]
    fn explicit_bind_uses_a_certified_ip_when_the_domain_name_is_uncovered() {
        let dir = tempfile::tempdir().unwrap();
        let identity = rcgen::generate_simple_self_signed(vec![
            "100.64.0.5".into(),
            "mail.example.org".into(),
        ])
        .unwrap();
        let chain = dir.path().join("chain.pem");
        let key = dir.path().join("key.pem");
        std::fs::write(&chain, identity.cert.pem()).unwrap();
        std::fs::write(&key, identity.signing_key.serialize_pem()).unwrap();
        let certificate = rmail_tls::Certificate::load(&chain, &key).unwrap();
        for (address, domain, expected, matches) in [
            ("100.64.0.5:1993", "mail.example.net", "100.64.0.5", true),
            (
                "100.64.0.5:1993",
                "mail.example.org",
                "mail.example.org",
                true,
            ),
            (
                "100.64.0.6:1993",
                "mail.example.net",
                "mail.example.net",
                false,
            ),
        ] {
            let endpoint = Listener::bound(address.parse().unwrap(), true)
                .endpoint(Some(domain), Some(&certificate));
            assert_eq!(endpoint.hostname.as_deref(), Some(expected));
            assert!(
                matches!(endpoint.mail_tls, Some(super::super::mail_tls::MailTls::Active { hostname_matches, .. }) if hostname_matches == matches)
            );
        }
    }
    #[test]
    fn inbound_status_excludes_submission_and_preserves_the_bound_port_and_scope() {
        let mut listeners = ClientListeners::default();
        listeners.submission("0.0.0.0:465".parse().unwrap(), true);
        assert!(listeners.inbound_smtp.is_none());
        for (address, local) in [
            ("[::ffff:127.0.0.1]:2525", true),
            ("100.64.0.5:2525", false),
            ("[::]:2525", false),
        ] {
            listeners.inbound(address.parse().unwrap());
            let inbound = listeners.inbound_smtp.unwrap();
            assert_eq!(inbound.port, 2525);
            assert_eq!(inbound.loopback, local);
        }
    }

    #[test]
    fn starttls_and_network_binds_are_distinct_from_loopback() {
        let mut listeners = ClientListeners::default();
        listeners.submission("0.0.0.0:1587".parse().unwrap(), false);
        listeners.imap("[::1]:1993".parse().unwrap(), true);
        let smtp = &listeners.submission[0];
        assert_eq!(smtp.port, 1587);
        assert!(!smtp.implicit_tls);
        assert!(smtp.local_host.is_none());
        assert!(smtp.bound_host.is_none());
        listeners.imap("100.64.0.1:1993".parse().unwrap(), true);
        assert_eq!(listeners.imap[1].bound_host.as_deref(), Some("100.64.0.1"));
        let snapshot = serde_json::to_value(listeners.client_service_status()).unwrap();
        assert_eq!(
            snapshot,
            serde_json::json!({
                "submission": [{"port": 1587, "loopback": false, "implicit_tls": false}],
                "imap": [
                    {"port": 1993, "loopback": true, "implicit_tls": true},
                    {"port": 1993, "loopback": false, "implicit_tls": true}
                ]
            })
        );
        let mapped = Listener::bound("[::ffff:127.0.0.1]:993".parse().unwrap(), true);
        assert_eq!(mapped.local_host.as_deref(), Some("127.0.0.1"));
        assert!(mapped.bound_host.is_none());
        assert_eq!(listeners.imap[0].local_host.as_deref(), Some("::1"));
    }
}
