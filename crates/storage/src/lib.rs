//! Local SQLite metadata and crash-consistent immutable message files.
mod backup;
mod scoped_backup;
pub use backup::{
    backup, restore, retire_scheduled_backup, scheduled_backup, scoped_snapshot, verify_backup,
};
pub use rmail_core::BackupScope;
mod dkim;
mod dns_diagnostics;
pub use dns_diagnostics::{operator_dns_plans, operator_dns_reports, operator_ownership_challenge};
mod drafts;
mod mailboxes;
mod records;
mod search;
pub use search::rebuild_search;
mod forwarding;
mod spam;
use records::{Db, DbResult};
use rmail_core::{Error, Records, Result, Store};
use rmail_system::{DataDirectory, MESSAGE_LIMIT, SCHEMA_VERSION};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::Path,
    sync::{
        Arc,
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;
struct Worker {
    revision: Arc<std::sync::atomic::AtomicU64>,
    jobs: Option<SyncSender<Job>>,
    thread: Option<JoinHandle<()>>,
    directory: DataDirectory,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}
#[derive(Clone)]
pub struct LocalStore(Arc<Worker>);

#[derive(Default, Debug)]
pub struct Health {
    pub schema: i64,
    pub temporary_files: usize,
    pub orphan_files: usize,
    pub damaged_originals: usize,
    pub size_only_originals: usize,
    pub invalid_dkim_domains: Vec<String>,
}
fn original_name(name: &str) -> bool {
    Uuid::parse_str(name).is_ok_and(|id| id.to_string() == name)
}
fn storage_full(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}
fn io_error(error: io::Error) -> Error {
    if storage_full(error.kind()) {
        Error::StorageFull
    } else {
        Error::Storage
    }
}

fn digest_stream(
    mut src: impl Read,
    mut dst: Option<&mut File>,
) -> io::Result<(u64, ring::digest::Digest)> {
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0; 64 * 1024];
    let mut size = 0;
    loop {
        let n = match src.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if n == 0 {
            break;
        }
        if let Some(file) = dst.as_mut() {
            file.write_all(&buf[..n])?;
        }
        digest.update(&buf[..n]);
        size += n as u64;
    }
    Ok((size, digest.finish()))
}

fn matches_digest(file: &mut File, bytes: u64, expected: &[u8]) -> io::Result<bool> {
    let (size, digest) = digest_stream(file, None)?;
    Ok(size == bytes && digest.as_ref() == expected)
}

fn verify_original_file(file: &mut File, size: i64, hash: Option<&[u8]>) -> Result<()> {
    let size = u64::try_from(size).map_err(|_| Error::Integrity)?;
    if file.metadata().map_err(io_error)?.len() != size {
        return Err(Error::Integrity);
    }
    if let Some(hash) = hash {
        if !matches_digest(file, size, hash).map_err(io_error)? {
            return Err(Error::Integrity);
        }
        file.rewind().map_err(io_error)?;
    }
    Ok(())
}

