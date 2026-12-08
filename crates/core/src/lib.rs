//! Shared synchronous application API. Async adapters call it on blocking workers.
mod attachments;
#[derive(Clone, Copy)]
pub enum BackupScope<'a> {
    Domain(&'a str),
    Account(&'a str),
}

mod backup_schedule;
pub use backup_schedule::{BackupActivity, BackupPhase, BackupSchedule};
mod search;
pub use search::{extract_search_addresses, extract_search_document, normalize_search_text};
pub mod mime;
pub use attachments::Attachment;
mod webmail;
pub use webmail::{
    DmarcCheck, DmarcStatus, FolderSummary, InboundChecks, MessagePreview, MessageSearch,
    MessageSummary, SignatureCheck, SignatureStatus, SpfCheck, SpfIdentity, SpfStatus,
    read_header_block,
};
mod drafts;
mod reply;
pub use drafts::{
    Draft, DraftAttachment, DraftContent, DraftRecords, DraftSummary, MAX_ATTACHMENT_BYTES,
    MAX_DRAFT_FILE_BYTES, MAX_DRAFT_FILES,
};
mod forwarding;
mod spam;
pub use forwarding::{Destination, DestinationRecords};
pub use spam::{RuleOwner, RuleScope, SenderRule, SpamRecords};
mod aliases;
pub use aliases::{AliasSummary, InboxLookup, SenderIdentities};
mod dns;
pub use dns::{
    DnsCheckLease, DnsPlan, DnsRecord, DnsSettings, DnsVerification, ForwardingOwnership,
    OwnershipChallenge, OwnershipRecheck, RecordCheck, RecordConflict, VerificationStatus,
    public_mail_address,
};
mod directory;
pub use directory::{
    AccountDeletionPreview, AccountSummary, AdminRoles, Administrator, DirectoryPage, DomainSummary,
};
mod statistics;
pub use statistics::{
    AdminEvent, AdminMailEntry, AuditFilter, DailyTraffic, MailProtocol, MailTraffic,
    MonthlyForwarding, Overview, QueueCounts, RuntimeStatistics, ServerStatistics,
};
mod credentials;
pub use credentials::{AppPassword, LoginEvent, SessionSource, SessionSummary};
mod mailbox;
mod preferences;
mod submission;
pub use mailbox::{
    FlagChange, InternalDate, MAX_FOLDER_NAME_BYTES, MailboxQuota, MailboxRecords, MailboxStatus,
    MailboxStorage, Transfer, UidMapping,
};
pub use rmail_auth::SessionToken;
use std::{fs::File, io::Read};
pub use submission::{
    DeliveryJob, DeliveryMode, DeliveryModes, DeliveryOutcome, FailureNotice, FailureNoticeStatus,
    QueueEntry, QueueFilter, QueuePolicy,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("Invalid input")]
    Invalid,
    #[error("Sending domain ownership verification required")]
    ForwardingDomainUnverified,
    #[error("Invalid mail hostname")]
    InvalidMailHostname,
    #[error("Expected a public IPv4 mail address")]
    InvalidPublicIpv4,
    #[error("Expected a public IPv6 mail address")]
    InvalidPublicIpv6,
    #[error("IPv6 confirmation requires an address")]
    MissingConfirmedIpv6,
    #[error("Authentication failed")]
    Authentication,
    #[error("Authenticator code required")]
    FactorRequired,
    #[error("Access denied")]
    Denied,
    #[error("Already exists")]
    Conflict,
    #[error("Deletion confirmation does not match")]
    DeletionConfirmation,
    #[error("Domain account list changed")]
    DomainAccountsChanged,
    #[error("Outstanding deliveries prevent deletion")]
    OutstandingDeliveries,
    #[error("Not found")]
    Missing,
    #[error("Quota exceeded")]
    Quota,
    #[error("Daily sending limit reached")]
    SendingLimit,
    #[error("Message exceeds size limit")]
    Size,
    #[error("Insufficient server storage")]
    StorageFull,
    #[error("Storage unavailable")]
    Storage,
    #[error("Message integrity check failed")]
    Integrity,
}
pub type Result<T> = std::result::Result<T, Error>;
pub type Id = i64;

#[derive(Clone, Copy)]
pub enum QuotaTarget {
    Domain(Id),
    Account(Id),
}

