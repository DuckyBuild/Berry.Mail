use super::{Error, MailCore, Result, SessionToken, Store, require};

pub(crate) fn validate(locale: Option<&str>) -> Result<Option<String>> {
    locale
        .map(|tag| {
            let mut parts = tag.split('-');
            let base = parts.next().unwrap_or_default();
            if tag.len() > 63
                || !(2..=8).contains(&base.len())
                || !base.bytes().all(|c| c.is_ascii_alphabetic())
                || !parts.all(|p| {
                    (1..=8).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphanumeric())
                })
            {
                return Err(Error::Invalid);
            }
            Ok(tag.to_owned())
        })
        .transpose()
}
impl<S: Store> MailCore<S> {
    pub fn client_identity(&self, session: &SessionToken) -> Result<(String, Option<String>)> {
        self.authorized(session, |db, principal| {
            let account = db.owned_account(principal)?;
            let (_, _, settings) = db.dns_settings(db.account_domain(account)?)?;
            Ok((db.primary_address(account)?, settings.map(|s| s.hostname)))
        })
    }

    pub fn signature(&self, session: &SessionToken) -> Result<String> {
        self.authorized(session, |db, p| db.signature(db.owned_account(p)?))
    }
    pub fn set_signature(
        &self,
        session: &SessionToken,
        previous: String,
        markdown: String,
    ) -> Result<()> {
        self.authorized(session, move |db, p| {
            let account = db.owned_account(p)?;
            if markdown.len() > 8192 {
                return Err(Error::Size);
            }
            let current = db.signature(account)?;
            if current == markdown {
                return Ok(());
            }
            if current != previous {
                return Err(Error::Conflict);
            }
            db.set_signature(account, &markdown)
        })
    }
    pub fn server_locale(&self) -> Result<String> {
        self.0
            .transaction(|db| Ok(db.ui_locale(None)?.unwrap_or_else(|| "en".into())))
    }
    pub fn set_server_locale(&self, token: &SessionToken, locale: &str) -> Result<()> {
        let tag = validate(Some(locale))?;
        self.authorized(token, move |db, actor| {
            require(db.server_admin(actor)?)?;
            db.set_ui_locale(None, tag.as_deref())
        })
    }
    pub fn preferred_locale(&self, token: &SessionToken) -> Result<Option<String>> {
        self.authorized(token, |db, actor| db.ui_locale(Some(actor)))
    }
    pub fn set_preferred_locale(&self, token: &SessionToken, locale: Option<&str>) -> Result<()> {
        let tag = validate(locale)?;
        self.authorized(token, move |db, actor| {
            db.set_ui_locale(Some(actor), tag.as_deref())
        })
    }
}
