use super::*;
#[derive(Debug)]
pub struct MailboxStatus {
    pub mailbox: Id,
    pub uid_validity: u32,
    pub uid_next: i64,
    pub messages: u32,
    pub unseen: u32,
    pub deleted: u32,
    pub recent: u32,
    pub first_recent_uid: i64,
}
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transfer {
    Copy,
    Move,
}
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct UidMapping {
    pub source: u32,
    pub destination: u32,
}
#[derive(Clone, Copy)]
pub enum FlagChange {
    Replace(u8),
    Add(u8),
    Remove(u8),
}

impl FlagChange {
    fn validate(self) -> Result<()> {
        let (Self::Add(bits) | Self::Remove(bits) | Self::Replace(bits)) = self;
        if bits & !31 != 0 {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct InternalDate {
    pub timestamp: i64,
    pub offset_minutes: i16,
}
pub struct MailboxQuota {
    pub used: u64,
    pub limit: Option<u64>,
}

pub struct MailboxStorage {
    pub bytes: i64,
    pub deleted_bytes: i64,
}

pub trait MailboxRecords {
    fn subscriptions(&self, account: Id) -> Result<Vec<(String, bool)>>;
    fn set_subscription(&self, account: Id, name: &str, subscribed: bool) -> Result<()>;
    fn owned_account(&self, principal: Id) -> Result<Id>;
    fn mailbox_status(&self, mailbox: Id) -> Result<MailboxStatus>;
    fn mailbox_storage(&self, mailbox: Id) -> Result<MailboxStorage>;
    fn consume_recent(&self, mailbox: Id) -> Result<()>;
    fn create_folder(&self, account: Id, name: &str) -> Result<Id>;
    fn named_folder(&self, account: Id, name: &str) -> Result<Option<Mailbox>>;
    fn ensure_folder(&self, account: Id, name: &str) -> Result<Id>;
    fn rename_hierarchy(&self, account: Id, from: &str, to: &str) -> Result<()>;
    fn rename_folder(&self, mailbox: Id, name: &str, expected: Option<&str>) -> Result<()>;
    fn retire_custom_folder(&self, mailbox: Id, expected: &str) -> Result<()>;
    fn delete_folder(&self, mailbox: Id) -> Result<()>;
    fn append_entry(
        &self,
        mailbox: Id,
        original: &str,
        bytes: i64,
        flags: u8,
        date: Option<InternalDate>,
    ) -> Result<u32>;
    fn transfer_entries(
        &self,
        source: Id,
        destination: Id,
        uids: &[u32],
        kind: Transfer,
    ) -> Result<Vec<UidMapping>>;
    fn delete_trashed_entry(&self, mailbox: Id, uid: u32) -> Result<()>;
    fn expunge(&self, mailbox: Id) -> Result<Vec<u32>>;
    fn expunge_uids(&self, mailbox: Id, uids: &[u32]) -> Result<Vec<u32>>;
    fn change_flags(&self, mailbox: Id, uid: u32, change: FlagChange) -> Result<u8>;
}

pub const MAX_FOLDER_NAME_BYTES: usize = 1024;

fn name(value: &str) -> Result<String> {
    if value.len() > MAX_FOLDER_NAME_BYTES
        || value.split('/').any(str::is_empty)
        || value.chars().any(char::is_control)
    {
        return Err(Error::Invalid);
    }
    Ok(if value.eq_ignore_ascii_case("inbox") {
        "Inbox".into()
    } else {
        value.into()
    })
}

fn move_special(
    db: &(impl MailboxRecords + ?Sized),
    account: Id,
    source: Id,
    uid: u32,
    target: &str,
    required_source: Option<&str>,
) -> Result<()> {
    if let Some(name) = required_source
        && db.ensure_folder(account, name)? != source
    {
        return Err(Error::Invalid);
    }
    let destination = db.ensure_folder(account, target)?;
    if source == destination {
        return Err(Error::Invalid);
    }
    db.transfer_entries(source, destination, &[uid], Transfer::Move)?
        .pop()
        .ok_or(Error::Missing)?;
    Ok(())
}

impl<S: Store> MailCore<S> {
    pub fn subscriptions(&self, session: &SessionToken) -> Result<Vec<String>> {
        Ok(self
            .subscription_states(session)?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }
    /// Subscribed names and whether the account can currently select each mailbox.
    pub fn subscription_states(&self, session: &SessionToken) -> Result<Vec<(String, bool)>> {
        self.authorized(session, |db, p| db.subscriptions(db.owned_account(p)?))
    }
    pub fn set_subscription(
        &self,
        session: &SessionToken,
        value: &str,
        subscribed: bool,
    ) -> Result<()> {
        let name = name(value)?;
        self.authorized(session, move |db, p| {
            db.set_subscription(db.owned_account(p)?, &name, subscribed)
        })
    }
    pub fn own_account(&self, session: &SessionToken) -> Result<Id> {
        self.authorized(session, |db, p| db.owned_account(p))
    }
    pub fn find_own_folder(&self, session: &SessionToken, value: &str) -> Result<Option<Mailbox>> {
        let name = value.to_owned();
        self.authorized(session, move |db, p| {
            db.named_folder(db.owned_account(p)?, &name)
        })
    }
    pub fn own_quota(&self, session: &SessionToken) -> Result<QuotaUsage> {
        self.authorized(session, |db, p| {
            db.quota_usage(QuotaTarget::Account(db.owned_account(p)?))
        })
    }
    pub fn mailbox_quota(&self, session: &SessionToken) -> Result<MailboxQuota> {
        self.authorized(session, |db, principal| {
            let account = db.owned_account(principal)?;
            let personal = db.quota_usage(QuotaTarget::Account(account))?;
            let shared = db.quota_usage(QuotaTarget::Domain(db.account_domain(account)?))?;
            // Only this mailbox's own usage is exposed to its client.
            let other_usage = shared.used - personal.used;
            let domain_limit =
                (shared.quota > 0).then(|| (shared.quota - other_usage).max(0) as u64);
            let account_limit = (personal.quota > 0).then_some(personal.quota as u64);
            Ok(MailboxQuota {
                used: personal.used as u64,
                limit: account_limit.into_iter().chain(domain_limit).min(),
            })
        })
    }
    pub fn mailbox_status_with_storage(
        &self,
        session: &SessionToken,
        mailbox: Id,
        include_storage: bool,
    ) -> Result<(MailboxStatus, Option<MailboxStorage>)> {
        self.with_mailbox(session, mailbox, move |db| {
            Ok((
                db.mailbox_status(mailbox)?,
                include_storage
                    .then(|| db.mailbox_storage(mailbox))
                    .transpose()?,
            ))
        })
    }
    pub fn mailbox_status(&self, session: &SessionToken, mailbox: Id) -> Result<MailboxStatus> {
        self.with_mailbox(session, mailbox, move |db| db.mailbox_status(mailbox))
    }
    /// Capture the sequence-number order, flags, and UID counters at one database revision.
    pub fn mailbox_snapshot(
        &self,
        session: &SessionToken,
        mailbox: Id,
    ) -> Result<(MailboxStatus, Vec<Entry>)> {
        self.selection_snapshot(session, mailbox, false)
    }
    /// A writable IMAP selection takes ownership of arrivals in the same transaction.
    pub fn selection_snapshot(
        &self,
        session: &SessionToken,
        mailbox: Id,
        claim_recent: bool,
    ) -> Result<(MailboxStatus, Vec<Entry>)> {
        self.with_mailbox(session, mailbox, move |db| {
            let status = db.mailbox_status(mailbox)?;
            let mut entries = Vec::new();
            let mut after = 0;
            while entries.len() < status.messages as usize {
                let page = db.entries(mailbox, after, 500)?;
                after = page.last().ok_or(Error::Integrity)?.uid;
                entries.extend(page);
            }
            if claim_recent && status.first_recent_uid < status.uid_next {
                db.consume_recent(mailbox)?;
            }
            Ok((status, entries))
        })
    }
    pub fn create_folder(&self, session: &SessionToken, account: Id, value: &str) -> Result<Id> {
        let name = name(value)?;
        self.authorized(session, move |db, p| {
            require(db.account_owner(account)? == p)?;
            db.create_folder(account, &name)
        })
    }
    /// Resolve the IMAP source name in the same transaction as the mutation.
    pub fn rename_named_folder(&self, session: &SessionToken, from: &str, to: &str) -> Result<()> {
        let from = name(from)?;
        let to = name(to)?;
        self.authorized(session, move |db, p| {
            let account = db.owned_account(p)?;
            if from == to {
                return Err(Error::Conflict);
            }
            if from == "Inbox" {
                let inbox = db.named_folder(account, &from)?.ok_or(Error::Missing)?;
                return db.rename_folder(inbox.id, &to, None);
            }
            db.rename_hierarchy(account, &from, &to)
        })
    }
    pub fn delete_named_folder(&self, session: &SessionToken, value: &str) -> Result<Id> {
        let name = name(value)?;
        self.authorized(session, move |db, p| {
            let source = db
                .named_folder(db.owned_account(p)?, &name)?
                .ok_or(Error::Missing)?;
            db.delete_folder(source.id)?;
            Ok(source.id)
        })
    }
    pub fn rename_folder(&self, session: &SessionToken, mailbox: Id, value: &str) -> Result<()> {
        let name = name(value)?;
        self.with_mailbox(session, mailbox, move |db| {
            db.rename_folder(mailbox, &name, None)
        })
    }
    /// Rename the custom folder shown by a webmail client, checking for intervening IMAP edits.
    pub fn rename_custom_folder(
        &self,
        session: &SessionToken,
        mailbox: Id,
        previous: &str,
        value: &str,
    ) -> Result<()> {
        let previous = name(previous)?;
        let new = name(value)?;
        self.with_mailbox(session, mailbox, move |db| {
            if DEFAULT_FOLDERS.contains(&previous.as_str())
                || DEFAULT_FOLDERS.contains(&new.as_str())
            {
                return Err(Error::Invalid);
            }
            db.rename_folder(mailbox, &new, Some(&previous))
        })
    }
    pub fn retire_custom_folder(
        &self,
        session: &SessionToken,
        mailbox: Id,
        expected: &str,
    ) -> Result<()> {
        let expected = name(expected)?;
        self.with_mailbox(session, mailbox, move |db| {
            if DEFAULT_FOLDERS.contains(&expected.as_str()) {
                return Err(Error::Invalid);
            }
            db.retire_custom_folder(mailbox, &expected)
        })
    }
    pub fn delete_folder(&self, session: &SessionToken, mailbox: Id) -> Result<()> {
        self.with_mailbox(session, mailbox, move |db| db.delete_folder(mailbox))
    }
    pub fn transfer(
        &self,
        session: &SessionToken,
        source: Id,
        destination: Id,
        mut uids: Vec<u32>,
        kind: Transfer,
    ) -> Result<Vec<UidMapping>> {
        uids.sort_unstable();
        uids.dedup();
        self.authorized(session, move |db, p| {
            require(db.mailbox_owner(source)? == p && db.mailbox_owner(destination)? == p)?;
            db.transfer_entries(source, destination, &uids, kind)
        })
    }
    pub fn admin_remove_message(
        &self,
        session: &SessionToken,
        source: Id,
        uid: u32,
        permanent: bool,
    ) -> Result<()> {
        self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            if permanent {
                return db.delete_trashed_entry(source, uid);
            }
            let account = db.owned_account(db.mailbox_owner(source)?)?;
            move_special(db, account, source, uid, "Trash", None)
        })
    }
    pub fn admin_restore_message(
        &self,
        session: &SessionToken,
        source: Id,
        uid: u32,
    ) -> Result<()> {
        self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            let account = db.owned_account(db.mailbox_owner(source)?)?;
            move_special(db, account, source, uid, "Inbox", Some("Trash"))
        })
    }
    pub fn trash_message(&self, session: &SessionToken, source: Id, uid: u32) -> Result<()> {
        self.move_to_special_folder(session, source, uid, "Trash", None)
    }
    pub fn archive_message(&self, session: &SessionToken, source: Id, uid: u32) -> Result<()> {
        self.move_to_special_folder(session, source, uid, "Archive", None)
    }
    pub fn classify_message(
        &self,
        session: &SessionToken,
        source: Id,
        uid: u32,
        spam: bool,
    ) -> Result<()> {
        if spam {
            self.move_to_special_folder(session, source, uid, "Spam", None)
        } else {
            self.move_to_special_folder(session, source, uid, "Inbox", Some("Spam"))
        }
    }
    fn move_to_special_folder(
        &self,
        session: &SessionToken,
        source: Id,
        uid: u32,
        target: &'static str,
        required_source: Option<&'static str>,
    ) -> Result<()> {
        self.authorized(session, move |db, principal| {
            require(db.mailbox_owner(source)? == principal)?;
            let account = db.owned_account(principal)?;
            move_special(db, account, source, uid, target, required_source)
        })
    }
    pub fn delete_trashed_message(
        &self,
        session: &SessionToken,
        mailbox: Id,
        uid: u32,
    ) -> Result<()> {
        self.with_mailbox(session, mailbox, move |db| {
            db.delete_trashed_entry(mailbox, uid)
        })
    }
    pub fn expunge(&self, session: &SessionToken, mailbox: Id) -> Result<Vec<u32>> {
        self.with_mailbox(session, mailbox, move |db| db.expunge(mailbox))
    }
    pub fn expunge_uids(
        &self,
        session: &SessionToken,
        mailbox: Id,
        uids: Vec<u32>,
    ) -> Result<Vec<u32>> {
        self.with_mailbox(session, mailbox, move |db| db.expunge_uids(mailbox, &uids))
    }
    pub fn change_flags(
        &self,
        session: &SessionToken,
        mailbox: Id,
        uid: u32,
        change: FlagChange,
    ) -> Result<u8> {
        change.validate()?;
        self.with_mailbox(session, mailbox, move |db| {
            db.change_flags(mailbox, uid, change)
        })
    }
    /// Commit one IMAP STORE. Each result corresponds to the requested UID;
    /// a UID expunged since the client selected the mailbox has no result.
    pub fn change_flags_batch(
        &self,
        session: &SessionToken,
        mailbox: Id,
        uids: Vec<u32>,
        change: FlagChange,
    ) -> Result<Vec<Option<u8>>> {
        change.validate()?;
        self.with_mailbox(session, mailbox, move |db| {
            uids.into_iter()
                .map(|uid| match db.change_flags(mailbox, uid, change) {
                    Ok(flags) => Ok(Some(flags)),
                    Err(Error::Missing) => Ok(None),
                    Err(error) => Err(error),
                })
                .collect()
        })
    }
    fn with_mailbox<T: Send + 'static>(
        &self,
        session: &SessionToken,
        mailbox: Id,
        op: impl FnOnce(&dyn Records) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.authorized(session, move |db, p| {
            require(db.mailbox_owner(mailbox)? == p)?;
            op(db)
        })
    }
}
