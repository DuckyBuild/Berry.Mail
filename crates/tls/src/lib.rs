//! Shared TLS server configuration for mail and web listeners.
mod acme;
pub use acme::{AcmeConfig, RenewalState};
mod local;
mod validity;
pub use local::LocalIdentity;
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    server::{ClientHello, ResolvesServerCert},
    sign::CertifiedKey,
};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, RwLock},
};
pub use validity::{CertificateValidity, ValidityStatus};
use x509_parser::{certificate::X509Certificate, prelude::FromDer};

#[derive(Debug)]
struct ActiveKey(RwLock<Arc<CertifiedKey>>);

impl ResolvesServerCert for ActiveKey {
    fn resolve(&self, _: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.0.read().ok().map(|key| Arc::clone(&key))
    }
}

#[derive(Clone)]
pub struct Certificate {
    config: Arc<ServerConfig>,
    active: Arc<ActiveKey>,
}

fn pem_error(path: &Path, input: &str, error: rustls::pki_types::pem::Error) -> io::Error {
    let reason = match error {
        rustls::pki_types::pem::Error::Io(error) => error,
        _ => io::Error::new(io::ErrorKind::InvalidData, "Invalid PEM data"),
    };
    io::Error::new(
        reason.kind(),
        format!("Cannot read TLS {input} {}: {reason}", path.display()),
    )
}

fn read_chain(path: &Path) -> io::Result<Vec<CertificateDer<'static>>> {
    let chain: Vec<_> = CertificateDer::pem_file_iter(path)
        .and_then(|certs| certs.collect())
        .map_err(|error| pem_error(path, "certificate chain", error))?;
    if chain.is_empty() {
        return Err(pem_error(
            path,
            "certificate chain",
            rustls::pki_types::pem::Error::NoItemsFound,
        ));
    }
    Ok(chain)
}

fn read_key(path: &Path) -> io::Result<PrivateKeyDer<'static>> {
    PrivateKeyDer::from_pem_file(path).map_err(|error| pem_error(path, "private key", error))
}