pub struct QuotaUsage {
    pub quota: i64,
    pub daily_limit: i64,
    pub used: i64,
    pub sent_today: i64,
}

#[derive(Clone, Debug)]
pub struct Mailbox {
    pub id: Id,
    pub uid_validity: u32,
    pub name: String,
}
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Entry {
    pub uid: u32,
    pub flags: u8,
    pub bytes: u64,
    pub internal_date: i64,
    #[serde(skip)]
    pub internal_offset_minutes: i16,
}
pub const DEFAULT_FOLDERS: [&str; 6] = ["Inbox", "Sent", "Drafts", "Archive", "Spam", "Trash"];

pub enum AdminChange {
    QuotaChanged(QuotaTarget),
    SenderRuleChanged {
        domain: Option<Id>,
        sender: String,
        spam: Option<bool>,
    },
    ContentThresholdChanged(u8),
    DomainThresholdChanged(Id),
    QueuePolicyChanged(QueuePolicy),
    DeliveryRetryRequested(Id),
    DeliveryCancelled(Id),
    RelayTestRequested(Id),
    BackupScheduleChanged(Option<BackupSchedule>),
    BackupRequested(String),
    EncryptedBackupPrepared(String),
    CertificateEnrollmentRequested {
        staging: bool,
    },
    BackupVerificationRequested(String),
    BackupRestoreRequested(String),
    DomainCreated(Id),
    AccountCreated(Id),
    PasswordReset(Id),
    DomainAdminGranted {
        principal: Id,
        domain: Id,
    },
    DomainAdminRevoked {
        principal: Id,
        domain: Id,
    },
}