fn inspect(db: &Connection, root: &Path, recover: bool) -> Result<Health> {
    let mut health = Health {
        schema: db.query_row("PRAGMA user_version", [], |r| r.get(0)).db()?,
        ..Health::default()
    };
    if health.schema != SCHEMA_VERSION {
        return Err(Error::Integrity);
    }
    let mut expected = db.prepare("SELECT id,bytes,sha256 FROM originals").db()?;
    let mut rows = expected.query([]).db()?;
    while let Some(row) = rows.next().db()? {
        let id: String = row.get(0).db()?;
        let bytes = row.get::<_, i64>(1).db()? as u64;
        let path = root.join("messages").join(&id);
        let intact = original_name(&id)
            && fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == bytes);
        let intact = if intact && !recover {
            match row.get::<_, Option<Vec<u8>>>(2).db()? {
                Some(expected) => File::open(&path)
                    .and_then(|mut file| matches_digest(&mut file, bytes, &expected))
                    .unwrap_or(false),
                None => {
                    health.size_only_originals += 1;
                    true
                }
            }
        } else {
            intact
        };
        if !intact {
            health.damaged_originals += 1;
            tracing::error!(original_id=%id,"Stored original missing or damaged");
        }
    }
    for (folder, stage) in [("temporary", true), ("messages", false)] {
        for item in fs::read_dir(root.join(folder)).map_err(io_error)? {
            let item = item.map_err(io_error)?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            if !item.file_type().map_err(io_error)?.is_file() {
                continue;
            }
            if stage {
                if !name.starts_with("stage-") || !name.ends_with(".tmp") {
                    continue;
                }
                health.temporary_files += 1;
            } else {
                if !original_name(name) {
                    continue;
                }
                let referenced: bool = db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM originals WHERE id=?)",
                        [name],
                        |r| r.get(0),
                    )
                    .db()?;
                if referenced {
                    continue;
                }
                health.orphan_files += 1;
            }
            if recover && health.damaged_originals == 0 {
                fs::remove_file(item.path()).map_err(io_error)?;
            }
        }
    }
    Ok(health)
}
type StartupResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn invalid_metadata(message: impl Into<String>) -> Box<dyn std::error::Error + Send + Sync> {
    io::Error::new(io::ErrorKind::InvalidData, message.into()).into()
}

