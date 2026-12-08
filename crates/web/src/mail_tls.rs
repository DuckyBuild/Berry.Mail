#[derive(serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(super) enum MailTls {
    Inactive,
    Unavailable,
    Active {
        validity: rmail_tls::CertificateValidity,
        hostname_matches: bool,
    },
}

impl MailTls {
    pub(super) fn inspect(cert: Option<&rmail_tls::Certificate>, host: &str) -> Self {
        match cert {
            None => Self::Inactive,
            Some(cert) => match cert.inspect_hostname(host) {
                Ok((validity, hostname_matches)) => Self::Active {
                    validity,
                    hostname_matches,
                },
                Err(_) => Self::Unavailable,
            },
        }
    }
}
