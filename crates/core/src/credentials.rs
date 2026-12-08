use super::{
    DirectoryPage, Error, Id, MailCore, Result, SessionToken, Store, directory, password_hash,
};

#[derive(serde::Serialize)]
pub struct AppPassword {
    pub id: Id,
    pub label: String,
    pub created: i64,
}

const APP_PREFIX: &str = "rmail-app-";

#[derive(Clone, Copy)]
pub enum SessionSource {
    Unknown,
    Web,
    Imap,
    Smtp,
}
impl SessionSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Web => "web",
            Self::Imap => "imap",
            Self::Smtp => "smtp",
        }
    }
}

#[derive(serde::Serialize)]
pub struct SessionSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_label: Option<String>,
    pub id: Id,
    pub source: String,
    pub created: Option<i64>,
    pub expires: i64,
    pub current: bool,
}

#[derive(serde::Serialize)]
pub struct LoginEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_label: Option<String>,
    pub id: Id,
    pub occurred: i64,
    pub source: String,
    pub success: bool,
}

impl<S: Store> MailCore<S> {
    pub fn login(&self, login: &str, password: &str) -> Result<SessionToken> {
        self.login_from(login, password, SessionSource::Unknown)
    }

    pub fn login_from(
        &self,
        login: &str,
        password: &str,
        source: SessionSource,
    ) -> Result<SessionToken> {
        self.login_with_code(login, password, source, None)
    }