/// Read the persisted dashboard schedule for the local configuration command.
pub fn stored_backup_schedule(root: &Path) -> StartupResult<Option<rmail_core::BackupSchedule>> {
    let db = Connection::open_with_flags(
        root.join("database/mailserver.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    // A newer CLI can be used while the previous server is still running.
    if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 60 {
        return Ok(None);
    }
    Ok(Db(&db, root).backup_schedule()?)
}

pub fn doctor(root: &Path) -> StartupResult<Health> {
    let directory = DataDirectory::acquire(root, false)?;
    let db = Connection::open_with_flags(
        directory.path.join("database/mailserver.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    validate_database(&db, DatabaseCheck::Full)?;
    let mut health = inspect(&db, &directory.path, false)?;
    validate_metadata(&db, health.schema)?;
    health.invalid_dkim_domains = Db(&db, &directory.path).invalid_dkim_domains()?;
    Ok(health)
}

enum DatabaseCheck {
    Quick,
    Full,
}

fn validate_metadata(db: &Connection, schema: i64) -> StartupResult<()> {
    use rusqlite::OptionalExtension;
    validate_mailbox_metadata(db, schema)?;
    if schema >= 57 && !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM spam_content_policy WHERE id=1 AND typeof(threshold)='integer' AND threshold BETWEEN 1 AND 3)",
        [], |r| r.get::<_,bool>(0),
    )? {
        return Err(invalid_metadata("Invalid spam content threshold"));
    }
    if schema >= 54 {
        let invalid_domain = db
            .query_row(
                "SELECT id FROM domains d WHERE NOT EXISTS (
                SELECT 1 FROM domain_forwarded_traffic f WHERE f.domain=d.id)
             UNION ALL
             SELECT domain FROM domain_forwarded_traffic
             WHERE typeof(utc_day)<>'integer' OR utc_day<0
                OR date(utc_day*86400,'unixepoch') IS NULL
                OR typeof(deliveries)<>'integer' OR deliveries<0 LIMIT 1",
                [],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        if let Some(domain) = invalid_domain {
            return Err(invalid_metadata(format!(
                "Invalid forwarding usage for domain {domain}"
            )));
        }
    }
    // Old jobs can have attempts but no recorded attempt time after migration.
    let attempt_time = if schema >= 40 {
        "OR (last_attempt_at IS NOT NULL AND
             (typeof(last_attempt_at) <> 'integer' OR attempts = 0))"
    } else {
        ""
    };
    let invalid_job = format!(
        "SELECT id FROM delivery_queue WHERE typeof(attempts) <> 'integer'
         OR attempts NOT BETWEEN 0 AND 4294967295
         OR (state IN ('sending','delivered') AND attempts = 0)
         OR typeof(created) <> 'integer' OR typeof(expires) <> 'integer'
         OR typeof(due) <> 'integer' OR typeof(report_due) <> 'integer'
         OR typeof(reported) <> 'integer' OR reported NOT IN (0,1)
         OR (state <> 'failed' AND (reported <> 0 OR report_due <> 0))
         OR (last_code IS NOT NULL AND (typeof(last_code) <> 'integer'
             OR last_code NOT BETWEEN 0 AND 65535))
         {attempt_time} LIMIT 1"
    );
    if let Some(id) = db
        .query_row(&invalid_job, [], |r| r.get::<_, i64>(0))
        .optional()?
    {
        return Err(invalid_metadata(format!(
            "Invalid delivery metadata for queue job {id}"
        )));
    }
    Ok(())
}

/// Check logical mailbox invariants not covered by SQLite integrity checks.
fn validate_mailbox_metadata(db: &Connection, schema: i64) -> StartupResult<()> {
    use rusqlite::OptionalExtension;
    let invalid: Option<i64> = db
        .query_row(
            "SELECT m.id FROM mailboxes m WHERE typeof(m.next_uid) <> 'integer'
         OR typeof(m.first_recent_uid) <> 'integer'
         OR m.next_uid > 4294967296
         OR m.first_recent_uid < 1 OR m.first_recent_uid > m.next_uid
         OR EXISTS (SELECT 1 FROM entries e WHERE e.mailbox=m.id AND e.uid>=m.next_uid)
         ORDER BY m.id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = invalid {
        return Err(invalid_metadata(format!(
            "Invalid UID counters for mailbox {id}"
        )));
    }
    if let Some(mailbox) = db
        .query_row(
            "SELECT mailbox FROM entries WHERE typeof(uid) <> 'integer'
             OR typeof(flags) <> 'integer' OR flags NOT BETWEEN 0 AND 31 LIMIT 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    {
        return Err(invalid_metadata(format!(
            "Invalid message UID or flags in mailbox {mailbox}"
        )));
    }
    // Match DraftContent::bytes: references are stored space-separated, and
    // explicit sender addresses are stored separately starting with schema 39.
    let sender_bytes = if schema >= 39 {
        "+ coalesce((SELECT octet_length(address) FROM draft_senders WHERE draft=d.id),0)"
    } else {
        ""
    };
    let draft_usage = format!(
        "SELECT d.id FROM web_drafts d WHERE d.bytes <>
         octet_length(d.recipient) + octet_length(d.cc) + octet_length(d.bcc)
         + octet_length(d.subject) + octet_length(d.markdown)
         + octet_length(replace(d.thread_ids,' ','')) {sender_bytes} LIMIT 1"
    );
    if let Some(id) = db
        .query_row(&draft_usage, [], |r| r.get::<_, i64>(0))
        .optional()?
    {
        return Err(invalid_metadata(format!(
            "Incorrect storage usage for draft {id}"
        )));
    }
    // Logical usage counts each mailbox copy. Draft attachment storage began in v21.
    let attachments = if schema >= 21 {
        "+ (SELECT coalesce(sum(length(f.content)),0) FROM web_drafts d
            JOIN draft_attachments f ON f.draft=d.id WHERE d.account=a.id)"
    } else {
        ""
    };
    let account_usage = format!(
        "SELECT a.id FROM accounts a WHERE a.used <>
         (SELECT coalesce(sum(o.bytes),0) FROM mailboxes m
          JOIN entries e ON e.mailbox=m.id JOIN originals o ON o.id=e.original WHERE m.account=a.id)
         + (SELECT coalesce(sum(d.bytes),0) FROM web_drafts d WHERE d.account=a.id)
         {attachments} LIMIT 1"
    );
    if let Some(id) = db
        .query_row(&account_usage, [], |r| r.get::<_, i64>(0))
        .optional()?
    {
        return Err(invalid_metadata(format!(
            "Incorrect storage usage for account {id}"
        )));
    }
    let domain_usage = "SELECT d.id FROM domains d WHERE d.used <>
        (SELECT coalesce(sum(a.used),0) FROM accounts a WHERE a.domain=d.id) LIMIT 1";
    if let Some(id) = db
        .query_row(domain_usage, [], |r| r.get::<_, i64>(0))
        .optional()?
    {
        return Err(invalid_metadata(format!(
            "Incorrect storage usage for domain {id}"
        )));
    }
    Ok(())
}

fn validate_database(db: &Connection, check: DatabaseCheck) -> StartupResult<()> {
    let pragma = match check {
        DatabaseCheck::Quick => "PRAGMA quick_check(1)",
        DatabaseCheck::Full => "PRAGMA integrity_check(1)",
    };
    let result: String = db.query_row(pragma, [], |r| r.get(0))?;
    if result != "ok" {
        return Err(invalid_metadata("SQLite database integrity check failed"));
    }
    let mut foreign_keys = db.prepare("PRAGMA foreign_key_check")?;
    if let Some(row) = foreign_keys.query([])?.next()? {
        let table: String = row.get(0)?;
        let parent: String = row.get(2)?;
        return Err(invalid_metadata(format!(
            "Missing reference from {table} to {parent}"
        )));
    }
    Ok(())
}

impl LocalStore {
    pub fn start(root: &Path) -> StartupResult<Self> {
        let directory = DataDirectory::acquire(root, true)?;
        let mut db = Connection::open(directory.path.join("database/mailserver.db"))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if !(0..=SCHEMA_VERSION).contains(&version) {
            return Err("Unsupported database schema".into());
        }
        let mode: String = db.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if mode != "wal" {
            return Err(Error::Storage.into());
        }
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL; PRAGMA fullfsync=ON;")?;
        if version < SCHEMA_VERSION {
            let tx = db.transaction()?;
            if version == 0 {
                if fs::read_dir(directory.path.join("messages"))?
                    .next()
                    .transpose()?
                    .is_some()
                {
                    return Err("Missing metadata for existing message storage".into());
                }
                tx.execute_batch(include_str!("../../../migrations/0001_foundation.sql"))?;
            }
            if version < 2 {
                tx.execute_batch(include_str!("../../../migrations/0002_local_addresses.sql"))?;
            }
            if version < 3 {
                tx.execute_batch(include_str!("../../../migrations/0003_delivery_queue.sql"))?;
            }
            if version < 4 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0004_mailbox_operations.sql"
                ))?;
                mailboxes::backfill_dates(&tx, &directory.path)?;
            }
            if version < 5 {
                tx.execute_batch(include_str!("../../../migrations/0005_subscriptions.sql"))?;
            }
            if version < 6 {
                tx.execute_batch(include_str!("../../../migrations/0006_recent.sql"))?;
            }
            if version < 7 {
                tx.execute_batch(include_str!("../../../migrations/0007_ui_preferences.sql"))?;
            }
            if version < 8 {
                tx.execute_batch(include_str!("../../../migrations/0008_catch_all.sql"))?;
            }
            if version < 9 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0009_session_directory.sql"
                ))?;
            }
            if version < 10 {
                tx.execute_batch(include_str!("../../../migrations/0010_login_history.sql"))?;
            }
            if version < 11 {
                tx.execute_batch(include_str!("../../../migrations/0011_sending_limits.sql"))?;
            }
            if version < 12 {
                tx.execute_batch(include_str!("../../../migrations/0012_domain_dns.sql"))?;
            }
            if version < 13 {
                tx.execute_batch(include_str!("../../../migrations/0013_domain_dkim.sql"))?;
            }
            if version < 14 {
                tx.execute_batch(include_str!("../../../migrations/0014_web_drafts.sql"))?;
            }
            if version < 15 {
                tx.execute_batch(include_str!("../../../migrations/0015_signatures.sql"))?;
            }
            if version < 16 {
                tx.execute_batch(include_str!("../../../migrations/0016_plain_text.sql"))?;
            }
            if version < 17 {
                tx.execute_batch(include_str!("../../../migrations/0017_reply_headers.sql"))?;
            }
            if version < 18 {
                tx.execute_batch(include_str!("../../../migrations/0018_sender_rules.sql"))?;
            }
            if version < 19 {
                tx.execute_batch(include_str!("../../../migrations/0019_message_search.sql"))?;
            }
            if version < 21 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0021_draft_attachments.sql"
                ))?;
            }
            if version < 22 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0022_queue_failure_status.sql"
                ))?;
            }
            if version < 24 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0024_account_sender_rules.sql"
                ))?;
            }
            if version < 25 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0025_domain_ownership.sql"
                ))?;
            }
            if version < 26 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0026_forward_destinations.sql"
                ))?;
            }
            if version < 27 {
                tx.execute_batch(include_str!("../../../migrations/0027_forward_routes.sql"))?;
            }
            if version < 28 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0028_internal_date_offset.sql"
                ))?;
            }
            if version < 29 {
                tx.execute_batch(include_str!("../../../migrations/0029_admin_events.sql"))?;
            }
            if version < 30 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0030_queue_enhanced_status.sql"
                ))?;
            }
            if version < 31 {
                tx.execute_batch(include_str!("../../../migrations/0031_mail_traffic.sql"))?;
            }
            if version < 32 {
                tx.execute_batch(include_str!("../../../migrations/0032_spam_traffic.sql"))?;
            }
            if version < 33 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0033_dns_verification.sql"
                ))?;
            }
            if version < 34 {
                tx.execute_batch(include_str!("../../../migrations/0034_dns_schedule.sql"))?;
            }
            if version < 35 {
                tx.execute_batch(include_str!("../../../migrations/0035_inbound_dkim.sql"))?;
            }
            if version < 36 {
                tx.execute_batch(include_str!("../../../migrations/0036_inbound_spf.sql"))?;
            }
            if version < 37 {
                tx.execute_batch(include_str!("../../../migrations/0037_inbound_dmarc.sql"))?;
            }
            if version < 38 {
                tx.execute_batch(include_str!("../../../migrations/0038_domain_traffic.sql"))?;
            }
            if version < 39 {
                tx.execute_batch(include_str!("../../../migrations/0039_draft_senders.sql"))?;
            }
            if version < 40 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0040_queue_attempt_time.sql"
                ))?;
            }
            if version < 41 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0041_queue_expiry_index.sql"
                ))?;
            }
            if version < 42 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0042_draft_reply_sources.sql"
                ))?;
            }
            if version < 43 {
                tx.execute_batch(include_str!("../../../migrations/0043_app_passwords.sql"))?;
            }
            if version < 44 {
                tx.execute_batch(include_str!("../../../migrations/0044_two_factor.sql"))?;
            }
            if version < 45 {
                tx.execute_batch(include_str!("../../../migrations/0045_login_device.sql"))?;
            }
            if version < 46 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0046_queue_state_pages.sql"
                ))?;
            }
            if version < 47 {
                tx.execute_batch(include_str!("../../../migrations/0047_original_digest.sql"))?;
            }
            if version < 48 {
                // Older search documents contain only the original MIME filenames.
                search::rebuild_documents(&tx, &directory.path)?;
            }
            if version < 49 {
                tx.execute_batch(include_str!("../../../migrations/0049_queue_recipient.sql"))?;
            }
            if version < 50 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0050_server_sender_rules.sql"
                ))?;
            }
            if version < 51 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0051_search_addresses.sql"
                ))?;
                search::backfill_addresses(&tx, &directory.path)?;
            }
            if version < 52 {
                tx.execute_batch(include_str!("../../../migrations/0052_address_fts.sql"))?;
            }
            if version < 53 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0053_queue_temporary_status.sql"
                ))?;
            }
            if version < 54 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0054_forwarded_traffic.sql"
                ))?;
            }
            if version < 55 {
                forwarding::revoke_existing_local_destinations(&tx)?;
            }
            if version < 56 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0056_queue_temporary_reply.sql"
                ))?;
            }
            if version < 57 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0057_spam_content_policy.sql"
                ))?;
            }
            if version < 58 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0058_domain_content_policy.sql"
                ))?;
            }
            if version < 59 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0059_account_content_policy.sql"
                ))?;
            }
            if version < 60 {
                tx.execute_batch(include_str!("../../../migrations/0060_backup_schedule.sql"))?;
            }
            if version < 61 {
                tx.execute_batch(include_str!(
                    "../../../migrations/0061_ownership_rechecks.sql"
                ))?;
            }
            if version < 62 {
                tx.execute_batch(include_str!("../../../migrations/0062_domain_favicons.sql"))?;
            }
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        validate_database(&db, DatabaseCheck::Quick)?;
        validate_metadata(&db, SCHEMA_VERSION)?;
        let cleanup_guard = backup::originals_lock(&directory.path)?;
        cleanup_guard.lock()?;
        let health = inspect(&db, &directory.path, true)?;
        drop(cleanup_guard);
        if health.damaged_originals != 0 {
            return Err(Error::Integrity.into());
        }
        let recovery = db.transaction()?;
        recovery.execute(
            "UPDATE delivery_queue SET state='pending' WHERE state='sending'",
            [],
        )?;
        recovery.execute(
            "UPDATE ownership_rechecks SET lease=NULL,due_at=0 WHERE lease IS NOT NULL",
            [],
        )?;
        Db(&recovery, &directory.path).expire_pending_deliveries()?;
        recovery.commit()?;
        db.execute("DELETE FROM sessions WHERE expires<=unixepoch()", [])?;
        #[cfg(unix)]
        {
            for path in [directory.path.join("database"), directory.path.clone()] {
                File::open(path)?.sync_all()?;
            }
            if let Some(parent) = directory.path.parent() {
                File::open(parent)?.sync_all()?;
            }
        }
        tracing::info!(
            temporary = health.temporary_files,
            orphans = health.orphan_files,
            "Storage recovery completed"
        );
        let (send, receive) = mpsc::sync_channel::<Job>(32);
        let directory_path = directory.path.clone();
        let revision = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let worker_revision = revision.clone();
        let worker = thread::Builder::new()
            .name("rmail-database".into())
            .spawn(move || {
                let interval = std::time::Duration::from_secs(5);
                let mut cleanup_cursor = 0;
                let mut next_sweep = std::time::Instant::now() + interval;
                loop {
                    match receive.recv_timeout(
                        next_sweep.saturating_duration_since(std::time::Instant::now()),
                    ) {
                        Ok(job) => {
                            let before = db.total_changes();
                            job(&mut db);
                            if db.total_changes() != before {
                                worker_revision.fetch_add(1, std::sync::atomic::Ordering::Release);
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if std::time::Instant::now() >= next_sweep {
                        if mailboxes::reclaim_files(&db, &directory_path, &mut cleanup_cursor)
                            .is_err()
                        {
                            tracing::warn!("Message file cleanup deferred");
                        }
                        if dkim::sweep_domain_key(&db, &directory_path).is_err() {
                            tracing::warn!("Deleted domain key cleanup deferred");
                        }
                        next_sweep = std::time::Instant::now() + interval;
                    }
                }
            })?;
        Ok(Self(Arc::new(Worker {
            revision,
            jobs: Some(send),
            thread: Some(worker),
            directory,
        })))
    }

    fn dispatch<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (send, receive) = mpsc::sync_channel(1);
        self.0
            .jobs
            .as_ref()
            .ok_or(Error::Storage)?
            .send(Box::new(move |db| {
                let _ = send.send(f(db));
            }))
            .map_err(|_| Error::Storage)?;
        receive.recv().map_err(|_| Error::Storage)?
    }
}

