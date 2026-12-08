use super::{Api, ApiError};
use axum::http::StatusCode;
use rmail_core::SessionToken;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use subtle::ConstantTimeEq;
use tempfile::NamedTempFile;

#[derive(Clone)]
pub struct SetupAccess {
    remote: bool,
    expected: Option<[u8; 32]>,
    path: Option<PathBuf>,
}

impl SetupAccess {
    pub fn local() -> Self {
        Self {
            remote: false,
            expected: None,
            path: None,
        }
    }

    /// Called on startup while holding the data directory lock.
    pub fn remote(keys: &Path, setup_required: bool) -> io::Result<Self> {
        let path = keys.join("remote-setup.token");
        let expected = if setup_required {
            let configured = std::env::var_os("BLUEBERRY_MAIL_SETUP_TOKEN");
            let token = setup_token(configured.as_deref())?;
            let mut file = NamedTempFile::new_in(keys)?;
            writeln!(file, "{}", token.bearer())?;
            file.as_file().sync_all()?;
            file.persist(&path).map_err(|e| e.error)?;
            Some(token.digest())
        } else {
            remove_secret(&path)?;
            None
        };
        Ok(Self {
            remote: true,
            expected,
            path: Some(path),
        })
    }

    pub(super) fn is_remote(&self) -> bool {
        self.remote
    }

    pub(super) fn authorize(&self, value: Option<String>) -> Api<()> {
        if !self.remote {
            return Ok(());
        }
        if let (Some(expected), Some(value)) = (&self.expected, value)
            && value.len() == 64
            && value.bytes().all(|c| c.is_ascii_hexdigit())
            && bool::from(expected.ct_eq(&SessionToken::from_bearer(value).digest()))
        {
            return Ok(());
        }
        Err(ApiError(StatusCode::FORBIDDEN, "setup_token_required"))
    }
    pub(super) fn completed(&self) {
        if let Some(path) = &self.path
            && remove_secret(path).is_err()
        {
            tracing::warn!("Could not remove consumed remote setup token file");
        }
    }
}

fn remove_secret(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn setup_token(value: Option<&std::ffi::OsStr>) -> io::Result<SessionToken> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(SessionToken::generate());
    };
    if let Some(value) = value.to_str()
        && value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Ok(SessionToken::from_bearer(value.to_owned()));
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "BLUEBERRY_MAIL_SETUP_TOKEN must contain 64 lowercase hexadecimal characters",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configured_setup_secret() {
        let value = "ab".repeat(32);
        assert_eq!(
            setup_token(Some(value.as_str().as_ref())).unwrap().bearer(),
            value
        );
        assert!(setup_token(Some("short".as_ref())).is_err());
        assert_eq!(setup_token(Some("".as_ref())).unwrap().bearer().len(), 64);
    }
}