fn validate_chain_dates(chain: &[CertificateDer<'_>]) -> io::Result<()> {
    for der in chain {
        let (_, cert) = X509Certificate::from_der(der)
            .map_err(|_| io::Error::other("Invalid TLS certificate"))?;
        if !cert.validity().is_valid() {
            return Err(io::Error::other("TLS certificate outside validity period"));
        }
    }
    Ok(())
}

impl Certificate {
    pub fn server_config(&self) -> Arc<ServerConfig> {
        self.config.clone()
    }

    /// Check the validity interval of every certificate in the active chain.
    pub fn validate_dates(&self) -> io::Result<()> {
        validate_chain_dates(&self.active_key()?.cert)
    }

    pub fn validity(&self) -> io::Result<CertificateValidity> {
        let active = self.active_key()?;
        Self::leaf_validity(active.end_entity_cert().map_err(io::Error::other)?)
    }

    fn active_key(&self) -> io::Result<Arc<CertifiedKey>> {
        self.active
            .0
            .read()
            .map(|key| Arc::clone(&key))
            .map_err(|_| io::Error::other("TLS identity unavailable"))
    }

    /// Canonical DNS subject alternative names from the currently served leaf.
    pub fn dns_names(&self) -> io::Result<Vec<String>> {
        let key = self.active_key()?;
        let leaf = key.end_entity_cert().map_err(io::Error::other)?;
        let (_, cert) = X509Certificate::from_der(leaf).map_err(io::Error::other)?;
        let san = cert.subject_alternative_name().map_err(io::Error::other)?;
        let mut names = Vec::new();
        if let Some(san) = san {
            for name in &san.value.general_names {
                if let x509_parser::extensions::GeneralName::DNSName(name) = name {
                    names.push(name.to_ascii_lowercase());
                }
            }
        }
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    /// Evaluate the validity interval and DNS name on the same active leaf.
    pub fn inspect_hostname(&self, hostname: &str) -> io::Result<(CertificateValidity, bool)> {
        let active = self.active_key()?;
        let der = active.end_entity_cert().map_err(io::Error::other)?;
        let cert = rustls::server::ParsedCertificate::try_from(der).map_err(io::Error::other)?;
        let name = rustls::pki_types::ServerName::try_from(hostname).map_err(io::Error::other)?;
        let matches = match rustls::client::verify_server_name(&cert, &name) {
            Ok(()) => true,
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidForName
                | rustls::CertificateError::NotValidForNameContext { .. },
            )) => false,
            Err(error) => return Err(io::Error::other(error)),
        };
        Ok((Self::leaf_validity(der)?, matches))
    }

    fn leaf_validity(der: &CertificateDer<'_>) -> io::Result<CertificateValidity> {
        let (_, cert) = X509Certificate::from_der(der)
            .map_err(|_| io::Error::other("Invalid TLS certificate"))?;
        let interval = cert.validity();
        Ok(CertificateValidity::at(
            interval.not_before.timestamp(),
            interval.not_after.timestamp(),
            time::OffsetDateTime::now_utc().unix_timestamp(),
        ))
    }

    pub fn load(chain: &Path, key: &Path) -> io::Result<Self> {
        let builder = ServerConfig::builder();
        let certified = CertifiedKey::from_der(
            read_chain(chain)?,
            read_key(key)?,
            builder.crypto_provider(),
        )
        .map_err(io::Error::other)?;
        let active = Arc::new(ActiveKey(RwLock::new(Arc::new(certified))));
        let config = builder
            .with_no_client_auth()
            .with_cert_resolver(active.clone());
        Ok(Self {
            config: Arc::new(config),
            active,
        })
    }

    /// Publish a changed chain and its matching key to all listeners as one operation.
    pub fn reload(&self, chain: &Path, key: &Path) -> io::Result<bool> {
        let chain = read_chain(chain)?;
        if self
            .active
            .0
            .read()
            .map_err(|_| io::Error::other("TLS identity unavailable"))?
            .cert
            == chain
        {
            return Ok(false);
        }
        validate_chain_dates(&chain)?;
        let next = CertifiedKey::from_der(chain, read_key(key)?, self.config.crypto_provider())
            .map_err(io::Error::other)?;
        *self
            .active
            .0
            .write()
            .map_err(|_| io::Error::other("TLS identity unavailable"))? = Arc::new(next);
        Ok(true)
    }

    pub fn accept<S: Read + Write>(
        &self,
        mut stream: S,
    ) -> io::Result<StreamOwned<ServerConnection, S>> {
        let mut connection =
            ServerConnection::new(self.config.clone()).map_err(io::Error::other)?;
        while connection.is_handshaking() {
            connection.complete_io(&mut stream)?;
        }
        Ok(StreamOwned::new(connection, stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{CertificateParams, KeyPair, date_time_ymd};
    use std::fs;

    #[test]
    fn missing_identity_files_identify_the_input_path() {
        let dir = tempfile::tempdir().unwrap();
        let chain = dir.path().join("issuer-chain.pem");
        let key = dir.path().join("mail-key.pem");
        let error = Certificate::load(&chain, &key).err().unwrap().to_string();
        assert!(error.contains("Cannot read TLS certificate chain"));
        assert!(error.contains(chain.to_str().unwrap()));
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        fs::write(&chain, cert.cert.pem()).unwrap();
        let error = Certificate::load(&chain, &key).err().unwrap().to_string();
        assert!(error.contains("Cannot read TLS private key"));
        assert!(error.contains(key.to_str().unwrap()));
        fs::write(&key, b"-----BEGIN PRIVATE KEY broken marker\n").unwrap();
        let error = Certificate::load(&chain, &key).err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            error.to_string(),
            format!(
                "Cannot read TLS private key {}: Invalid PEM data",
                key.display()
            )
        );
    }

    #[test]
    fn expired_or_incomplete_replacement_keeps_the_active_chain() {
        let dir = tempfile::tempdir().unwrap();
        let chain = dir.path().join("chain.pem");
        let key = dir.path().join("key.pem");
        let pair = KeyPair::generate().unwrap();
        let params = CertificateParams::new(vec!["localhost".into()]).unwrap();
        let first = params.self_signed(&pair).unwrap();
        fs::write(&chain, first.pem()).unwrap();
        fs::write(&key, pair.serialize_pem()).unwrap();
        let identity = Certificate::load(&chain, &key).unwrap();
        assert!(!identity.reload(&chain, &key).unwrap());
        let mut params = params;
        params.not_before = date_time_ymd(2000, 1, 1);
        params.not_after = date_time_ymd(2001, 1, 1);
        let expired = params.self_signed(&pair).unwrap();
        for pem in [
            expired.pem(),
            String::new(),
            "-----BEGIN CERTIFICATE-----\ninvalid".into(),
        ] {
            fs::write(&chain, pem).unwrap();
            assert!(identity.reload(&chain, &key).is_err());
            assert_eq!(identity.active.0.read().unwrap().cert[0], *first.der());
        }
    }
}