/// Operations on one serialized transaction. This is the persistence adapter interface.
pub trait Records: MailboxRecords + DraftRecords + SpamRecords + DestinationRecords {
    fn backup_schedule(&self) -> Result<Option<BackupSchedule>>;
    fn set_backup_schedule(&self, schedule: Option<BackupSchedule>) -> Result<()>;
    fn monthly_forwarding(&self, domain: Id) -> Result<Vec<MonthlyForwarding>>;
    fn admin_mail_entries(
        &self,
        domain: Option<Id>,
        folder: &str,
        offset: u32,
    ) -> Result<Vec<AdminMailEntry>>;
    fn domain_traffic(&self, domain: Id) -> Result<Vec<DailyTraffic>>;
    fn count_message(&self, traffic: MailTraffic, domains: &[&str]) -> Result<()>;
    fn server_statistics(&self) -> Result<ServerStatistics>;
    fn administrator_directory(
        &self,
        domain: Id,
        after: Id,
        limit: u16,
    ) -> Result<Vec<Administrator>>;
    fn domain_directory(
        &self,
        actor: Id,
        all: bool,
        after: Id,
        limit: u16,
    ) -> Result<Vec<DomainSummary>>;
    fn account_directory(
        &self,
        domain: Id,
        server_admin: bool,
        after: Id,
        limit: u16,
    ) -> Result<Vec<AccountSummary>>;
    fn domain_exists(&self, domain: Id) -> Result<()>;
    fn has_domain_grant(&self, actor: Id) -> Result<bool>;
    fn remove_grant(&self, actor: Id, principal: Id, domain: Id) -> Result<()>;
    fn signature(&self, account: Id) -> Result<String>;
    fn set_signature(&self, account: Id, markdown: &str) -> Result<()>;
    fn ui_locale(&self, principal: Option<Id>) -> Result<Option<String>>;
    fn set_ui_locale(&self, principal: Option<Id>, locale: Option<&str>) -> Result<()>;
    fn setup_required(&self) -> Result<bool>;
    fn bootstrap(&self, login: &str, verifier: &str) -> Result<()>;
    fn credential(&self, login: &str) -> Result<(Id, String)>;
    fn recovery_principal(&self, login: &str) -> Result<Id>;
    fn verifier(&self, principal: Id) -> Result<String>;
    fn replace_password(&self, principal: Id, expected: &str, verifier: &str) -> Result<()>;
    fn record_login(
        &self,
        principal: Id,
        source: SessionSource,
        success: bool,
        app: Option<Id>,
    ) -> Result<()>;
    fn login_history(&self, principal: Id, before: Id, limit: u16) -> Result<Vec<LoginEvent>>;
    fn sessions(
        &self,
        principal: Id,
        current: &[u8],
        after: Id,
        limit: u16,
    ) -> Result<Vec<SessionSummary>>;
    fn revoke_session(&self, principal: Id, id: Id) -> Result<()>;
    fn two_factor(&self, principal: Id) -> Result<Option<(String, i64)>>;
    fn set_factor(&self, principal: Id, secret: &str, counter: i64) -> Result<()>;
    fn consume_factor(&self, principal: Id, counter: i64) -> Result<()>;
    fn remove_factor(&self, principal: Id) -> Result<()>;
    fn revoke_other_sessions(&self, principal: Id, current: &[u8]) -> Result<()>;
    fn app_password_id(&self, principal: Id, digest: &[u8]) -> Result<Option<Id>>;
    fn create_app_password(&self, principal: Id, label: &str, digest: &[u8]) -> Result<Id>;
    fn app_passwords(&self, principal: Id) -> Result<Vec<AppPassword>>;
    fn revoke_app_password(&self, principal: Id, id: Id) -> Result<()>;
    fn issue(
        &self,
        principal: Id,
        expected: &str,
        digest: &[u8],
        source: SessionSource,
        app_password: Option<Id>,
    ) -> Result<()>;
    fn principal(&self, digest: &[u8]) -> Result<Id>;
    fn revoke(&self, digest: &[u8]) -> Result<()>;
    fn server_admin(&self, principal: Id) -> Result<bool>;
    fn domain_admin(&self, principal: Id, domain: Id) -> Result<bool>;
    fn grant(&self, actor: Id, principal: Id, domain: Id) -> Result<()>;
    fn cached_favicon(&self, domain: Id) -> Result<Option<Vec<u8>>>;
    fn save_favicon(&self, domain: Id, image: &[u8]) -> Result<()>;
    fn domain_name(&self, domain: Id) -> Result<String>;
    fn domain(&self, name: &str, quota: i64) -> Result<Id>;
    fn charge_submission(&self, principal: Id, recipients: i64) -> Result<()>;
    fn quota_usage(&self, target: QuotaTarget) -> Result<QuotaUsage>;
    fn set_quota(
        &self,
        target: QuotaTarget,
        bytes: Option<i64>,
        daily_limit: Option<i64>,
    ) -> Result<()>;
    fn admin_events(&self, after: Id, limit: u16, filter: &AuditFilter) -> Result<Vec<AdminEvent>>;
    fn record_change(&self, actor: Id, change: AdminChange) -> Result<()>;
    fn domain_active(&self, actor: Id, domain: Id, enabled: bool) -> Result<()>;
    fn account(&self, domain: Id, local: &str, verifier: &str, quota: i64) -> Result<Id>;
    fn account_domain(&self, account: Id) -> Result<Id>;
    fn owned_local_parts(
        &self,
        account: Id,
        candidates: &[String],
    ) -> Result<std::collections::HashSet<String>>;
    fn sender_aliases(&self, account: Id, after: &str, limit: u16) -> Result<Vec<String>>;
    fn primary_address(&self, account: Id) -> Result<String>;
    fn account_owner(&self, account: Id) -> Result<Id>;
    fn account_deletion_preview(&self, account: Id) -> Result<AccountDeletionPreview>;
    fn delete_domain(&self, actor: Id, domain: Id, membership: Option<&str>) -> Result<()>;
    fn delete_account(&self, actor: Id, account: Id) -> Result<()>;
    fn account_active(&self, actor: Id, account: Id, enabled: bool) -> Result<()>;
    fn mailboxes(&self, account: Id) -> Result<Vec<Mailbox>>;
    fn mailbox_owner(&self, mailbox: Id) -> Result<Id>;
    fn aliases(&self, domain: Id, after: &str, limit: u16) -> Result<Vec<AliasSummary>>;
    fn remove_alias(&self, domain: Id, local: &str) -> Result<()>;
    fn alias(&self, domain: Id, local: &str, account: Id) -> Result<()>;
    fn dkim_record(&self, domain: Id, create: bool) -> Result<Option<DnsRecord>>;
    fn saved_ownership_challenge(&self, domain: Id) -> Result<Option<OwnershipChallenge>>;
    fn ownership_challenge(&self, domain: Id) -> Result<OwnershipChallenge>;
    fn forwarding_ownership(&self, domain: Id) -> Result<ForwardingOwnership>;
    fn claim_ownership_check(
        &self,
        domain: Option<Id>,
    ) -> Result<Option<(DnsCheckLease, OwnershipChallenge)>>;
    fn finish_ownership_check(
        &self,
        lease: &DnsCheckLease,
        status: VerificationStatus,
    ) -> Result<Option<i64>>;
    fn claim_dns_check(&self) -> Result<Option<DnsCheckLease>>;
    fn dns_lease_current(&self, lease: &DnsCheckLease) -> Result<bool>;
    fn dns_verification(
        &self,
        domain: Id,
        expected: &[DnsRecord],
    ) -> Result<Option<DnsVerification>>;
    fn save_dns_verification(
        &self,
        domain: Id,
        expected: &[DnsRecord],
        results: &[RecordCheck],
    ) -> Result<i64>;
    fn inbound_dmarc(&self, original: &str) -> Result<Option<DmarcCheck>>;
    fn save_inbound_dmarc(&self, original: &str, check: &DmarcCheck) -> Result<()>;
    fn inbound_spf(&self, original: &str) -> Result<Option<SpfCheck>>;
    fn save_inbound_spf(&self, original: &str, check: &SpfCheck) -> Result<()>;
    fn inbound_dkim(&self, original: &str) -> Result<Option<Vec<SignatureCheck>>>;
    fn save_inbound_dkim(&self, original: &str, checks: &[SignatureCheck]) -> Result<()>;
    fn dns_settings(&self, domain: Id) -> Result<(String, bool, Option<DnsSettings>)>;
    fn set_dns_settings(&self, domain: Id, settings: &DnsSettings) -> Result<()>;
    fn catch_all(&self, domain: Id) -> Result<Option<Id>>;
    fn set_catch_all(&self, domain: Id, account: Option<Id>) -> Result<()>;
    fn local_inbox(&self, address: &str, purpose: InboxLookup) -> Result<Id>;
    fn hosted_domain(&self, domain: &str) -> Result<bool>;
    fn enqueue(&self, owner: Id, original: &str, sender: &str, recipient: &str) -> Result<()>;
    fn claim_delivery(&self) -> Result<Option<DeliveryJob>>;
    fn queue_entries(&self, after: Id, limit: u16, filter: &QueueFilter)
    -> Result<Vec<QueueEntry>>;
    /// Counts entries per state under the filter's recipient and sender domain; its state is ignored.
    fn queue_counts(&self, filter: &QueueFilter) -> Result<QueueCounts>;
    fn queue_policy(&self) -> Result<QueuePolicy>;
    fn set_queue_policy(&self, policy: QueuePolicy) -> Result<()>;
    fn retry_delivery(&self, id: Id) -> Result<()>;
    fn cancel_delivery(&self, id: Id) -> Result<()>;
    fn pending_notice(&self) -> Result<Option<FailureNotice>>;
    fn record_notice(&self, id: Id, attempt: u32, delivered: bool) -> Result<()>;
    fn finish_delivery(&self, job: &DeliveryJob, outcome: DeliveryOutcome) -> Result<()>;
    fn append(&self, mailbox: Id, original: &str, bytes: i64) -> Result<u32> {
        self.append_entry(mailbox, original, bytes, 0, None)
    }
    fn folder_summaries(&self, account: Id) -> Result<Vec<FolderSummary>>;
    fn search_entries(
        &self,
        mailbox: Id,
        before: i64,
        limit: u16,
        search: &MessageSearch,
    ) -> Result<Vec<Entry>>;
    fn entries_before(&self, mailbox: Id, before: i64, limit: u16) -> Result<Vec<Entry>>;
    fn entries(&self, mailbox: Id, after: u32, limit: u16) -> Result<Vec<Entry>>;
    fn original(&self, mailbox: Id, uid: u32) -> Result<String>;
}