impl LocalStore {
    fn named_snapshot(&self, name: &str) -> Result<std::path::PathBuf> {
        if name.starts_with('.') || Path::new(name).file_name() != Some(std::ffi::OsStr::new(name))
        {
            return Err(Error::Invalid);
        }
        let root = self.0.directory.path.join("backups");
        if !root.symlink_metadata().map_err(io_error)?.is_dir() {
            return Err(Error::Storage);
        }
        let snapshot = root.join(name);
        match snapshot.symlink_metadata() {
            Ok(metadata) if metadata.is_dir() => (),
            Ok(_) => return Err(Error::Missing),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Error::Missing),
            Err(error) => return Err(io_error(error)),
        }
        Ok(snapshot)
    }
}

impl Store for LocalStore {
    fn backup_names(&self, after: &str, limit: u16) -> Result<Vec<String>> {
        backup::names(&self.0.directory.path.join("backups"), after, limit).map_err(io_error)
    }

    fn restore_server_snapshot(&self, actor: rmail_core::Id, name: &str) -> Result<()> {
        let snapshot = self.named_snapshot(name)?;
        let restores = self.0.directory.path.join("restores");
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&restores) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(io_error(error)),
        }
        if !restores.symlink_metadata().map_err(io_error)?.is_dir() {
            return Err(Error::Storage);
        }
        let target = restores.join(name);
        match target.symlink_metadata() {
            Ok(_) => return Err(Error::Conflict),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(io_error(error)),
        }
        let change = rmail_core::AdminChange::BackupRestoreRequested(name.to_owned());
        self.transaction(move |db| db.record_change(actor, change))?;
        restore(&snapshot, &target).map_err(|error| {
            tracing::warn!(%error, "Server backup restore failed");
            backup::operation_error(error.as_ref(), Error::Storage)
        })
    }

    fn verify_server_snapshot(&self, actor: rmail_core::Id, name: &str) -> Result<()> {
        let snapshot = self.named_snapshot(name)?;
        let change = rmail_core::AdminChange::BackupVerificationRequested(name.to_owned());
        self.transaction(move |db| db.record_change(actor, change))?;
        verify_backup(&snapshot).map_err(|error| {
            tracing::warn!(%error, "Server backup verification failed");
            backup::operation_error(error.as_ref(), Error::Integrity)
        })
    }

    fn backup_to_server(&self, actor: rmail_core::Id, id: &str) -> Result<()> {
        if !original_name(id) {
            return Err(Error::Invalid);
        }
        let root = &self.0.directory.path;
        let name = format!("manual-{id}");
        let destination = root.join("backups").join(&name);
        self.transaction(move |db| {
            db.record_change(actor, rmail_core::AdminChange::BackupRequested(name))
        })?;

        let result = match fs::symlink_metadata(&destination) {
            Ok(metadata) if metadata.is_dir() => verify_backup(&destination),
            Ok(_) => return Err(Error::Conflict),
            Err(error) if error.kind() == io::ErrorKind::NotFound => backup(root, &destination),
            Err(error) => return Err(io_error(error)),
        };
        result.map_err(|error| {
            tracing::warn!(%error, "Manual server backup failed");
            backup::operation_error(error.as_ref(), Error::Storage)
        })
    }

    fn available_disk_bytes(&self) -> Option<u64> {
        rmail_system::available_bytes(&self.0.directory.path).ok()
    }
    fn revision(&self) -> u64 {
        self.0.revision.load(std::sync::atomic::Ordering::Acquire)
    }
    fn transaction<T: Send + 'static>(
        &self,
        f: impl FnOnce(&dyn Records) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let root = self.0.directory.path.clone();
        self.dispatch(move |db| {
            let tx = db.transaction().db()?;
            let value = f(&Db(&tx, &root))?;
            tx.commit().db()?;
            Ok(value)
        })
    }
    type Staged = (NamedTempFile, ring::digest::Digest);
    fn staged_reader(&self, file: &Self::Staged) -> Result<File> {
        file.0.reopen().map_err(io_error)
    }
    fn stage(&self, mut stream: impl Read) -> Result<Self::Staged> {
        let mut file = tempfile::Builder::new()
            .prefix("stage-")
            .suffix(".tmp")
            .tempfile_in(self.0.directory.path.join("temporary"))
            .map_err(io_error)?;
        let mut writer = io::BufWriter::with_capacity(32 * 1024, file.as_file_mut());
        let mut buf = [0u8; 32768];
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        let mut total = 0u64;
        loop {
            let n = match stream.read(&mut buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => other.map_err(io_error)?,
            };
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > MESSAGE_LIMIT {
                return Err(Error::Size);
            }
            writer.write_all(&buf[..n]).map_err(io_error)?;
            digest.update(&buf[..n]);
            #[cfg(test)]
            crash("writing");
        }
        writer.flush().map_err(io_error)?;
        drop(writer);
        file.as_file().sync_all().map_err(io_error)?;
        Ok((file, digest.finish()))
    }
    fn publish<T: Send + 'static>(
        &self,
        (file, digest): Self::Staged,
        record: impl FnOnce(&dyn Records, &str, i64) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let root = self.0.directory.path.clone();
        let folder = root.join("messages");
        let addresses = rmail_core::extract_search_addresses(file.reopen().map_err(io_error)?)?;
        let document = search::extract(file.reopen().map_err(io_error)?)?;
        self.dispatch(move |db| {
            let tx = db.transaction().db()?;
            let records = Db(&tx, &root);
            let id = Uuid::new_v4().to_string();
            let bytes = file.as_file().metadata().map_err(io_error)?.len() as i64;
            tx.execute(
                "INSERT INTO originals(id,bytes,sha256) VALUES(?,?,?)",
                rusqlite::params![id, bytes, digest.as_ref()],
            )
            .db()?;
            let result = record(&records, &id, bytes)?;
            search::insert(&tx, &id, &document)?;
            search::insert_addresses(&tx, &id, &addresses)?;
            publish_file(file, &folder, &id).map_err(io_error)?;
            #[cfg(test)]
            crash("published");
            tx.commit().db()?;
            #[cfg(test)]
            crash("committed");
            Ok(result)
        })
    }
    fn sign_delivery(&self, domain: &str, file: &mut File) -> Result<String> {
        dkim::sign_delivery(self, domain, file)
    }
    fn open_verified_original(&self, id: &str) -> Result<File> {
        let mut file = self.open_original(id)?;
        let id = id.to_owned();
        let (size, hash): (i64, Option<Vec<u8>>) = self.dispatch(move |db| {
            db.query_row(
                "SELECT bytes, sha256 FROM originals WHERE id=?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .db()
        })?;
        verify_original_file(&mut file, size, hash.as_deref())?;
        Ok(file)
    }
    fn open_original(&self, id: &str) -> Result<File> {
        if !original_name(id) {
            return Err(Error::Integrity);
        }
        File::open(self.0.directory.path.join("messages").join(id)).map_err(|_| Error::Integrity)
    }
}
#[cfg(unix)]
fn publish_file(file: NamedTempFile, folder: &Path, id: &str) -> io::Result<()> {
    file.persist_noclobber(folder.join(id))?;
    File::open(folder)?.sync_all()
}
#[cfg(windows)]
fn publish_file(file: NamedTempFile, folder: &Path, id: &str) -> io::Result<()> {
    let path = file.into_temp_path();
    publish_windows(&path, &folder.join(id))
}

#[cfg(windows)]
fn publish_windows(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<u16>>()
    };
    // No replacement flag. Keep the buffers alive until the call returns.
    if unsafe {
        MoveFileExW(
            wide(source).as_ptr(),
            wide(destination).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
fn crash(point: &str) {
    if std::env::var("RMAIL_TEST_CRASH_POINT").as_deref() == Ok(point) {
        std::process::exit(87);
    }
}
#[cfg(test)]
mod tests;
