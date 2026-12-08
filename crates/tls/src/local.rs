//! Persistent self-signed identity for the loopback web dashboard.
use super::Certificate;
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair};
use rustls::pki_types::{CertificateDer, pem::PemObject};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
use tempfile::NamedTempFile;
use time::{Duration, OffsetDateTime};
use x509_parser::{certificate::X509Certificate, prelude::FromDer};

pub struct LocalIdentity {
    pub certificate: Certificate,
    pub fingerprint: String,
}

impl LocalIdentity {
    /// The caller holds the exclusive data-directory lock.
    pub fn load(directory: &Path) -> io::Result<Self> {
        Self::load_at(directory, OffsetDateTime::now_utc())
    }

    fn load_at(directory: &Path, now: OffsetDateTime) -> io::Result<Self> {
        let path = directory.join("dashboard-local.pem");
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !meta.is_file() {
                    return Err(io::Error::other(
                        "Expected a regular dashboard identity file",
                    ));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if meta.permissions().mode() & 0o077 != 0 {
                        return Err(io::Error::other(
                            "Dashboard identity must be private to its owner",
                        ));
                    }
                }
                let certificate = Certificate::load(&path, &path)?;
                let der = CertificateDer::from_pem_file(&path).map_err(io::Error::other)?;
                let (_, parsed) = X509Certificate::from_der(&der)
                    .map_err(|_| io::Error::other("Invalid local certificate"))?;
                if parsed.validity().not_after.timestamp()
                    > (now + Duration::days(30)).unix_timestamp()
                {
                    return Ok(Self {
                        certificate,
                        fingerprint: hex::encode_upper(Sha256::digest(&der)),
                    });
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => (),
            Err(err) => return Err(err),
        }
        let mut params =
            CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into(), "::1".into()])
                .map_err(io::Error::other)?;
        params
            .distinguished_name
            .push(DnType::CommonName, "Blueberry Mail local dashboard");
        params.not_before = now - Duration::minutes(5);
        params.not_after = now + Duration::days(365);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let key = KeyPair::generate().map_err(io::Error::other)?;
        let cert = params.self_signed(&key).map_err(io::Error::other)?;
        let mut staged = NamedTempFile::new_in(directory)?;
        staged.write_all(cert.pem().as_bytes())?;
        staged.write_all(key.serialize_pem().as_bytes())?;
        staged.as_file().sync_all()?;
        let certificate = Certificate::load(staged.path(), staged.path())?;
        staged.persist(&path).map_err(|e| e.error)?;
        #[cfg(unix)]
        fs::File::open(directory)?.sync_all()?;
        Ok(Self {
            certificate,
            fingerprint: hex::encode_upper(Sha256::digest(cert.der())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_is_stable_and_renews_on_startup() {
        let root = tempfile::tempdir().unwrap();
        let start = OffsetDateTime::now_utc();
        let initial = LocalIdentity::load_at(root.path(), start).unwrap();
        assert_eq!(
            initial.fingerprint,
            LocalIdentity::load_at(root.path(), start + Duration::days(330))
                .unwrap()
                .fingerprint
        );
        let renewed = LocalIdentity::load_at(root.path(), start + Duration::days(340)).unwrap();
        assert_ne!(initial.fingerprint, renewed.fingerprint);
        assert_eq!(
            renewed.fingerprint,
            LocalIdentity::load_at(root.path(), start + Duration::days(341))
                .unwrap()
                .fingerprint
        );
        let file = root.path().join("dashboard-local.pem");
        fs::write(&file, b"broken identity").unwrap();
        assert!(LocalIdentity::load_at(root.path(), start).is_err());
        assert_eq!(fs::read(file).unwrap(), b"broken identity");
    }
}