pub trait Store: Clone + Send + Sync + 'static {
    fn backup_names(&self, after: &str, limit: u16) -> Result<Vec<String>>;
    fn restore_server_snapshot(&self, actor: Id, name: &str) -> Result<()>;
    fn verify_server_snapshot(&self, actor: Id, name: &str) -> Result<()>;
    fn backup_to_server(&self, actor: Id, id: &str) -> Result<()>;
    fn available_disk_bytes(&self) -> Option<u64> {
        None
    }
    fn revision(&self) -> u64;
    fn transaction<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Records) -> Result<T> + Send + 'static,
    ) -> Result<T>;
    type Staged;
    fn staged_reader(&self, file: &Self::Staged) -> Result<File>;
    fn stage(&self, stream: impl Read) -> Result<Self::Staged>;
    fn publish<T: Send + 'static>(
        &self,
        staged: Self::Staged,
        record: impl FnOnce(&dyn Records, &str, i64) -> Result<T> + Send + 'static,
    ) -> Result<T>;
    fn sign_delivery(&self, domain: &str, file: &mut File) -> Result<String>;
    fn open_original(&self, id: &str) -> Result<File>;
    fn open_verified_original(&self, id: &str) -> Result<File>;
}

pub fn require(permitted: bool) -> Result<()> {
    if permitted {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}

pub fn authorize_mailbox(db: &dyn Records, digest: &[u8], mailbox: Id) -> Result<()> {
    let actor = db.principal(digest)?;
    require(db.mailbox_owner(mailbox)? == actor)
}

#[derive(Clone)]
pub struct MailCore<S>(
    S,
    std::sync::Arc<statistics::Runtime>,
    forwarding::ForwardingPolicy,
);
impl<S: Store> MailCore<S> {
    pub fn revision(&self) -> u64 {
        self.0.revision()
    }
    pub fn new(store: S) -> Self {
        Self(
            store,
            std::sync::Arc::new(statistics::Runtime::new()),
            Default::default(),
        )
    }

    pub fn setup_required(&self) -> Result<bool> {
        self.0.transaction(|db| db.setup_required())
    }
    pub fn request_relay_test(&self, session: &SessionToken, domain: Id) -> Result<String> {
        self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            let name = db.domain_name(domain)?;
            db.record_change(actor, AdminChange::RelayTestRequested(domain))?;
            Ok(name)
        })
    }

    pub fn is_server_admin(&self, session: &SessionToken) -> Result<bool> {
        self.authorized(session, |db, p| db.server_admin(p))
    }

    pub fn request_certificate_enrollment(
        &self,
        session: &SessionToken,
        staging: bool,
    ) -> Result<()> {
        self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            db.record_change(
                actor,
                AdminChange::CertificateEnrollmentRequested { staging },
            )
        })
    }

    pub fn record_encrypted_backup(
        &self,
        session: &SessionToken,
        scope: Option<BackupScope<'_>>,
    ) -> Result<()> {
        let target = match scope {
            None => "server".to_owned(),
            Some(BackupScope::Domain(domain)) => format!("domain/{}", domain.to_ascii_lowercase()),
            Some(BackupScope::Account(account)) => {
                format!("account/{}", account.to_ascii_lowercase())
            }
        };
        self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            db.record_change(actor, AdminChange::EncryptedBackupPrepared(target))
        })
    }

    pub fn server_backups(
        &self,
        session: &SessionToken,
        after: &str,
        limit: u16,
    ) -> Result<DirectoryPage<String, String>> {
        require(self.is_server_admin(session)?)?;
        directory::validate(0, limit)?;
        Ok(directory::page(
            self.0.backup_names(after, limit + 1)?,
            limit,
            String::clone,
        ))
    }

    fn backup_administrator(&self, session: &SessionToken) -> Result<Id> {
        self.authorized(session, |db, actor| {
            require(db.server_admin(actor)?)?;
            Ok(actor)
        })
    }

    pub fn restore_server_backup(&self, session: &SessionToken, name: &str) -> Result<()> {
        self.0
            .restore_server_snapshot(self.backup_administrator(session)?, name)
    }

    pub fn verify_server_backup(&self, session: &SessionToken, name: &str) -> Result<()> {
        self.0
            .verify_server_snapshot(self.backup_administrator(session)?, name)
    }

    pub fn create_server_backup(&self, session: &SessionToken, id: &str) -> Result<()> {
        self.0
            .backup_to_server(self.backup_administrator(session)?, id)
    }

    /// Local setup boundary. The transaction allows only the first administrator.
    pub fn bootstrap(&self, login: &str, password: &str) -> Result<()> {
        self.bootstrap_with_locale(login, password, None)
    }
    pub fn bootstrap_with_locale(
        &self,
        login: &str,
        password: &str,
        locale: Option<&str>,
    ) -> Result<()> {
        let locale = preferences::validate(locale)?;
        let login = login.trim().to_ascii_lowercase();
        if login.is_empty() || login.contains('@') {
            return Err(Error::Invalid);
        }
        let verifier = password_hash(password)?;
        self.0.transaction(move |db| {
            db.bootstrap(&login, &verifier)?;
            if let Some(locale) = locale {
                db.set_ui_locale(None, Some(&locale))?;
            }
            Ok(())
        })
    }

    fn authorized<T: Send + 'static>(
        &self,
        session: &SessionToken,
        f: impl FnOnce(&dyn Records, Id) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let digest = session.digest();
        self.0.transaction(move |db| f(db, db.principal(&digest)?))
    }

    pub fn create_domain(&self, session: &SessionToken, name: &str, quota: i64) -> Result<Id> {
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        if quota < 0 || !valid_hostname(&name) {
            return Err(Error::Invalid);
        }
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            let domain = db.domain(&name, quota)?;
            db.record_change(p, AdminChange::DomainCreated(domain))?;
            Ok(domain)
        })
    }

    pub fn quota_usage(&self, session: &SessionToken, target: QuotaTarget) -> Result<QuotaUsage> {
        self.authorized(session, move |db, p| {
            match target {
                QuotaTarget::Domain(domain) => manage(db, p, domain)?,
                QuotaTarget::Account(account) => manage_account(db, p, account)?,
            }
            db.quota_usage(target)
        })
    }
    pub fn set_quota(
        &self,
        session: &SessionToken,
        target: QuotaTarget,
        bytes: Option<i64>,
        daily_limit: Option<i64>,
    ) -> Result<()> {
        if (bytes.is_none() && daily_limit.is_none())
            || bytes.is_some_and(|v| v < 0)
            || daily_limit.is_some_and(|v| v < 0)
        {
            return Err(Error::Invalid);
        }
        self.authorized(session, move |db, p| {
            match target {
                QuotaTarget::Domain(_) => require(db.server_admin(p)?)?,
                QuotaTarget::Account(account) => manage_account(db, p, account)?,
            }
            let current = db.quota_usage(target)?;
            if bytes.unwrap_or(current.quota) == current.quota
                && daily_limit.unwrap_or(current.daily_limit) == current.daily_limit
            {
                return Ok(());
            }
            db.set_quota(target, bytes, daily_limit)?;
            db.record_change(p, AdminChange::QuotaChanged(target))
        })
    }
    pub fn set_domain_active(
        &self,
        session: &SessionToken,
        domain: Id,
        enabled: bool,
    ) -> Result<()> {
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            db.domain_active(p, domain, enabled)
        })
    }

    pub fn create_account(
        &self,
        session: &SessionToken,
        domain: Id,
        local: &str,
        password: &str,
        quota: i64,
    ) -> Result<Id> {
        if quota < 0 {
            return Err(Error::Invalid);
        }
        let local = normalize_local(local)?;
        self.authorized(session, move |db, p| manage(db, p, domain))?;
        let verifier = password_hash(password)?;
        self.authorized(session, move |db, p| {
            manage(db, p, domain)?;
            let account = db.account(domain, &local, &verifier, quota)?;
            for folder in DEFAULT_FOLDERS {
                db.set_subscription(account, folder, true)?;
            }
            db.record_change(p, AdminChange::AccountCreated(account))?;
            Ok(account)
        })
    }

    pub fn grant_domain_admin(
        &self,
        session: &SessionToken,
        domain: Id,
        account: Id,
    ) -> Result<()> {
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            db.domain_exists(domain)?;
            db.grant(p, db.account_owner(account)?, domain)
        })
    }

    pub fn grant_domain_admin_by_address(
        &self,
        session: &SessionToken,
        domain: Id,
        address: &str,
    ) -> Result<()> {
        let login = normalize_recipient(address)?.to_ascii_lowercase();
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            db.domain_exists(domain)?;
            let principal = db.recovery_principal(&login)?;
            db.owned_account(principal)?;
            db.grant(p, principal, domain)
        })
    }

    pub fn delete_domain(&self, session: &SessionToken, domain: Id, name: &str) -> Result<()> {
        self.delete_domain_if_unchanged(session, domain, name, None)
    }

    pub fn delete_domain_if_unchanged(
        &self,
        session: &SessionToken,
        domain: Id,
        confirmation: &str,
        membership: Option<String>,
    ) -> Result<()> {
        let name = confirmation.to_ascii_lowercase();
        self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            if db.domain_name(domain)? != name {
                return Err(Error::DeletionConfirmation);
            }
            db.delete_domain(actor, domain, membership.as_deref())
        })
    }

    pub fn delete_account(&self, session: &SessionToken, account: Id, address: &str) -> Result<()> {
        let confirmation = address.to_ascii_lowercase();
        self.authorized(session, move |db, actor| {
            manage_account(db, actor, account)?;
            let owner = db.account_owner(account)?;
            require(!db.server_admin(owner)?)?;
            if !db.server_admin(actor)? {
                require(!db.has_domain_grant(owner)?)?;
            }
            if db.primary_address(account)? != confirmation {
                return Err(Error::DeletionConfirmation);
            }
            db.delete_account(actor, account)
        })
    }

    pub fn set_account_active(
        &self,
        session: &SessionToken,
        account: Id,
        enabled: bool,
    ) -> Result<()> {
        self.authorized(session, move |db, p| {
            manage_account(db, p, account)?;
            db.account_active(p, account, enabled)
        })
    }

    pub fn mailboxes(&self, session: &SessionToken, account: Id) -> Result<Vec<Mailbox>> {
        self.authorized(session, move |db, p| {
            require(db.account_owner(account)? == p)?;
            db.mailboxes(account)
        })
    }
    pub fn append(&self, session: &SessionToken, mailbox: Id, stream: impl Read) -> Result<u32> {
        self.append_with_metadata(session, mailbox, stream, 0, None)
    }
    pub fn append_with_metadata(
        &self,
        session: &SessionToken,
        mailbox: Id,
        stream: impl Read,
        flags: u8,
        date: Option<i64>,
    ) -> Result<u32> {
        self.append_with_internal_date(
            session,
            mailbox,
            stream,
            flags,
            date.map(|timestamp| InternalDate {
                timestamp,
                offset_minutes: 0,
            }),
        )
    }

    pub fn append_with_internal_date(
        &self,
        session: &SessionToken,
        mailbox: Id,
        stream: impl Read,
        flags: u8,
        date: Option<InternalDate>,
    ) -> Result<u32> {
        if flags & !31 != 0 || date.is_some_and(|d| !(-1439..=1439).contains(&d.offset_minutes)) {
            return Err(Error::Invalid);
        }
        self.authorized(session, move |db, p| {
            require(db.mailbox_owner(mailbox)? == p)
        })?;
        let staged = self.0.stage(stream)?;
        let digest = session.digest();
        self.0.publish(staged, move |db, original, bytes| {
            authorize_mailbox(db, &digest, mailbox)?;
            db.append_entry(mailbox, original, bytes, flags, date)
        })
    }
    /// SMTP envelope lookup. Repeated inside the delivery transaction.
    pub fn check_local_recipient(&self, address: &str) -> Result<()> {
        let address = normalize_recipient(address)?.to_ascii_lowercase();
        self.0
            .transaction(move |db| db.local_inbox(&address, InboxLookup::Recipient).map(|_| ()))
    }

    /// Accept one envelope atomically, charging quotas for each distinct inbox.
    pub fn deliver_local(&self, recipients: Vec<String>, stream: impl Read) -> Result<()> {
        self.receive_from("", recipients, stream)
    }

    pub fn receive_from(
        &self,
        sender: &str,
        recipients: Vec<String>,
        stream: impl Read,
    ) -> Result<()> {
        self.receive_with_dkim(sender, recipients, stream, |_| Ok(None))
    }

    pub fn receive_with_dkim(
        &self,
        sender: &str,
        recipients: Vec<String>,
        stream: impl Read,
        inspect: impl FnOnce(File) -> std::io::Result<Option<Vec<SignatureCheck>>>,
    ) -> Result<()> {
        self.receive_inspected(sender, recipients, stream, |file| {
            Ok(InboundChecks {
                dkim: inspect(file)?,
                ..Default::default()
            })
        })
    }

    pub fn receive_inspected(
        &self,
        sender: &str,
        recipients: Vec<String>,
        stream: impl Read,
        inspect: impl FnOnce(File) -> std::io::Result<InboundChecks>,
    ) -> Result<()> {
        let envelope = sender.to_owned();
        if recipients.is_empty() || recipients.len() > 100 {
            return Err(Error::Invalid);
        }
        let recipients = recipients
            .iter()
            .map(|address| normalize_recipient(address).map(|address| address.to_ascii_lowercase()))
            .collect::<Result<Vec<_>>>()?;
        let file = self.0.stage(stream)?;
        let checks = inspect(self.0.staged_reader(&file)?).map_err(|_| Error::Storage)?;
        let content_score = spam::content_score(self.0.staged_reader(&file)?)?;
        let forwardable = !sender.is_empty()
            && read_header_block(self.0.staged_reader(&file)?)
                .map_err(|_| Error::Storage)?
                .is_some_and(|headers| forwarding::can_forward(&headers));
        let policy = self.2;
        self.0.publish(file, move |db, original, bytes| {
            let mut delivery = forwarding::LocalDelivery::new(
                policy,
                &envelope,
                forwardable,
                checks.dmarc.as_ref(),
                content_score,
            );
            if let Some(dmarc) = checks.dmarc {
                db.save_inbound_dmarc(original, &dmarc)?;
            }
            if let Some(spf) = checks.spf {
                db.save_inbound_spf(original, &spf)?;
            }
            if let Some(checks) = checks.dkim {
                db.save_inbound_dkim(original, &checks)?;
            }
            let mut domains = Vec::new();
            for address in &recipients {
                let inbox = db.local_inbox(address, InboxLookup::Recipient)?;
                domains.push(address.rsplit_once('@').ok_or(Error::Integrity)?.1);
                delivery.append(db, inbox, original, bytes)?;
            }
            domains.sort_unstable();
            domains.dedup();
            db.count_message(MailTraffic::Received, &domains)
        })
    }

    pub fn entries(
        &self,
        session: &SessionToken,
        mailbox: Id,
        after: u32,
        limit: u16,
    ) -> Result<Vec<Entry>> {
        if !(1..=500).contains(&limit) {
            return Err(Error::Invalid);
        }
        self.authorized(session, move |db, p| {
            require(db.mailbox_owner(mailbox)? == p)?;
            db.entries(mailbox, after, limit)
        })
    }
    pub fn open(&self, session: &SessionToken, mailbox: Id, uid: u32) -> Result<File> {
        let id = self.authorized(session, move |db, p| {
            require(db.mailbox_owner(mailbox)? == p)?;
            db.original(mailbox, uid)
        })?;
        self.0.open_original(&id)
    }
    pub fn set_flags(
        &self,
        session: &SessionToken,
        mailbox: Id,
        uid: u32,
        flags: u8,
    ) -> Result<()> {
        self.change_flags(session, mailbox, uid, FlagChange::Replace(flags))
            .map(|_| ())
    }
}
fn manage_account(db: &dyn Records, p: Id, account: Id) -> Result<()> {
    if !db.server_admin(p)? {
        require(db.has_domain_grant(p)?)?;
        let domain = db.account_domain(account).map_err(|e| match e {
            Error::Missing => Error::Denied,
            other => other,
        })?;
        require(db.domain_admin(p, domain)?)?;
    }
    Ok(())
}
fn manage(db: &dyn Records, p: Id, domain: Id) -> Result<()> {
    require(db.server_admin(p)? || db.domain_admin(p, domain)?)
}
fn password_hash(password: &str) -> Result<String> {
    if password.is_empty() || password.len() > 1024 {
        return Err(Error::Invalid);
    }
    rmail_auth::hash_password(password).ok_or(Error::Storage)
}

pub fn normalize_recipient(address: &str) -> Result<String> {
    let parsed: email_address::EmailAddress = address.parse().map_err(|_| Error::Invalid)?;
    if !address.is_ascii()
        || address.bytes().any(|b| b.is_ascii_control())
        || !parsed.display_part().is_empty()
        || parsed.email() != address
    {
        return Err(Error::Invalid);
    }
    let (local, domain) = address.rsplit_once('@').ok_or(Error::Invalid)?;
    Ok(format!("{local}@{}", domain.to_ascii_lowercase()))
}

fn normalize_local(local: &str) -> Result<String> {
    let local = local.to_ascii_lowercase();
    if local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
    {
        return Err(Error::Invalid);
    }
    Ok(local)
}

pub fn valid_hostname(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
