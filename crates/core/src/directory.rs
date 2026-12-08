//! Administrative directory metadata. Mailbox access is authorized separately.
use super::{Error, Id, MailCore, Result, SessionToken, Store, manage, require};
use serde::Serialize;

#[derive(Serialize)]
pub struct AdminRoles {
    pub server_admin: bool,
    pub domain_admin: bool,
}
#[derive(Serialize)]
pub struct DomainSummary {
    pub id: Id,
    pub name: String,
    pub active: bool,
    pub quota: i64,
    pub daily_limit: i64,
    pub sent_today: i64,
    pub used: i64,
    pub account_count: i64,
    pub membership: String,
    pub mail_hostname: Option<String>,
    pub ownership_verified_at: Option<i64>,
}
#[derive(Serialize)]
pub struct AccountSummary {
    pub can_reset_password: bool,
    pub id: Id,
    pub address: String,
    pub active: bool,
    pub quota: i64,
    pub daily_limit: i64,
    pub sent_today: i64,
    pub used: i64,
}
#[derive(Serialize)]
pub struct AccountDeletionPreview {
    pub aliases: i64,
    pub catch_all: bool,
    pub address: String,
    pub folders: i64,
    pub messages: i64,
    pub drafts: i64,
    pub outstanding_deliveries: i64,
}
#[derive(Serialize)]
pub struct Administrator {
    pub id: Id,
    pub address: String,
}
#[derive(Serialize)]
pub struct DirectoryPage<T, Cursor = Id> {
    pub items: Vec<T>,
    pub next: Option<Cursor>,
}
pub(super) fn page<T, Cursor>(
    mut items: Vec<T>,
    limit: u16,
    id: impl Fn(&T) -> Cursor,
) -> DirectoryPage<T, Cursor> {
    let next = if items.len() > usize::from(limit) {
        items.truncate(usize::from(limit));
        items.last().map(id)
    } else {
        None
    };
    DirectoryPage { items, next }
}
pub(super) fn validate(after: Id, limit: u16) -> Result<()> {
    if after < 0 || !(1..=200).contains(&limit) {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl<S: Store> MailCore<S> {
    pub fn domain_favicon(
        &self,
        token: &SessionToken,
        domain: Id,
    ) -> Result<(String, Option<Vec<u8>>)> {
        self.authorized(token, move |db, actor| {
            manage(db, actor, domain)?;
            Ok((db.domain_name(domain)?, db.cached_favicon(domain)?))
        })
    }
    pub fn cache_domain_favicon(
        &self,
        token: &SessionToken,
        domain: Id,
        name: String,
        image: Vec<u8>,
    ) -> Result<()> {
        self.authorized(token, move |db, actor| {
            manage(db, actor, domain)?;
            require(db.domain_name(domain)? == name)?;
            db.save_favicon(domain, &image)
        })
    }
    pub fn account_deletion_preview(
        &self,
        token: &SessionToken,
        account: Id,
    ) -> Result<AccountDeletionPreview> {
        self.authorized(token, move |db, actor| {
            super::manage_account(db, actor, account)?;
            db.account_deletion_preview(account)
        })
    }
    pub fn admin_roles(&self, token: &SessionToken) -> Result<AdminRoles> {
        self.authorized(token, |db, actor| {
            Ok(AdminRoles {
                server_admin: db.server_admin(actor)?,
                domain_admin: db.has_domain_grant(actor)?,
            })
        })
    }
    pub fn managed_domains(
        &self,
        token: &SessionToken,
        after: Id,
        limit: u16,
    ) -> Result<DirectoryPage<DomainSummary>> {
        validate(after, limit)?;
        self.authorized(token, move |db, actor| {
            let all = db.server_admin(actor)?;
            require(all || db.has_domain_grant(actor)?)?;
            let rows = db.domain_directory(actor, all, after, limit + 1)?;
            Ok(page(rows, limit, |r| r.id))
        })
    }
    pub fn domain_accounts(
        &self,
        token: &SessionToken,
        domain: Id,
        after: Id,
        limit: u16,
    ) -> Result<DirectoryPage<AccountSummary>> {
        validate(after, limit)?;
        self.authorized(token, move |db, actor| {
            manage(db, actor, domain)?;
            db.domain_exists(domain)?;
            let rows = db.account_directory(domain, db.server_admin(actor)?, after, limit + 1)?;
            Ok(page(rows, limit, |r| r.id))
        })
    }
    pub fn domain_administrators(
        &self,
        token: &SessionToken,
        domain: Id,
        after: Id,
        limit: u16,
    ) -> Result<DirectoryPage<Administrator>> {
        validate(after, limit)?;
        self.authorized(token, move |db, actor| {
            require(db.server_admin(actor)?)?;
            db.domain_exists(domain)?;
            Ok(page(
                db.administrator_directory(domain, after, limit + 1)?,
                limit,
                |r| r.id,
            ))
        })
    }
    pub fn revoke_domain_admin(&self, token: &SessionToken, domain: Id, account: Id) -> Result<()> {
        self.authorized(token, move |db, actor| {
            require(db.server_admin(actor)?)?;
            db.domain_exists(domain)?;
            db.remove_grant(actor, db.account_owner(account)?, domain)
        })
    }
}