    pub fn login_with_code(
        &self,
        login: &str,
        password: &str,
        source: SessionSource,
        code: Option<&str>,
    ) -> Result<SessionToken> {
        let needs_prompt = code.is_none();
        let code = code.filter(|c| c.len() == 6).map(str::to_owned);
        let login = login.trim().to_ascii_lowercase();
        let (principal, verifier) = self.0.transaction(move |db| db.credential(&login))?;
        let valid_password = rmail_auth::verify(password, &verifier);
        let mail_client = matches!(source, SessionSource::Imap | SessionSource::Smtp);
        let app_digest = (!valid_password
            && mail_client
            && password
                .strip_prefix(APP_PREFIX)
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())))
        .then(|| SessionToken::from_bearer(password.to_owned()).digest());
        let token = SessionToken::generate();
        let digest = token.digest();
        let granted = self.0.transaction(move |db| {
            let app = match app_digest {
                Some(hash) => db.app_password_id(principal, &hash)?,
                None => None,
            };
            let mut granted = valid_password || app.is_some();
            if valid_password && let Some((secret, last)) = db.two_factor(principal)? {
                if matches!(source, SessionSource::Web) && needs_prompt {
                    return Err(Error::FactorRequired);
                }
                let counter = match (source, code.as_deref()) {
                    (SessionSource::Web, Some(code)) => {
                        rmail_auth::totp::verify(&secret, code, unix_time()?, Some(last))
                    }
                    _ => None,
                };
                if let Some(counter) = counter {
                    db.consume_factor(principal, counter)?;
                } else {
                    granted = false;
                }
            }
            if granted && mail_client {
                match db.owned_account(principal) {
                    Ok(_) => {}
                    Err(Error::Missing) => granted = false,
                    Err(error) => return Err(error),
                }
            }
            if granted {
                db.issue(principal, &verifier, &digest, source, app)?;
            }
            db.record_login(principal, source, granted, app)?;
            Ok(granted)
        })?;
        if granted {
            Ok(token)
        } else {
            Err(Error::Authentication)
        }
    }

    pub fn two_factor_enabled(&self, session: &SessionToken) -> Result<bool> {
        self.authorized(session, |db, p| Ok(db.two_factor(p)?.is_some()))
    }

    pub fn new_factor_secret(&self, session: &SessionToken) -> Result<String> {
        if self.two_factor_enabled(session)? {
            return Err(Error::Conflict);
        }
        Ok(rmail_auth::totp::generate_secret())
    }

    /// Activate the supplied authenticator seed or disable the registered factor.
    pub fn configure_two_factor(
        &self,
        session: &SessionToken,
        password: &str,
        seed: Option<String>,
        code: String,
    ) -> Result<()> {
        let expected = self.authorized(session, |db, p| db.verifier(p))?;
        if !rmail_auth::verify(password, &expected) {
            return Err(Error::Denied);
        }
        let current = session.digest();
        self.authorized(session, move |db, p| {
            if db.verifier(p)? != expected {
                return Err(Error::Denied);
            }
            match (seed, db.two_factor(p)?) {
                (Some(secret), None) => {
                    let counter = rmail_auth::totp::verify(&secret, &code, unix_time()?, None)
                        .ok_or(Error::Denied)?;
                    db.set_factor(p, &secret, counter)?;
                }
                (None, Some((secret, last))) => {
                    rmail_auth::totp::verify(&secret, &code, unix_time()?, Some(last))
                        .ok_or(Error::Denied)?;
                    db.remove_factor(p)?;
                }
                _ => return Err(Error::Conflict),
            }
            db.revoke_other_sessions(p, &current)
        })
    }

    pub fn create_app_password(&self, session: &SessionToken, label: &str) -> Result<(Id, String)> {
        let label = label.trim();
        if label.is_empty() || label.len() > 128 || label.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        let label = label.to_owned();
        let secret = format!("{APP_PREFIX}{}", SessionToken::generate().bearer());
        let digest = SessionToken::from_bearer(secret.clone()).digest();
        let id = self.authorized(session, move |db, p| {
            db.owned_account(p)?;
            db.create_app_password(p, &label, &digest)
        })?;
        Ok((id, secret))
    }

    pub fn app_passwords(&self, session: &SessionToken) -> Result<Vec<AppPassword>> {
        self.authorized(session, |db, p| {
            db.owned_account(p)?;
            db.app_passwords(p)
        })
    }

    pub fn revoke_app_password(&self, session: &SessionToken, id: Id) -> Result<()> {
        self.authorized(session, move |db, p| {
            db.owned_account(p)?;
            db.revoke_app_password(p, id)
        })
    }

    pub fn login_history(
        &self,
        session: &SessionToken,
        before: Id,
        limit: u16,
    ) -> Result<DirectoryPage<LoginEvent>> {
        directory::validate(before, limit)?;
        self.authorized(session, move |db, principal| {
            let items = db.login_history(principal, before, limit + 1)?;
            Ok(directory::page(items, limit, |event| event.id))
        })
    }

    pub fn active_sessions(
        &self,
        session: &SessionToken,
        after: Id,
        limit: u16,
    ) -> Result<DirectoryPage<SessionSummary>> {
        directory::validate(after, limit)?;
        let digest = session.digest();
        self.authorized(session, move |db, p| {
            let items = db.sessions(p, &digest, after, limit + 1)?;
            Ok(directory::page(items, limit, |s| s.id))
        })
    }

    pub fn validate_session(&self, session: &SessionToken) -> Result<()> {
        self.authorized(session, |_db, _principal| Ok(()))
    }

    pub fn revoke_session(&self, session: &SessionToken, id: Id) -> Result<()> {
        self.authorized(session, move |db, p| db.revoke_session(p, id))
    }

    pub fn logout(&self, session: &SessionToken) -> Result<()> {
        let digest = session.digest();
        self.0.transaction(move |db| db.revoke(&digest))
    }

    /// Reset a managed mailbox credential and revoke its sessions atomically.
    /// Return the acting principal for the administration audit event.
    pub fn reset_account_password(
        &self,
        session: &SessionToken,
        account: Id,
        replacement: &str,
    ) -> Result<Id> {
        let target = move |db: &dyn super::Records, actor| -> Result<Id> {
            super::manage_account(db, actor, account)?;
            let owner = db.account_owner(account)?;
            if !db.server_admin(actor)? {
                super::require(!db.server_admin(owner)? && !db.has_domain_grant(owner)?)?;
            }
            Ok(owner)
        };
        let previous =
            self.authorized(session, move |db, actor| db.verifier(target(db, actor)?))?;
        let next = password_hash(replacement)?;
        self.authorized(session, move |db, actor| {
            let owner = target(db, actor)?;
            db.replace_password(owner, &previous, &next)
                .map_err(|e| match e {
                    Error::Authentication => Error::Conflict,
                    other => other,
                })?;
            db.record_change(actor, super::AdminChange::PasswordReset(account))?;
            Ok(actor)
        })
    }

    /// For local operators holding the exclusive data-directory lock.
    pub fn reset_password_offline(&self, login: &str, replacement: &str) -> Result<()> {
        self.reset_credentials_offline(login, replacement, false)
    }

    pub fn recover_authenticator_offline(&self, login: &str, replacement: &str) -> Result<()> {
        self.reset_credentials_offline(login, replacement, true)
    }

    fn reset_credentials_offline(
        &self,
        login: &str,
        replacement: &str,
        clear_factor: bool,
    ) -> Result<()> {
        let next = password_hash(replacement)?;
        let login = login.trim().to_ascii_lowercase();
        self.0.transaction(move |db| {
            let principal = db.recovery_principal(&login)?;
            let previous = db.verifier(principal)?;
            if clear_factor {
                db.remove_factor(principal)?;
            }
            db.replace_password(principal, &previous, &next)
        })
    }

    pub fn change_password(
        &self,
        session: &SessionToken,
        current: &str,
        replacement: &str,
    ) -> Result<()> {
        let previous = self.authorized(session, |db, p| db.verifier(p))?;
        if !rmail_auth::verify(current, &previous) {
            return Err(Error::Denied);
        }
        let next = password_hash(replacement)?;
        self.authorized(session, move |db, p| {
            db.replace_password(p, &previous, &next)
        })
    }
}

fn unix_time() -> Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| Error::Storage)
}
