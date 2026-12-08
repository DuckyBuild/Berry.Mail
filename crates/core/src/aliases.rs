use super::{
    DirectoryPage, Error, Id, MailCore, Result, SessionToken, Store, directory, manage,
    normalize_local,
};
use serde::Serialize;

#[derive(Serialize)]
pub struct AliasSummary {
    pub local: String,
    pub address: String,
    pub account: Id,
    pub target: String,
}

#[derive(Serialize)]
pub struct SenderIdentities {
    pub primary: String,
    pub aliases: DirectoryPage<String, String>,
}

pub enum InboxLookup {
    Sender,
    Recipient,
}

fn check_target(db: &dyn super::Records, domain: Id, account: Id) -> Result<()> {
    match db.account_domain(account) {
        Ok(target) if target == domain => Ok(()),
        Ok(_) | Err(Error::Missing) => Err(Error::Denied),
        Err(error) => Err(error),
    }
}

impl<S: Store> MailCore<S> {
    pub fn sender_identities(
        &self,
        session: &SessionToken,
        after: &str,
        limit: u16,
    ) -> Result<SenderIdentities> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid);
        }
        let after = if after.is_empty() {
            String::new()
        } else {
            normalize_local(after)?
        };
        self.authorized(session, move |db, p| {
            let account = db.owned_account(p)?;
            let primary = db.primary_address(account)?;
            let rows = db.sender_aliases(account, &after, limit + 1)?;
            let local_page = directory::page(rows, limit, String::clone);
            let (_, domain) = primary.rsplit_once('@').ok_or(Error::Integrity)?;
            let aliases = DirectoryPage {
                items: local_page
                    .items
                    .into_iter()
                    .map(|local| format!("{local}@{domain}"))
                    .collect(),
                next: local_page.next,
            };
            Ok(SenderIdentities { primary, aliases })
        })
    }
    pub fn create_alias(
        &self,
        session: &SessionToken,
        domain: Id,
        local: &str,
        account: Id,
    ) -> Result<()> {
        let local = normalize_local(local)?;
        self.authorized(session, move |db, p| {
            manage(db, p, domain)?;
            check_target(db, domain, account)?;
            db.alias(domain, &local, account)
        })
    }

    pub fn catch_all(&self, session: &SessionToken, domain: Id) -> Result<Option<Id>> {
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            db.domain_exists(domain)?;
            db.catch_all(domain)
        })
    }
    pub fn set_catch_all(
        &self,
        session: &SessionToken,
        domain: Id,
        account: Option<Id>,
    ) -> Result<()> {
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            db.domain_exists(domain)?;
            if let Some(account) = account {
                check_target(db, domain, account)?;
            }
            db.set_catch_all(domain, account)
        })
    }
    pub fn domain_aliases(
        &self,
        session: &SessionToken,
        domain: Id,
        after: &str,
        limit: u16,
    ) -> Result<DirectoryPage<AliasSummary, String>> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid);
        }
        let after = if after.is_empty() {
            String::new()
        } else {
            normalize_local(after)?
        };
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            db.domain_exists(domain)?;
            let rows = db.aliases(domain, &after, limit + 1)?;
            Ok(directory::page(rows, limit, |alias| alias.local.clone()))
        })
    }
    pub fn remove_alias(&self, session: &SessionToken, domain: Id, local: &str) -> Result<()> {
        let local = normalize_local(local)?;
        self.authorized(session, move |db, actor| {
            manage(db, actor, domain)?;
            db.remove_alias(domain, &local)
        })
    }
}
