use rmail_core::{
    AccountSummary, AdminChange, DEFAULT_FOLDERS, DeliveryJob, DeliveryOutcome, DomainSummary,
    Entry, Error, FailureNotice, FailureNoticeStatus, Id, Mailbox, QueueCounts, QueueEntry,
    QueueFilter, QueuePolicy, Records, Result,
};
use rusqlite::{Connection, OptionalExtension, params};

const OWNERSHIP_MAX_AGE_SECONDS: i64 = 3 * 24 * 3600;
const OWNERSHIP_RECHECK_SECONDS: i64 = 24 * 3600;
const OWNERSHIP_RETRY_SECONDS: i64 = 3600;

pub(crate) trait DbResult<T> {
    fn db(self) -> Result<T>;
}
impl<T> DbResult<T> for rusqlite::Result<T> {
    fn db(self) -> Result<T> {
        self.map_err(|e| match e {
            rusqlite::Error::SqliteFailure(code, _)
                if code.code == rusqlite::ErrorCode::DiskFull =>
            {
                Error::StorageFull
            }
            rusqlite::Error::QueryReturnedNoRows => Error::Missing,
            rusqlite::Error::SqliteFailure(code, _)
                if matches!(
                    code.extended_code,
                    rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                        | rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                ) =>
            {
                Error::Conflict
            }
            _ => Error::Storage,
        })
    }
}
pub(crate) struct Db<'a>(pub &'a Connection, pub &'a std::path::Path);
enum AuditTarget {
    Label(String),
    Domain(Id),
    DomainSender { domain: Id, sender: String },
    Administration { principal: Id, domain: Id },
    Account(Id),
}

impl Db<'_> {
    pub(super) fn mailbox_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Mailbox> {
        Ok(Mailbox {
            id: row.get(0)?,
            uid_validity: row.get(0)?,
            name: row.get(1)?,
        })
    }

    pub(super) fn expire_pending_deliveries(&self) -> Result<()> {
        self.0
            .execute(
                "UPDATE delivery_queue SET state='failed',failure_status='5.4.7'
             WHERE state='pending' AND expires<=unixepoch()",
                [],
            )
            .db()?;
        Ok(())
    }

    fn read_check<T: serde::de::DeserializeOwned>(
        &self,
        sql: &str,
        original: &str,
    ) -> Result<Option<T>> {
        let json: Option<String> = self
            .0
            .query_row(sql, [original], |r| r.get(0))
            .optional()
            .db()?;
        json.map(|s| serde_json::from_str(&s).map_err(|_| Error::Integrity))
            .transpose()
    }
    fn write_check<T: serde::Serialize + ?Sized>(
        &self,
        sql: &str,
        original: &str,
        check: &T,
    ) -> Result<()> {
        let json = serde_json::to_string(check).map_err(|_| Error::Integrity)?;
        self.0.execute(sql, params![original, json]).db()?;
        Ok(())
    }

    fn record_event(&self, actor: Id, action: &str, target: AuditTarget) -> Result<()> {
        let subject: String = match target {
            AuditTarget::Label(name) => Ok(name),
            AuditTarget::Domain(id) => {
                self.0
                    .query_row("SELECT name FROM domains WHERE id=?", [id], |r| r.get(0))
            }
            AuditTarget::DomainSender { domain, sender } => self.0.query_row(
                "SELECT name || ' / ' || ?2 FROM domains WHERE id=?1",
                params![domain, sender],
                |row| row.get(0),
            ),
            AuditTarget::Administration { principal, domain } => self.0.query_row(
                "SELECT p.login || ' → ' || d.name FROM principals p, domains d WHERE p.id=? AND d.id=?",
                [principal, domain],
                |row| row.get(0),
            ),
            AuditTarget::Account(id) => self.0.query_row(
                "SELECT p.login FROM accounts a JOIN principals p ON p.id=a.owner WHERE a.id=?",
                [id],
                |r| r.get(0),
            ),
        }
        .db()?;
        self.0.execute("INSERT INTO admin_events(actor,action,subject) VALUES ((SELECT login FROM principals WHERE id=?),?,?)", params![actor,action,subject]).db()?;
        Ok(())
    }
}

fn quota_row(target: rmail_core::QuotaTarget) -> (&'static str, rmail_core::Id) {
    match target {
        rmail_core::QuotaTarget::Domain(id) => ("domains", id),
        rmail_core::QuotaTarget::Account(id) => ("accounts", id),
    }
}
fn changed(n: usize) -> Result<()> {
    if n == 0 { Err(Error::Missing) } else { Ok(()) }
}
fn auth_error(e: Error) -> Error {
    if matches!(e, Error::Missing) {
        Error::Authentication
    } else {
        e
    }
}

fn traffic_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<rmail_core::DailyTraffic> {
    Ok(rmail_core::DailyTraffic {
        utc_day: row.get(0)?,
        received: row.get(1)?,
        submitted: row.get(2)?,
        spam_deliveries: row.get(3)?,
        forwarded_deliveries: row.get(4)?,
    })
}

impl Db<'_> {
    pub(super) fn increment_domain_traffic(
        &self,
        domain: Id,
        received: i64,
        submitted: i64,
        spam: i64,
    ) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO domain_mail_traffic(domain,utc_day,received,submitted,spam_deliveries)
             VALUES(?,unixepoch()/86400,?,?,?) ON CONFLICT(domain,utc_day) DO UPDATE SET
             received=received+excluded.received, submitted=submitted+excluded.submitted,
             spam_deliveries=spam_deliveries+excluded.spam_deliveries",
                params![domain, received, submitted, spam],
            )
            .db()?;
        Ok(())
    }
}

impl Records for Db<'_> {
    fn backup_schedule(&self) -> Result<Option<rmail_core::BackupSchedule>> {
        self.0
            .query_row(
                "SELECT minute_utc, retention_days FROM backup_schedule WHERE id=1",
                [],
                |r| {
                    Ok(rmail_core::BackupSchedule {
                        minute_utc: r.get(0)?,
                        retention_days: r.get(1)?,
                    })
                },
            )
            .optional()
            .db()
    }
    fn set_backup_schedule(&self, schedule: Option<rmail_core::BackupSchedule>) -> Result<()> {
        match schedule {
            Some(s) => self.0.execute("INSERT INTO backup_schedule(id,minute_utc,retention_days) VALUES(1,?,?) ON CONFLICT(id) DO UPDATE SET minute_utc=excluded.minute_utc, retention_days=excluded.retention_days", params![s.minute_utc,s.retention_days]).db()?,
            None => self.0.execute("DELETE FROM backup_schedule WHERE id=1", []).db()?,
        };
        Ok(())
    }

    fn count_message(&self, traffic: rmail_core::MailTraffic, domains: &[&str]) -> Result<()> {
        let (received, submitted) = match traffic {
            rmail_core::MailTraffic::Received => (1, 0),
            rmail_core::MailTraffic::Submitted => (0, 1),
        };
        self.0.execute(
            "INSERT INTO daily_mail_traffic(utc_day,received,submitted) VALUES(unixepoch()/86400,?1,?2)
             ON CONFLICT(utc_day) DO UPDATE SET received=received+excluded.received, submitted=submitted+excluded.submitted",
            params![received, submitted],
        ).db()?;
        for &name in domains {
            let domain = self
                .0
                .query_row("SELECT id FROM domains WHERE name=?", [name], |row| {
                    row.get(0)
                })
                .db()?;
            self.increment_domain_traffic(domain, received, submitted, 0)?;
        }
        Ok(())
    }

    fn monthly_forwarding(&self, domain: Id) -> Result<Vec<rmail_core::MonthlyForwarding>> {
        self.0
            .prepare(
                "WITH RECURSIVE coverage(first_day) AS (
                SELECT min(utc_day) FROM domain_forwarded_traffic WHERE domain=?1
             ), months(start) AS (
                SELECT max(date(first_day*86400,'unixepoch','start of month'),
                           date('now','start of month','-11 months')) FROM coverage
                UNION ALL SELECT date(start,'+1 month') FROM months
                WHERE start<date('now','start of month')
             )
             SELECT strftime('%Y-%m',start), coalesce(sum(deliveries),0),
                    first_day<unixepoch(start)/86400 AND start<date('now','start of month')
             FROM months CROSS JOIN coverage LEFT JOIN domain_forwarded_traffic
               ON domain=?1 AND utc_day>=unixepoch(start)/86400
                           AND utc_day<unixepoch(start,'+1 month')/86400
             WHERE start IS NOT NULL GROUP BY start ORDER BY start DESC",
            )
            .db()?
            .query_map([domain], |row| {
                Ok(rmail_core::MonthlyForwarding {
                    month: row.get(0)?,
                    deliveries: row.get(1)?,
                    complete: row.get(2)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn admin_mail_entries(
        &self,
        domain: Option<Id>,
        folder: &str,
        offset: u32,
    ) -> Result<Vec<rmail_core::AdminMailEntry>> {
        self.0
            .prepare(
                "SELECT a.local || '@' || d.name, e.internal_date, o.bytes, m.id, e.uid
            FROM mailboxes m JOIN accounts a ON a.id=m.account JOIN domains d ON d.id=a.domain
            JOIN entries e ON e.mailbox=m.id JOIN originals o ON o.id=e.original
            WHERE m.name=?1 AND (?2 IS NULL OR d.id=?2)
            ORDER BY e.internal_date DESC,m.id DESC,e.uid DESC LIMIT ?4 OFFSET ?3",
            )
            .db()?
            .query_map(rusqlite::params![folder, domain, offset, rmail_core::AdminMailEntry::PAGE_SIZE as i64 + 1], |r| {
                Ok(rmail_core::AdminMailEntry {
                    mailbox: r.get(3)?,
                    uid: r.get(4)?,
                    address: r.get(0)?,
                    date: r.get(1)?,
                    bytes: r.get(2)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn domain_traffic(&self, domain: Id) -> Result<Vec<rmail_core::DailyTraffic>> {
        self.0
            .prepare(
                "WITH RECURSIVE days(day) AS (
            SELECT max(min(utc_day),unixepoch()/86400-6) FROM domain_mail_traffic WHERE domain=?1
            UNION ALL SELECT day+1 FROM days WHERE day<unixepoch()/86400)
            SELECT day,coalesce(received,0),coalesce(submitted,0),coalesce(spam_deliveries,0),
                CASE WHEN day >= (SELECT min(utc_day) FROM domain_forwarded_traffic WHERE domain=?1)
                     THEN coalesce(f.deliveries,0) END
            FROM days LEFT JOIN domain_mail_traffic t ON t.domain=?1 AND t.utc_day=day
            LEFT JOIN domain_forwarded_traffic f ON f.domain=?1 AND f.utc_day=day
            WHERE day<=unixepoch()/86400 ORDER BY day",
            )
            .db()?
            .query_map([domain], traffic_row)
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn server_statistics(&self) -> Result<rmail_core::ServerStatistics> {
        let daily_traffic = self
            .0
            .prepare(
                "WITH RECURSIVE days(day) AS (
                SELECT max(min(utc_day),unixepoch()/86400-6) FROM daily_mail_traffic
                UNION ALL SELECT day+1 FROM days WHERE day<unixepoch()/86400
             ) SELECT day,coalesce(received,0),coalesce(submitted,0),
                CASE WHEN day >= (SELECT min(utc_day) FROM daily_spam_deliveries)
                     THEN coalesce(s.deliveries,0) END, NULL FROM days
             LEFT JOIN daily_mail_traffic t ON t.utc_day=day
             LEFT JOIN daily_spam_deliveries s ON s.utc_day=day WHERE day<=unixepoch()/86400 ORDER BY day",
            )
            .db()?
            .query_map([], traffic_row)
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()?;
        self.0.query_row(
            "SELECT (SELECT count(*) FROM domains), (SELECT count(*) FROM accounts),
                    (SELECT coalesce(sum(used), 0) FROM domains),
                    count(*) FILTER (WHERE state='pending'), count(*) FILTER (WHERE state='sending'),
                    count(*) FILTER (WHERE state='delivered'), count(*) FILTER (WHERE state='failed'),
                    count(*) FILTER (WHERE state='cancelled') FROM delivery_queue",
            [], |row| Ok(rmail_core::ServerStatistics {
                daily_traffic, domains: row.get(0)?, accounts: row.get(1)?, mailbox_bytes: row.get(2)?,
                queue: rmail_core::QueueCounts {
                    pending: row.get(3)?, sending: row.get(4)?, delivered: row.get(5)?,
                    failed: row.get(6)?, cancelled: row.get(7)?,
                }
            })
        ).db()
    }

    fn administrator_directory(
        &self,
        domain: Id,
        after: Id,
        limit: u16,
    ) -> Result<Vec<rmail_core::Administrator>> {
        let sql="SELECT a.id,p.login FROM domain_admins g JOIN accounts a ON a.owner=g.principal
                 JOIN principals p ON p.id=g.principal WHERE g.domain=? AND a.id>? ORDER BY a.id LIMIT ?";
        self.0
            .prepare(sql)
            .db()?
            .query_map(params![domain, after, limit], |r| {
                Ok(rmail_core::Administrator {
                    id: r.get(0)?,
                    address: r.get(1)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()
    }
    fn domain_directory(
        &self,
        actor: Id,
        all: bool,
        after: Id,
        limit: u16,
    ) -> Result<Vec<DomainSummary>> {
        let sql = "SELECT d.id, d.name, d.active, d.quota, d.used,
                          (SELECT count(*) FROM accounts a WHERE a.domain=d.id),d.daily_limit,
                          CASE WHEN d.send_day=unixepoch()/86400 THEN d.sent ELSE 0 END, dns.hostname, proof.verified_at,
                          (SELECT coalesce(max(a.id),0) FROM accounts a WHERE a.domain=d.id)
                   FROM domains d LEFT JOIN domain_dns dns ON dns.domain=d.id
                   LEFT JOIN domain_ownership proof ON proof.domain=d.id
                   WHERE d.id>? AND (? OR EXISTS
                     (SELECT 1 FROM domain_admins g WHERE g.principal=? AND g.domain=d.id))
                   ORDER BY d.id LIMIT ?";
        self.0
            .prepare(sql)
            .db()?
            .query_map(params![after, all, actor, limit], |r| {
                Ok(DomainSummary {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    active: r.get(2)?,
                    quota: r.get(3)?,
                    used: r.get(4)?,
                    account_count: r.get(5)?,
                    membership: format!("{}:{}", r.get::<_, i64>(5)?, r.get::<_, Id>(10)?),
                    daily_limit: r.get(6)?,
                    sent_today: r.get(7)?,
                    mail_hostname: r.get(8)?,
                    ownership_verified_at: r.get(9)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()
    }
    fn account_directory(
        &self,
        domain: Id,
        server_admin: bool,
        after: Id,
        limit: u16,
    ) -> Result<Vec<AccountSummary>> {
        let sql = "SELECT a.id,p.login,a.active,a.quota,a.used,a.daily_limit,
                   CASE WHEN a.send_day=unixepoch()/86400 THEN a.sent ELSE 0 END,
                   (? OR (p.server_admin=0 AND NOT EXISTS (SELECT 1 FROM domain_admins g WHERE g.principal=p.id)))
                   FROM accounts a
                   JOIN principals p ON p.id=a.owner WHERE a.domain=? AND a.id>? ORDER BY a.id LIMIT ?";
        self.0
            .prepare(sql)
            .db()?
            .query_map(params![server_admin, domain, after, limit], |r| {
                Ok(AccountSummary {
                    can_reset_password: r.get(7)?,
                    id: r.get(0)?,
                    address: r.get(1)?,
                    active: r.get(2)?,
                    quota: r.get(3)?,
                    used: r.get(4)?,
                    daily_limit: r.get(5)?,
                    sent_today: r.get(6)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()
    }
    fn domain_exists(&self, domain: Id) -> Result<()> {
        self.0
            .query_row("SELECT 1 FROM domains WHERE id=?", [domain], |_| Ok(()))
            .db()
    }
    fn has_domain_grant(&self, actor: Id) -> Result<bool> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM domain_admins WHERE principal=?)",
                [actor],
                |r| r.get(0),
            )
            .db()
    }
    fn remove_grant(&self, actor: Id, principal: Id, domain: Id) -> Result<()> {
        let removed = self
            .0
            .execute(
                "DELETE FROM domain_admins WHERE principal=? AND domain=?",
                params![principal, domain],
            )
            .db()?;
        if removed != 0 {
            self.record_change(actor, AdminChange::DomainAdminRevoked { principal, domain })?;
        }
        Ok(())
    }
    fn signature(&self, account: Id) -> Result<String> {
        self.0
            .query_row(
                "SELECT markdown FROM account_signatures WHERE account=?",
                [account],
                |row| row.get(0),
            )
            .optional()
            .db()
            .map(Option::unwrap_or_default)
    }
    fn set_signature(&self, account: Id, markdown: &str) -> Result<()> {
        if markdown.is_empty() {
            self.0
                .execute("DELETE FROM account_signatures WHERE account=?", [account])
                .db()?;
        } else {
            self.0
                .execute(
                    "INSERT INTO account_signatures(account,markdown) VALUES(?,?)
                ON CONFLICT(account) DO UPDATE SET markdown=excluded.markdown",
                    params![account, markdown],
                )
                .db()?;
        }
        Ok(())
    }
    fn ui_locale(&self, principal: Option<Id>) -> Result<Option<String>> {
        match principal {
            Some(id) => self
                .0
                .query_row(
                    "SELECT locale FROM ui_preferences WHERE principal=?",
                    [id],
                    |r| r.get(0),
                )
                .optional()
                .db(),
            None => self
                .0
                .query_row(
                    "SELECT value FROM settings WHERE key='ui_locale'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .db(),
        }
    }
    fn set_ui_locale(&self, principal: Option<Id>, locale: Option<&str>) -> Result<()> {
        match (principal,locale) {
            (Some(id),Some(tag))=>self.0.execute("INSERT INTO ui_preferences(principal,locale) VALUES(?,?) ON CONFLICT(principal) DO UPDATE SET locale=excluded.locale",params![id,tag]),
            (Some(id),None)=>self.0.execute("DELETE FROM ui_preferences WHERE principal=?", [id]),
            (None,Some(tag))=>self.0.execute("INSERT INTO settings(key,value) VALUES('ui_locale',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[tag]),
            (None,None)=>self.0.execute("DELETE FROM settings WHERE key='ui_locale'",[]),
        }.db()?;
        Ok(())
    }
    fn setup_required(&self) -> Result<bool> {
        self.0
            .query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM principals) OR (
                    EXISTS(SELECT 1 FROM settings WHERE key='scoped_restore_setup') AND
                    NOT EXISTS(SELECT 1 FROM principals WHERE server_admin=1))",
                [],
                |row| row.get(0),
            )
            .db()
    }
    fn bootstrap(&self, login: &str, verifier: &str) -> Result<()> {
        if !self.setup_required()? {
            return Err(Error::Conflict);
        }
        self.0
            .execute(
                "INSERT INTO principals(login,verifier,server_admin) VALUES (?,?,1)",
                params![login, verifier],
            )
            .db()?;
        self.0
            .execute("DELETE FROM settings WHERE key='scoped_restore_setup'", [])
            .db()?;
        Ok(())
    }
    fn credential(&self, login: &str) -> Result<(Id, String)> {
        self.0
            .query_row(
                "SELECT id,verifier FROM active_principals WHERE login=?",
                [login],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .db()
            .map_err(auth_error)
    }
    fn recovery_principal(&self, login: &str) -> Result<Id> {
        self.0
            .query_row("SELECT id FROM principals WHERE login=?", [login], |r| {
                r.get(0)
            })
            .db()
    }
    fn verifier(&self, p: Id) -> Result<String> {
        self.0
            .query_row("SELECT verifier FROM principals WHERE id=?", [p], |r| {
                r.get(0)
            })
            .db()
            .map_err(auth_error)
    }
    fn replace_password(&self, p: Id, expected: &str, verifier: &str) -> Result<()> {
        let n = self
            .0
            .execute(
                "UPDATE principals SET verifier=? WHERE id=? AND verifier=?",
                params![verifier, p, expected],
            )
            .db()?;
        changed(n).map_err(auth_error)?;
        self.0
            .execute("DELETE FROM app_passwords WHERE principal=?", [p])
            .db()?;
        self.0
            .execute("DELETE FROM sessions WHERE principal=?", [p])
            .db()?;
        Ok(())
    }
    fn record_login(
        &self,
        principal: Id,
        source: rmail_core::SessionSource,
        success: bool,
        app: Option<Id>,
    ) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO login_history(principal,source,success,app_label) VALUES(?1,?2,?3,
                 (SELECT label FROM app_passwords WHERE principal=?1 AND id=?4 AND ?3))",
                params![principal, source.as_str(), success, app],
            )
            .db()?;
        self.0
            .execute(
                "DELETE FROM login_history WHERE principal=?1 AND id<=(
            SELECT id FROM login_history WHERE principal=?1 ORDER BY id DESC LIMIT 1 OFFSET 100
        )",
                [principal],
            )
            .db()?;
        Ok(())
    }
    fn login_history(
        &self,
        principal: Id,
        before: Id,
        limit: u16,
    ) -> Result<Vec<rmail_core::LoginEvent>> {
        let sql = "SELECT id,occurred,source,success,app_label FROM login_history
                   WHERE principal=?1 AND (?2=0 OR id<?2) ORDER BY id DESC LIMIT ?3";
        self.0
            .prepare(sql)
            .db()?
            .query_map(params![principal, before, limit], |row| {
                Ok(rmail_core::LoginEvent {
                    id: row.get(0)?,
                    occurred: row.get(1)?,
                    source: row.get(2)?,
                    success: row.get(3)?,
                    app_label: row.get(4)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn sessions(
        &self,
        p: Id,
        current: &[u8],
        after: Id,
        limit: u16,
    ) -> Result<Vec<rmail_core::SessionSummary>> {
        let sql = "SELECT s.id,s.source,s.created,s.expires,s.digest=?,a.label FROM sessions s
            LEFT JOIN app_passwords a ON a.id=s.app_password AND a.principal=s.principal
            WHERE s.principal=? AND s.id>? AND s.expires>unixepoch() ORDER BY s.id LIMIT ?";
        self.0
            .prepare(sql)
            .db()?
            .query_map(params![current, p, after, limit], |r| {
                Ok(rmail_core::SessionSummary {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    created: r.get(2)?,
                    expires: r.get(3)?,
                    current: r.get(4)?,
                    app_label: r.get(5)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }

    fn revoke_session(&self, p: Id, id: Id) -> Result<()> {
        changed(
            self.0
                .execute(
                    "DELETE FROM sessions WHERE principal=? AND id=? AND expires>unixepoch()",
                    params![p, id],
                )
                .db()?,
        )
    }
    fn two_factor(&self, p: Id) -> Result<Option<(String, i64)>> {
        self.0
            .query_row(
                "SELECT secret,last_counter FROM two_factor WHERE principal=?",
                [p],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .db()
    }
    fn set_factor(&self, p: Id, secret: &str, counter: i64) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO two_factor(principal,secret,last_counter) VALUES(?,?,?)",
                params![p, secret, counter],
            )
            .db()?;
        Ok(())
    }
    fn consume_factor(&self, p: Id, counter: i64) -> Result<()> {
        changed(
            self.0
                .execute(
                    "UPDATE two_factor SET last_counter=?2 WHERE principal=?1 AND last_counter<?2",
                    params![p, counter],
                )
                .db()?,
        )
        .map_err(auth_error)
    }
    fn remove_factor(&self, p: Id) -> Result<()> {
        self.0
            .execute("DELETE FROM two_factor WHERE principal=?", [p])
            .db()?;
        Ok(())
    }
    fn revoke_other_sessions(&self, p: Id, current: &[u8]) -> Result<()> {
        self.0
            .execute(
                "DELETE FROM sessions WHERE principal=? AND digest<>?",
                params![p, current],
            )
            .db()?;
        Ok(())
    }
    fn app_password_id(&self, p: Id, digest: &[u8]) -> Result<Option<Id>> {
        self.0
            .query_row(
                "SELECT id FROM app_passwords WHERE principal=? AND digest=?",
                params![p, digest],
                |r| r.get(0),
            )
            .optional()
            .db()
    }
    fn create_app_password(&self, p: Id, label: &str, digest: &[u8]) -> Result<Id> {
        let n = self
            .0
            .execute(
                "INSERT INTO app_passwords(principal,label,digest)
            SELECT ?1,?2,?3 WHERE (SELECT count(*) FROM app_passwords WHERE principal=?1)<32",
                params![p, label, digest],
            )
            .db()?;
        if n == 0 {
            return Err(Error::Quota);
        }
        Ok(self.0.last_insert_rowid())
    }
    fn app_passwords(&self, p: Id) -> Result<Vec<rmail_core::AppPassword>> {
        self.0
            .prepare("SELECT id,label,created FROM app_passwords WHERE principal=? ORDER BY id")
            .db()?
            .query_map([p], |r| {
                Ok(rmail_core::AppPassword {
                    id: r.get(0)?,
                    label: r.get(1)?,
                    created: r.get(2)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }
    fn revoke_app_password(&self, p: Id, id: Id) -> Result<()> {
        changed(
            self.0
                .execute(
                    "DELETE FROM app_passwords WHERE principal=? AND id=?",
                    params![p, id],
                )
                .db()?,
        )
    }
    fn issue(
        &self,
        p: Id,
        expected: &str,
        digest: &[u8],
        source: rmail_core::SessionSource,
        app_password: Option<Id>,
    ) -> Result<()> {
        let sql = "INSERT INTO sessions(digest,principal,expires,created,source,app_password)
                   SELECT ?1,id,unixepoch()+86400,unixepoch(),?4,?5
                   FROM active_principals
                   WHERE id=?2 AND verifier=?3";
        let n = self
            .0
            .execute(
                sql,
                params![digest, p, expected, source.as_str(), app_password],
            )
            .db()?;
        changed(n).map_err(auth_error)?;
        self.0
            .execute(
                "DELETE FROM sessions WHERE id IN (
            SELECT id FROM sessions WHERE expires<=unixepoch() ORDER BY expires LIMIT 32
        )",
                [],
            )
            .db()?;
        Ok(())
    }
    fn principal(&self, digest: &[u8]) -> Result<Id> {
        let sql = "SELECT p.id
                   FROM sessions s
                   JOIN active_principals p ON p.id=s.principal
                   WHERE digest=? AND expires>unixepoch()";
        self.0
            .query_row(sql, [digest], |r| r.get(0))
            .db()
            .map_err(auth_error)
    }
    fn revoke(&self, digest: &[u8]) -> Result<()> {
        self.0
            .execute("DELETE FROM sessions WHERE digest=?", [digest])
            .db()?;
        Ok(())
    }
    fn server_admin(&self, p: Id) -> Result<bool> {
        self.0
            .query_row("SELECT server_admin FROM principals WHERE id=?", [p], |r| {
                r.get(0)
            })
            .db()
    }
    fn domain_admin(&self, p: Id, domain: Id) -> Result<bool> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM domain_admins WHERE principal=? AND domain=?)",
                [p, domain],
                |r| r.get(0),
            )
            .db()
    }
    fn grant(&self, actor: Id, principal: Id, domain: Id) -> Result<()> {
        let added = self
            .0
            .execute(
                "INSERT INTO domain_admins VALUES(?,?) ON CONFLICT DO NOTHING",
                [principal, domain],
            )
            .db()?;
        if added != 0 {
            self.record_change(actor, AdminChange::DomainAdminGranted { principal, domain })?;
        }
        Ok(())
    }
    fn domain(&self, name: &str, quota: i64) -> Result<Id> {
        super::dkim::reclaim_domain_key(self.0, self.1, name)?;
        self.0
            .execute(
                "INSERT INTO domains(id,name,quota) SELECT
                 max(coalesce((SELECT max(id) FROM domains),0),
                     coalesce((SELECT CAST(value AS INTEGER) FROM settings WHERE key='deleted_domain_id'),0))+1,?,?",
                params![name, quota],
            )
            .db()?;
        let id = self.0.last_insert_rowid();
        super::forwarding::revoke_destinations_in_domain(self.0, name).db()?;
        Ok(id)
    }
    fn charge_submission(&self, principal: Id, recipients: i64) -> Result<()> {
        let (account, domain, day): (Id, Id, i64) = self
            .0
            .query_row(
                "SELECT id,domain,unixepoch()/86400 FROM accounts WHERE owner=?",
                [principal],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .db()?;
        for (table, id) in [("accounts", account), ("domains", domain)] {
            let sql = format!("UPDATE {table} SET send_day=?2, sent=(CASE WHEN send_day=?2 THEN sent ELSE 0 END)+?3
                        WHERE id=?1 AND (daily_limit=0 OR ?3<=daily_limit-(CASE WHEN send_day=?2 THEN sent ELSE 0 END))");
            if self.0.execute(&sql, params![id, day, recipients]).db()? == 0 {
                return Err(Error::SendingLimit);
            }
        }
        Ok(())
    }

    fn quota_usage(&self, target: rmail_core::QuotaTarget) -> Result<rmail_core::QuotaUsage> {
        let (table, id) = quota_row(target);
        let sql = format!(
            "SELECT quota,daily_limit,used, CASE WHEN send_day=unixepoch()/86400 THEN sent ELSE 0 END FROM {table} WHERE id=?"
        );
        self.0
            .query_row(&sql, [id], |r| {
                Ok(rmail_core::QuotaUsage {
                    quota: r.get(0)?,
                    daily_limit: r.get(1)?,
                    used: r.get(2)?,
                    sent_today: r.get(3)?,
                })
            })
            .db()
    }
    fn set_quota(
        &self,
        target: rmail_core::QuotaTarget,
        bytes: Option<i64>,
        daily_limit: Option<i64>,
    ) -> Result<()> {
        let (table, id) = quota_row(target);
        let sql = format!(
            "UPDATE {table} SET quota=coalesce(?1,quota),daily_limit=coalesce(?2,daily_limit) WHERE id=?3"
        );
        changed(self.0.execute(&sql, params![bytes, daily_limit, id]).db()?)
    }
    fn record_change(&self, actor: Id, change: AdminChange) -> Result<()> {
        let (action, target) = match change {
            AdminChange::QuotaChanged(rmail_core::QuotaTarget::Domain(id)) => {
                ("domain_limits_changed", AuditTarget::Domain(id))
            }
            AdminChange::QuotaChanged(rmail_core::QuotaTarget::Account(id)) => {
                ("account_limits_changed", AuditTarget::Account(id))
            }
            AdminChange::DeliveryRetryRequested(id) => (
                "delivery_retry_requested",
                AuditTarget::Label(id.to_string()),
            ),
            AdminChange::DeliveryCancelled(id) => {
                ("delivery_cancelled", AuditTarget::Label(id.to_string()))
            }
            AdminChange::SenderRuleChanged {
                domain,
                sender,
                spam,
            } => match domain {
                Some(domain) => (
                    match spam {
                        Some(true) => "domain_sender_spam",
                        Some(false) => "domain_sender_inbox",
                        None => "domain_sender_removed",
                    },
                    AuditTarget::DomainSender { domain, sender },
                ),
                None => (
                    match spam {
                        Some(true) => "server_sender_spam",
                        Some(false) => "server_sender_inbox",
                        None => "server_sender_removed",
                    },
                    AuditTarget::Label(sender),
                ),
            },
            AdminChange::DomainThresholdChanged(id) => {
                ("domain_content_threshold_changed", AuditTarget::Domain(id))
            }
            AdminChange::ContentThresholdChanged(threshold) => (
                "content_threshold_changed",
                AuditTarget::Label(threshold.to_string()),
            ),
            AdminChange::QueuePolicyChanged(policy) => (
                "queue_policy_changed",
                AuditTarget::Label(format!(
                    "initial={} min, maximum={} min, lifetime={} d",
                    policy.initial_minutes, policy.maximum_minutes, policy.lifetime_days
                )),
            ),

            AdminChange::RelayTestRequested(id) => {
                ("relay_test_requested", AuditTarget::Domain(id))
            }
            AdminChange::BackupScheduleChanged(schedule) => {
                let label = match schedule {
                    Some(s) => format!(
                        "{:02}:{:02} UTC, retention={}",
                        s.minute_utc / 60,
                        s.minute_utc % 60,
                        s.retention_days
                            .map_or_else(|| "unlimited".into(), |days| format!("{days} days"))
                    ),
                    None => "off".into(),
                };
                ("backup_schedule_changed", AuditTarget::Label(label))
            }
            AdminChange::CertificateEnrollmentRequested { staging } => (
                "certificate_enrollment_requested",
                AuditTarget::Label(if staging { "staging" } else { "production" }.to_owned()),
            ),
            AdminChange::EncryptedBackupPrepared(target) => {
                ("encrypted_backup_prepared", AuditTarget::Label(target))
            }
            AdminChange::BackupRequested(name) => ("backup_requested", AuditTarget::Label(name)),
            AdminChange::BackupRestoreRequested(name) => {
                ("backup_restore_requested", AuditTarget::Label(name))
            }
            AdminChange::BackupVerificationRequested(name) => {
                ("backup_verification_requested", AuditTarget::Label(name))
            }
            AdminChange::DomainCreated(id) => ("domain_created", AuditTarget::Domain(id)),
            AdminChange::AccountCreated(id) => ("account_created", AuditTarget::Account(id)),
            AdminChange::PasswordReset(id) => ("password_reset", AuditTarget::Account(id)),
            AdminChange::DomainAdminGranted { principal, domain } => (
                "admin_granted",
                AuditTarget::Administration { principal, domain },
            ),
            AdminChange::DomainAdminRevoked { principal, domain } => (
                "admin_revoked",
                AuditTarget::Administration { principal, domain },
            ),
        };
        self.record_event(actor, action, target)
    }

    fn admin_events(
        &self,
        after: Id,
        limit: u16,
        filter: &rmail_core::AuditFilter,
    ) -> Result<Vec<rmail_core::AdminEvent>> {
        let upper = if after == 0 { Id::MAX } else { after - 1 };
        let mut statement = self.0.prepare(
            "SELECT id, occurred, actor, action, subject FROM admin_events
             WHERE id <= ?1 AND (?2 = '' OR action = ?2)
               AND (?3 = '' OR instr(lower(actor), lower(?3)) > 0 OR instr(lower(subject), lower(?3)) > 0)
             ORDER BY id DESC LIMIT ?4"
        ).db()?;
        let rows = statement
            .query_map(
                params![upper, filter.action, filter.query.trim(), limit],
                |row| {
                    Ok(rmail_core::AdminEvent {
                        id: row.get(0)?,
                        occurred: row.get(1)?,
                        actor: row.get(2)?,
                        action: row.get(3)?,
                        subject: row.get(4)?,
                    })
                },
            )
            .db()?;
        rows.collect::<rusqlite::Result<_>>().db()
    }

    fn domain_active(&self, actor: Id, id: Id, enabled: bool) -> Result<()> {
        let updated = self
            .0
            .execute(
                "UPDATE domains SET active=?1 WHERE id=?2 AND active<>?1",
                params![enabled, id],
            )
            .db()?;
        if updated == 0 {
            self.domain_exists(id)?;
            return Ok(());
        }
        self.record_event(
            actor,
            if enabled {
                "domain_enabled"
            } else {
                "domain_disabled"
            },
            AuditTarget::Domain(id),
        )?;
        if !enabled {
            let sql = "DELETE
                   FROM sessions
                   WHERE principal IN (SELECT owner
                   FROM accounts
                   WHERE domain=?)";
            self.0.execute(sql, [id]).db()?;
        }
        Ok(())
    }
    fn account(&self, domain: Id, local: &str, verifier: &str, quota: i64) -> Result<Id> {
        let name: String = self
            .0
            .query_row("SELECT name FROM domains WHERE id=?", [domain], |r| {
                r.get(0)
            })
            .db()?;
        self.0
            .execute(
                "INSERT INTO principals(id,login,verifier) SELECT
                 max(coalesce((SELECT max(id) FROM principals),0),
                     coalesce((SELECT CAST(value AS INTEGER) FROM settings WHERE key='deleted_principal_id'),0))+1,?,?",
                params![format!("{local}@{name}"), verifier],
            )
            .db()?;
        self.0
            .execute(
                "INSERT INTO accounts(id,domain,owner,local,quota) SELECT
                 max(coalesce((SELECT max(id) FROM accounts),0),
                     coalesce((SELECT CAST(value AS INTEGER) FROM settings WHERE key='deleted_account_id'),0))+1,
                 ?,last_insert_rowid(),?,?",
                params![domain, local, quota],
            )
            .db()?;
        let id = self.0.last_insert_rowid();
        for folder in DEFAULT_FOLDERS {
            self.0
                .execute(
                    "INSERT INTO mailboxes(account,name) VALUES(?,?)",
                    params![id, folder],
                )
                .db()?;
        }
        Ok(id)
    }
    fn account_deletion_preview(&self, id: Id) -> Result<rmail_core::AccountDeletionPreview> {
        self.0.query_row(
            "SELECT a.local || '@' || d.name,
             (SELECT count(*) FROM mailboxes WHERE account=a.id),
             (SELECT count(*) FROM entries e JOIN mailboxes m ON m.id=e.mailbox WHERE m.account=a.id),
             (SELECT count(*) FROM web_drafts WHERE account=a.id),
             (SELECT count(*) FROM delivery_queue WHERE owner=a.owner AND state IN ('pending','sending')),
             (SELECT count(*) FROM local_addresses WHERE domain=a.domain AND account=a.id AND local<>a.local),
             EXISTS(SELECT 1 FROM catch_all WHERE domain=a.domain AND account=a.id)
             FROM accounts a JOIN domains d ON d.id=a.domain WHERE a.id=?",
            [id], |r| Ok(rmail_core::AccountDeletionPreview {
                address: r.get(0)?, folders: r.get(1)?, messages: r.get(2)?,
                drafts: r.get(3)?, outstanding_deliveries: r.get(4)?,
                aliases: r.get(5)?, catch_all: r.get(6)?,
            }),
        ).db()
    }
    fn account_domain(&self, id: Id) -> Result<Id> {
        self.0
            .query_row("SELECT domain FROM accounts WHERE id=?", [id], |r| r.get(0))
            .db()
    }
    fn owned_local_parts(
        &self,
        account: Id,
        candidates: &[String],
    ) -> Result<std::collections::HashSet<String>> {
        if candidates.is_empty() {
            return Ok(Default::default());
        }
        let names = serde_json::to_string(candidates).map_err(|_| Error::Integrity)?;
        self.0
            .prepare(
                "SELECT l.local FROM accounts a CROSS JOIN json_each(?2) AS candidate
             CROSS JOIN local_addresses l ON l.domain=a.domain AND l.local=candidate.value
             WHERE a.id=?1 AND l.account=a.id",
            )
            .db()?
            .query_map(params![account, names], |row| row.get(0))
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }
    fn sender_aliases(&self, account: Id, after: &str, limit: u16) -> Result<Vec<String>> {
        self.0.prepare("SELECT l.local FROM accounts a JOIN local_addresses l ON l.domain=a.domain AND l.account=a.id
            WHERE a.id=? AND l.local<>a.local AND l.local>? ORDER BY l.local LIMIT ?").db()?
            .query_map(params![account,after,limit], |r|r.get(0)).db()?.collect::<rusqlite::Result<_>>().db()
    }
    fn primary_address(&self, account: Id) -> Result<String> {
        self.0.query_row("SELECT a.local || '@' || d.name FROM accounts a JOIN domains d ON d.id=a.domain WHERE a.id=?",[account],|r|r.get(0)).db()
    }
    fn account_owner(&self, id: Id) -> Result<Id> {
        self.0
            .query_row("SELECT owner FROM accounts WHERE id=?", [id], |r| r.get(0))
            .db()
    }
    fn delete_domain(&self, actor: Id, domain: Id, membership: Option<&str>) -> Result<()> {
        if let Some(expected) = membership {
            let (count, latest): (i64, Id) = self
                .0
                .query_row(
                    "SELECT count(*),coalesce(max(id),0) FROM accounts WHERE domain=?",
                    [domain],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .db()?;
            if expected != format!("{count}:{latest}") {
                return Err(Error::DomainAccountsChanged);
            }
        }
        let name = self.domain_name(domain)?;
        self.record_event(actor, "domain_deleted", AuditTarget::Domain(domain))?;
        loop {
            let next: Option<(Id, bool)> = self
                .0
                .query_row(
                    "SELECT a.id,p.server_admin FROM accounts a JOIN principals p ON p.id=a.owner
                 WHERE a.domain=? ORDER BY a.id LIMIT 1",
                    [domain],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .db()?;
            let Some((id, protected)) = next else { break };
            if protected {
                return Err(Error::Denied);
            }
            self.delete_account(actor, id)?;
        }
        self.0
            .execute("DELETE FROM domain_admins WHERE domain=?", [domain])
            .db()?;
        self.0
            .execute("DELETE FROM domains WHERE id=?", [domain])
            .db()?;
        self.0.execute("INSERT INTO settings(key,value) VALUES('deleted_domain_id',?)
            ON CONFLICT(key) DO UPDATE SET value=max(CAST(value AS INTEGER),CAST(excluded.value AS INTEGER))", [domain]).db()?;
        self.0
            .execute(
                "INSERT INTO settings(key,value) VALUES(?, '')",
                [format!("deleted_dkim:{name}")],
            )
            .db()?;
        Ok(())
    }
    fn delete_account(&self, actor: Id, account: Id) -> Result<()> {
        let owner = self.account_owner(account)?;
        let unfinished: bool = self
            .0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM delivery_queue WHERE owner=? AND
             (state IN ('pending','sending') OR (state='failed' AND reported=0)))",
                [owner],
                |r| r.get(0),
            )
            .db()?;
        if unfinished {
            return Err(Error::OutstandingDeliveries);
        }
        self.record_event(actor, "account_deleted", AuditTarget::Account(account))?;
        for (key, id) in [
            ("deleted_account_id", account),
            ("deleted_principal_id", owner),
        ] {
            self.0.execute("INSERT INTO settings(key,value) VALUES(?,?)
                ON CONFLICT(key) DO UPDATE SET value=max(CAST(value AS INTEGER),CAST(excluded.value AS INTEGER))",
                params![key, id]).db()?;
        }
        self.0
            .execute_batch(
                "CREATE TEMP TRIGGER collect_deleted_queue_original
            AFTER DELETE ON main.delivery_queue BEGIN
              DELETE FROM originals WHERE id=OLD.original
                AND NOT EXISTS(SELECT 1 FROM entries WHERE original=OLD.original)
                AND NOT EXISTS(SELECT 1 FROM delivery_queue WHERE original=OLD.original);
            END;",
            )
            .db()?;
        self.0
            .execute("DELETE FROM delivery_queue WHERE owner=?", [owner])
            .db()?;
        self.0
            .execute(
                "DELETE FROM entries WHERE mailbox IN (SELECT id FROM mailboxes WHERE account=?)",
                [account],
            )
            .db()?;
        self.0
            .execute("DELETE FROM mailboxes WHERE account=?", [account])
            .db()?;
        // The entry trigger released message bytes. The remaining usage belongs to web drafts.
        self.0
            .execute(
                "UPDATE domains SET used=used-(SELECT used FROM accounts WHERE id=?1)
            WHERE id=(SELECT domain FROM accounts WHERE id=?1)",
                [account],
            )
            .db()?;
        self.0
            .execute("DELETE FROM accounts WHERE id=?", [account])
            .db()?;
        for sql in [
            "DELETE FROM sessions WHERE principal=?",
            "DELETE FROM domain_admins WHERE principal=?",
            "DELETE FROM principals WHERE id=?",
        ] {
            self.0.execute(sql, [owner]).db()?;
        }
        self.0
            .execute_batch("DROP TRIGGER temp.collect_deleted_queue_original")
            .db()?;
        Ok(())
    }
    fn account_active(&self, actor: Id, id: Id, enabled: bool) -> Result<()> {
        let updated = self
            .0
            .execute(
                "UPDATE accounts SET active=?1 WHERE id=?2 AND active<>?1",
                params![enabled, id],
            )
            .db()?;
        if updated == 0 {
            self.account_owner(id)?;
            return Ok(());
        }
        self.record_event(
            actor,
            if enabled {
                "account_enabled"
            } else {
                "account_disabled"
            },
            AuditTarget::Account(id),
        )?;
        if !enabled {
            self.0
                .execute(
                    "DELETE FROM sessions WHERE principal=(SELECT owner FROM accounts WHERE id=?)",
                    [id],
                )
                .db()?;
        }
        Ok(())
    }
    fn mailboxes(&self, id: Id) -> Result<Vec<Mailbox>> {
        self.0
            .prepare("SELECT id,name FROM mailboxes WHERE account=? ORDER BY id")
            .db()?
            .query_map([id], Self::mailbox_row)
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }
    fn mailbox_owner(&self, id: Id) -> Result<Id> {
        let sql = "SELECT owner
                   FROM accounts
                   JOIN mailboxes ON accounts.id=mailboxes.account
                   WHERE mailboxes.id=?";
        self.0.query_row(sql, [id], |r| r.get(0)).db()
    }
    fn aliases(
        &self,
        domain: Id,
        after: &str,
        limit: u16,
    ) -> Result<Vec<rmail_core::AliasSummary>> {
        let sql = "SELECT l.local, l.local || '@' || d.name, a.id, a.local || '@' || d.name
                   FROM local_addresses l JOIN accounts a ON a.id=l.account
                   JOIN domains d ON d.id=l.domain
                   WHERE l.domain=? AND l.local>? AND l.local<>a.local ORDER BY l.local LIMIT ?";
        self.0
            .prepare(sql)
            .db()?
            .query_map(params![domain, after, limit], |r| {
                Ok(rmail_core::AliasSummary {
                    local: r.get(0)?,
                    address: r.get(1)?,
                    account: r.get(2)?,
                    target: r.get(3)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<Vec<_>>>()
            .db()
    }
    fn remove_alias(&self, domain: Id, local: &str) -> Result<()> {
        changed(self.0.execute("DELETE FROM local_addresses WHERE domain=? AND local=? AND
            EXISTS (SELECT 1 FROM accounts a WHERE a.id=local_addresses.account AND a.local<>local_addresses.local)",
            params![domain,local]).db()?)
    }
    fn alias(&self, domain: Id, local: &str, account: Id) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO local_addresses(domain,local,account) VALUES(?,?,?)",
                params![domain, local, account],
            )
            .db()?;
        Ok(())
    }
    fn dkim_record(&self, domain: Id, create: bool) -> Result<Option<rmail_core::DnsRecord>> {
        self.domain_dkim(domain, create)
    }
    fn saved_ownership_challenge(
        &self,
        domain: Id,
    ) -> Result<Option<rmail_core::OwnershipChallenge>> {
        self.0.query_row("SELECT d.name, c.value, c.verified_at FROM domains d JOIN domain_ownership c ON c.domain=d.id WHERE d.id=?", [domain], |row| {
            let name: String = row.get(0)?;
            Ok(rmail_core::OwnershipChallenge {
                record: rmail_core::DnsRecord {
                    kind: "TXT", relative_name: Some("_rmail-verify".into()),
                    fqdn: format!("_rmail-verify.{name}."), value: row.get(1)?, priority: None,
                },
                verified_at: row.get(2)?,
            })
        }).optional().db()
    }

    fn ownership_challenge(&self, domain: Id) -> Result<rmail_core::OwnershipChallenge> {
        let value = format!("rmail-verification={}", uuid::Uuid::new_v4().simple());
        self.0.execute("INSERT INTO domain_ownership(domain,value) VALUES(?,?) ON CONFLICT(domain) DO NOTHING", params![domain, value]).db()?;
        self.saved_ownership_challenge(domain)?
            .ok_or(Error::Missing)
    }

    fn forwarding_ownership(&self, domain: Id) -> Result<rmail_core::ForwardingOwnership> {
        use rmail_core::{ForwardingOwnership, OwnershipRecheck};
        self.0.query_row(
            "SELECT unixepoch(), COALESCE(d.active=1 AND r.rejected=0 AND p.verified_at>unixepoch()-?2 AND p.verified_at<=unixepoch(),0),
                CASE WHEN d.active=1 AND p.verified_at IS NOT NULL THEN r.due_at END, r.lease IS NOT NULL
             FROM domains d LEFT JOIN domain_ownership p ON p.domain=d.id
             LEFT JOIN ownership_rechecks r ON r.domain=d.id WHERE d.id=?1",
            params![domain, OWNERSHIP_MAX_AGE_SECONDS],
            |row| {
                let checked_at = row.get(0)?;
                let due: Option<i64> = row.get(2)?;
                let recheck = match due {
                    None => OwnershipRecheck::Unscheduled,
                    Some(at) if at <= checked_at => OwnershipRecheck::Due,
                    Some(_) if row.get(3)? => OwnershipRecheck::Checking,
                    Some(at) => OwnershipRecheck::Scheduled { at },
                };
                Ok(ForwardingOwnership { checked_at, permitted: row.get(1)?, recheck })
            },
        ).db()
    }

    fn claim_ownership_check(
        &self,
        domain: Option<Id>,
    ) -> Result<Option<(rmail_core::DnsCheckLease, rmail_core::OwnershipChallenge)>> {
        let domain = match domain {
            Some(domain) => domain,
            None => {
                let due = self.0.query_row("SELECT r.domain FROM ownership_rechecks r JOIN domains d ON d.id=r.domain
                    JOIN domain_ownership p ON p.domain=r.domain WHERE d.active=1 AND p.verified_at IS NOT NULL AND r.due_at<=unixepoch()
                    ORDER BY r.due_at,r.domain LIMIT 1", [], |r| r.get(0)).optional().db()?;
                let Some(domain) = due else { return Ok(None) };
                domain
            }
        };
        let token = self.0.query_row("INSERT INTO ownership_rechecks(domain,due_at,lease) VALUES(?,unixepoch()+120,hex(randomblob(16)))
            ON CONFLICT(domain) DO UPDATE SET due_at=excluded.due_at,lease=excluded.lease RETURNING lease",
            [domain], |r| r.get(0)).db()?;
        let proof = self
            .saved_ownership_challenge(domain)?
            .ok_or(Error::Missing)?;
        Ok(Some((rmail_core::DnsCheckLease { domain, token }, proof)))
    }

    fn finish_ownership_check(
        &self,
        lease: &rmail_core::DnsCheckLease,
        status: rmail_core::VerificationStatus,
    ) -> Result<Option<i64>> {
        use rmail_core::VerificationStatus::*;
        let rejected = match status {
            Missing | Invalid => Some(true),
            Verified => Some(false),
            Unreachable | Warning | Unsupported => None,
        };
        let delay = if status == Verified {
            OWNERSHIP_RECHECK_SECONDS
        } else {
            OWNERSHIP_RETRY_SECONDS
        };
        let changed = self.0.execute("UPDATE ownership_rechecks SET rejected=COALESCE(?,rejected),due_at=unixepoch()+?,lease=NULL WHERE domain=? AND lease=?",
            params![rejected,delay,lease.domain,lease.token]).db()?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        if status == Verified {
            self.0
                .execute(
                    "UPDATE domain_ownership SET verified_at=unixepoch() WHERE domain=?",
                    [lease.domain],
                )
                .db()?;
        }
        self.0
            .query_row(
                "SELECT verified_at FROM domain_ownership WHERE domain=?",
                [lease.domain],
                |r| r.get(0),
            )
            .db()
    }

    fn claim_dns_check(&self) -> Result<Option<rmail_core::DnsCheckLease>> {
        self.0
            .query_row(
                "UPDATE dns_schedule SET due_at=unixepoch()+120, lease=hex(randomblob(16))
             WHERE domain=(SELECT s.domain FROM dns_schedule s JOIN domains d ON d.id=s.domain
             WHERE d.active=1 AND s.due_at<=unixepoch() ORDER BY s.due_at,s.domain LIMIT 1)
             RETURNING domain,lease",
                [],
                |row| {
                    Ok(rmail_core::DnsCheckLease {
                        domain: row.get(0)?,
                        token: row.get(1)?,
                    })
                },
            )
            .optional()
            .db()
    }
    fn dns_lease_current(&self, lease: &rmail_core::DnsCheckLease) -> Result<bool> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM dns_schedule WHERE domain=? AND lease=?)",
                params![lease.domain, lease.token],
                |row| row.get(0),
            )
            .db()
    }
    fn dns_verification(
        &self,
        domain: Id,
        expected: &[rmail_core::DnsRecord],
    ) -> Result<Option<rmail_core::DnsVerification>> {
        let key = serde_json::to_string(expected).map_err(|_| Error::Integrity)?;
        let row: Option<(i64, String)> = self
            .0
            .query_row(
                "SELECT checked_at,results FROM dns_verification WHERE domain=? AND expected=?",
                params![domain, key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .db()?;
        row.map(|(checked_at, json)| {
            Ok(rmail_core::DnsVerification {
                checked_at,
                results: serde_json::from_str(&json).map_err(|_| Error::Integrity)?,
            })
        })
        .transpose()
    }
    fn save_dns_verification(
        &self,
        domain: Id,
        expected: &[rmail_core::DnsRecord],
        results: &[rmail_core::RecordCheck],
    ) -> Result<i64> {
        let key = serde_json::to_string(expected).map_err(|_| Error::Integrity)?;
        let healthy = results
            .iter()
            .all(|result| result.status == rmail_core::VerificationStatus::Verified);
        self.0
            .execute(
                "UPDATE dns_schedule SET lease=NULL,
            due_at=unixepoch()+CASE WHEN ?2 THEN 21600 ELSE min(3600,60 << failures) END,
            failures=CASE WHEN ?2 THEN 0 ELSE min(6,failures+1) END WHERE domain=?1",
                params![domain, healthy],
            )
            .db()?;
        let values = serde_json::to_string(results).map_err(|_| Error::Integrity)?;
        self.0.query_row(
            "INSERT INTO dns_verification(domain,expected,results,checked_at) VALUES(?,?,?,unixepoch())
             ON CONFLICT(domain) DO UPDATE SET expected=excluded.expected,results=excluded.results,checked_at=excluded.checked_at RETURNING checked_at",
            params![domain,key,values],|row|row.get(0)
        ).db()
    }
    fn inbound_spf(&self, original: &str) -> Result<Option<rmail_core::SpfCheck>> {
        self.read_check("SELECT result FROM inbound_spf WHERE original=?", original)
    }
    fn save_inbound_spf(&self, original: &str, check: &rmail_core::SpfCheck) -> Result<()> {
        self.write_check(
            "INSERT INTO inbound_spf(original,result) VALUES(?,?)",
            original,
            check,
        )
    }
    fn inbound_dmarc(&self, original: &str) -> Result<Option<rmail_core::DmarcCheck>> {
        self.read_check(
            "SELECT result FROM inbound_dmarc WHERE original=?",
            original,
        )
    }
    fn save_inbound_dmarc(&self, original: &str, check: &rmail_core::DmarcCheck) -> Result<()> {
        self.write_check(
            "INSERT INTO inbound_dmarc(original,result) VALUES(?,?)",
            original,
            check,
        )
    }
    fn inbound_dkim(&self, original: &str) -> Result<Option<Vec<rmail_core::SignatureCheck>>> {
        self.read_check(
            "SELECT results FROM inbound_dkim WHERE original=?",
            original,
        )
    }
    fn save_inbound_dkim(
        &self,
        original: &str,
        check: &[rmail_core::SignatureCheck],
    ) -> Result<()> {
        self.write_check(
            "INSERT INTO inbound_dkim(original,results) VALUES(?,?)",
            original,
            check,
        )
    }
    fn cached_favicon(&self, domain: Id) -> Result<Option<Vec<u8>>> {
        self.0.query_row("SELECT image FROM domain_favicons WHERE domain=? AND (length(image)>0 OR checked_at>unixepoch()-3600)", [domain], |row| row.get(0)).optional().db()
    }
    fn save_favicon(&self, domain: Id, image: &[u8]) -> Result<()> {
        self.0.execute("INSERT INTO domain_favicons(domain,image,checked_at) VALUES (?,?,unixepoch()) ON CONFLICT(domain) DO UPDATE SET image=excluded.image,checked_at=excluded.checked_at WHERE length(domain_favicons.image)=0", params![domain,image]).db()?;
        Ok(())
    }
    fn domain_name(&self, domain: Id) -> Result<String> {
        self.0
            .query_row("SELECT name FROM domains WHERE id=?", [domain], |row| {
                row.get(0)
            })
            .db()
    }
    fn dns_settings(&self, domain: Id) -> Result<(String, bool, Option<rmail_core::DnsSettings>)> {
        let (name, active) = self
            .0
            .query_row(
                "SELECT name,active FROM domains WHERE id=?",
                [domain],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .db()?;
        let raw = self
            .0
            .query_row(
                "SELECT hostname,ipv4,ipv6,ipv6_confirmed FROM domain_dns WHERE domain=?",
                [domain],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()
            .db()?;
        let config = raw
            .map(|(hostname, ipv4, ipv6, ipv6_confirmed)| -> Result<_> {
                Ok(rmail_core::DnsSettings {
                    hostname,
                    ipv4: ipv4
                        .map(|s| s.parse())
                        .transpose()
                        .map_err(|_| Error::Integrity)?,
                    ipv6: ipv6
                        .map(|s| s.parse())
                        .transpose()
                        .map_err(|_| Error::Integrity)?,
                    ipv6_confirmed,
                })
            })
            .transpose()?;
        Ok((name, active, config))
    }
    fn set_dns_settings(&self, domain: Id, s: &rmail_core::DnsSettings) -> Result<()> {
        self.0.execute("INSERT INTO domain_dns(domain,hostname,ipv4,ipv6,ipv6_confirmed) VALUES(?,?,?,?,?)
            ON CONFLICT(domain) DO UPDATE SET hostname=excluded.hostname,ipv4=excluded.ipv4,ipv6=excluded.ipv6,ipv6_confirmed=excluded.ipv6_confirmed",
            params![domain,s.hostname,s.ipv4.map(|ip| ip.to_string()),s.ipv6.map(|ip| ip.to_string()),s.ipv6_confirmed]).db()?;
        Ok(())
    }
    fn catch_all(&self, domain: Id) -> Result<Option<Id>> {
        self.0
            .query_row(
                "SELECT account FROM catch_all WHERE domain=?",
                [domain],
                |r| r.get(0),
            )
            .optional()
            .db()
    }
    fn set_catch_all(&self, domain: Id, account: Option<Id>) -> Result<()> {
        if let Some(account) = account {
            self.0
                .execute(
                    "INSERT INTO catch_all(domain,account) VALUES(?,?)
                ON CONFLICT(domain) DO UPDATE SET account=excluded.account",
                    params![domain, account],
                )
                .db()?;
        } else {
            self.0
                .execute("DELETE FROM catch_all WHERE domain=?", [domain])
                .db()?;
        }
        Ok(())
    }
    fn local_inbox(&self, address: &str, purpose: rmail_core::InboxLookup) -> Result<Id> {
        let (local, domain) = address.rsplit_once('@').ok_or(Error::Missing)?;
        self.0
            .query_row(
                "SELECT m.id FROM domains d
             LEFT JOIN local_addresses l ON l.domain=d.id AND l.local=?1
             LEFT JOIN catch_all c ON c.domain=d.id AND ?3
             JOIN accounts a ON a.id=coalesce(l.account,c.account)
             JOIN mailboxes m ON m.account=a.id
             WHERE d.name=?2 AND d.active AND a.active AND m.name='Inbox'",
                params![
                    local,
                    domain,
                    matches!(purpose, rmail_core::InboxLookup::Recipient)
                ],
                |row| row.get(0),
            )
            .db()
    }
    fn hosted_domain(&self, domain: &str) -> Result<bool> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM domains WHERE name=?)",
                [domain],
                |row| row.get(0),
            )
            .db()
    }

    fn queue_policy(&self) -> Result<QueuePolicy> {
        let value: Option<String> = self
            .0
            .query_row(
                "SELECT value FROM settings WHERE key='queue_policy'",
                [],
                |r| r.get(0),
            )
            .optional()
            .db()?;
        match value {
            None => Ok(QueuePolicy::default()),
            Some(json) => serde_json::from_str::<QueuePolicy>(&json)
                .map_err(|_| Error::Integrity)?
                .validate()
                .map_err(|_| Error::Integrity),
        }
    }
    fn set_queue_policy(&self, policy: QueuePolicy) -> Result<()> {
        let value = serde_json::to_string(&policy).map_err(|_| Error::Integrity)?;
        self.0
            .execute(
                "INSERT INTO settings(key,value) VALUES('queue_policy',?)
            ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [value],
            )
            .db()?;
        Ok(())
    }

    fn enqueue(&self, owner: Id, original: &str, sender: &str, recipient: &str) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO delivery_queue(owner,original,sender,recipient,expires) VALUES(?,?,?,?,unixepoch()+86400*?)",
                params![owner, original, sender, recipient, self.queue_policy()?.lifetime_days],
            )
            .db()?;
        Ok(())
    }

    fn claim_delivery(&self) -> Result<Option<DeliveryJob>> {
        self.expire_pending_deliveries()?;
        self.0.query_row("UPDATE delivery_queue SET state='sending',attempts=attempts+1,last_attempt_at=unixepoch() WHERE id=(
            SELECT id FROM delivery_queue WHERE state='pending' AND due<=unixepoch() ORDER BY due,id LIMIT 1)
            RETURNING id,original,sender,recipient,attempts,(SELECT original_sender FROM forwarded_jobs WHERE job=delivery_queue.id)",[],|r|Ok(DeliveryJob{original_sender:r.get(5)?,id:r.get(0)?,original:r.get(1)?,sender:r.get(2)?,recipient:r.get(3)?,attempt:r.get(4)?})).optional().db()
    }

    fn queue_entries(
        &self,
        after: Id,
        limit: u16,
        filter: &QueueFilter,
    ) -> Result<Vec<QueueEntry>> {
        let mut args: Vec<rusqlite::types::Value> = vec![after.into(), i64::from(limit).into()];
        let filter = queue_conditions(filter, true, &mut args);
        let sql = format!("SELECT id,sender,recipient,state,attempts,due,last_code,failure_status,expires,reported,report_due,created,last_attempt_at,
            (SELECT status FROM queue_temporary_reply WHERE job=delivery_queue.id)
            FROM delivery_queue WHERE id>?1 {filter} ORDER BY id LIMIT ?2");
        let mut stmt = self.0.prepare(&sql).db()?;
        stmt.query_map(rusqlite::params_from_iter(args), |r| {
            let state: String = r.get(3)?;
            let reported: bool = r.get(9)?;
            let retry_at: i64 = r.get(10)?;
            let failure_notice = (state == "failed").then_some(if reported {
                FailureNoticeStatus::Delivered
            } else if retry_at > 0 {
                FailureNoticeStatus::Deferred { retry_at }
            } else {
                FailureNoticeStatus::Pending
            });
            Ok(QueueEntry {
                id: r.get(0)?,
                sender: r.get(1)?,
                recipient: r.get(2)?,
                state,
                failure_notice,
                attempts: r.get(4)?,
                due: r.get(5)?,
                last_code: r.get(6)?,
                failure_status: r.get(7)?,
                expires: r.get(8)?,
                created: r.get(11)?,
                last_attempt_at: r.get(12)?,
                last_temporary_status: r.get(13)?,
            })
        })
        .db()?
        .collect::<rusqlite::Result<_>>()
        .db()
    }
    fn queue_counts(&self, filter: &QueueFilter) -> Result<QueueCounts> {
        let mut args = Vec::new();
        let conditions = queue_conditions(filter, false, &mut args);
        let sql = format!(
            "SELECT state,count(*) FROM delivery_queue WHERE 1 {conditions} GROUP BY state"
        );
        let mut stmt = self.0.prepare(&sql).db()?;
        let mut counts = QueueCounts::default();
        for row in stmt
            .query_map(rusqlite::params_from_iter(args), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .db()?
        {
            let (state, count) = row.db()?;
            *match state.as_str() {
                "pending" => &mut counts.pending,
                "sending" => &mut counts.sending,
                "delivered" => &mut counts.delivered,
                "failed" => &mut counts.failed,
                "cancelled" => &mut counts.cancelled,
                _ => return Err(Error::Integrity),
            } = count;
        }
        Ok(counts)
    }
    fn retry_delivery(&self, id: Id) -> Result<()> {
        changed(self.0.execute("UPDATE delivery_queue SET state='pending',due=unixepoch(),expires=unixepoch()+86400*?2,
            failure_status=CASE WHEN state='pending' THEN failure_status END,reported=0,report_due=0
            WHERE id=?1 AND state IN ('pending','failed')",params![id,self.queue_policy()?.lifetime_days]).db()?)
    }
    fn cancel_delivery(&self, id: Id) -> Result<()> {
        changed(
            self.0
                .execute(
                    "UPDATE delivery_queue SET state='cancelled' WHERE id=? AND state='pending'",
                    [id],
                )
                .db()?,
        )
    }
    fn pending_notice(&self) -> Result<Option<FailureNotice>> {
        self.expire_pending_deliveries()?;
        let sql = "SELECT q.id,q.original,m.id,q.sender,q.recipient,q.last_code,q.attempts,coalesce(q.failure_status,'5.0.0'),q.created,q.last_attempt_at,
            (SELECT status FROM queue_temporary_reply WHERE job=q.id)
            FROM delivery_queue q JOIN accounts a ON a.owner=q.owner
            JOIN mailboxes m ON m.account=a.id AND m.name='Inbox'
            WHERE q.state='failed' AND q.reported=0 AND q.report_due<=unixepoch()
            ORDER BY q.id LIMIT 1";
        self.0
            .query_row(sql, [], |r| {
                Ok(FailureNotice {
                    job: r.get(0)?,
                    original: r.get(1)?,
                    inbox: r.get(2)?,
                    sender: r.get(3)?,
                    recipient: r.get(4)?,
                    code: r.get(5)?,
                    attempt: r.get(6)?,
                    status: r.get(7)?,
                    arrived_at: r.get(8)?,
                    last_attempt_at: r.get(9)?,
                    last_temporary_status: r.get(10)?,
                })
            })
            .optional()
            .db()
    }
    fn record_notice(&self, id: Id, attempt: u32, delivered: bool) -> Result<()> {
        changed(
            self.0
                .execute(
                    "UPDATE delivery_queue SET reported=?1,report_due=unixepoch()+3600
            WHERE id=?2 AND attempts=?3 AND reported=0 AND state='failed' AND report_due<=unixepoch()",
                    params![delivered, id, attempt],
                )
                .db()?,
        )
    }

    fn finish_delivery(&self, job: &DeliveryJob, outcome: DeliveryOutcome) -> Result<()> {
        let (state, code, status) = match outcome {
            DeliveryOutcome::Delivered(code) => ("delivered", Some(code), None),
            DeliveryOutcome::Temporary(code) => ("pending", code, None),
            DeliveryOutcome::TemporaryWithStatus {
                code,
                subject,
                detail,
            } => ("pending", Some(code), Some(format!("4.{subject}.{detail}"))),
            DeliveryOutcome::Permanent(code) => ("failed", Some(code), None),
            DeliveryOutcome::PermanentWithStatus {
                code,
                subject,
                detail,
            } => ("failed", code, Some(format!("5.{subject}.{detail}"))),
        };
        let delay = if state == "pending" {
            self.queue_policy()?.delay_seconds(job.attempt)
        } else {
            0
        };
        changed(
            self.0
                .execute(
                    "UPDATE delivery_queue SET
            state=CASE WHEN ?1='pending' AND unixepoch()>=expires THEN 'failed' ELSE ?1 END,
            failure_status=CASE WHEN ?1='pending' AND unixepoch()>=expires THEN '5.4.7'
                                WHEN ?1='failed' THEN coalesce(?6,'5.0.0') ELSE ?6 END,
            last_code=?2,due=CASE WHEN ?1='pending' THEN min(unixepoch()+?3,expires) ELSE unixepoch() END
            WHERE id=?4 AND attempts=?5 AND state='sending'",
                    params![state, code, delay, job.id, job.attempt, status],
                )
                .db()?,
        )?;
        if let DeliveryOutcome::TemporaryWithStatus { .. } = outcome {
            self.0
                .execute(
                    "INSERT INTO queue_temporary_reply(job,status) VALUES(?,?)
                ON CONFLICT(job) DO UPDATE SET status=excluded.status",
                    params![job.id, status],
                )
                .db()?;
        } else {
            self.0
                .execute("DELETE FROM queue_temporary_reply WHERE job=?", [job.id])
                .db()?;
        }
        Ok(())
    }

    fn folder_summaries(&self, account: Id) -> Result<Vec<rmail_core::FolderSummary>> {
        let sql = "SELECT m.id, m.name, count(e.uid), count(e.uid) FILTER (WHERE e.flags & 1=0)
                   FROM mailboxes m LEFT JOIN entries e ON e.mailbox=m.id
                   WHERE m.account=? GROUP BY m.id ORDER BY m.id";
        self.0
            .prepare(sql)
            .db()?
            .query_map([account], |row| {
                Ok(rmail_core::FolderSummary {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    uid_validity: row.get(0)?,
                    messages: row.get(2)?,
                    unread: row.get(3)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }
    fn search_entries(
        &self,
        mailbox: Id,
        before: i64,
        limit: u16,
        search: &rmail_core::MessageSearch,
    ) -> Result<Vec<Entry>> {
        let lowercase = search.query.to_lowercase();
        let query = super::search::normalize(&lowercase);
        let (join, predicate, pattern) = if query.is_empty() {
            ("", "?3=''", query)
        } else {
            let join = "JOIN search_documents doc ON doc.original=e.original";
            if query.chars().count() < 3 {
                (join, "instr(doc.content,?3)>0", query)
            } else {
                (
                    join,
                    "doc.id IN (SELECT rowid FROM message_search WHERE message_search MATCH ?3)",
                    super::search::phrase(&query).into(),
                )
            }
        };
        let sender = super::search::normalize(&search.sender.to_lowercase()).into_owned();
        let recipient = super::search::normalize(&search.recipient.to_lowercase()).into_owned();
        let address_match = [("sender", &sender), ("recipient", &recipient)]
            .into_iter()
            .filter(|(_, value)| value.chars().nth(2).is_some())
            .map(|(column, value)| format!("{column} : {}", super::search::phrase(value)))
            .collect::<Vec<_>>()
            .join(" AND ");
        let (address_join, address_filter) = if !address_match.is_empty() {
            (
                "",
                "e.original IN (SELECT a.original FROM search_addresses a
                 WHERE a.id IN (SELECT rowid FROM address_search WHERE address_search MATCH ?14)
                 AND instr(a.sender,?12)>0 AND instr(a.recipient,?13)>0)",
            )
        } else if sender.is_empty() && recipient.is_empty() {
            ("", "?12='' AND ?13='' AND ?14=''")
        } else {
            (
                "JOIN search_addresses a ON a.original=e.original",
                "instr(a.sender,?12)>0 AND instr(a.recipient,?13)>0 AND ?14=''",
            )
        };
        let sql = format!(
            "SELECT uid,flags,bytes,internal_date,internal_offset_minutes FROM entries e JOIN originals o ON o.id=e.original {join} {address_join}
             WHERE mailbox=?1 AND uid<?2 AND {predicate} AND {address_filter}
             AND (?5 IS NULL OR internal_date>=?5) AND (?6 IS NULL OR internal_date<?6)
             AND (?7 IS NULL OR ((flags & 1)!=0)=?7) AND (?8 IS NULL OR ((flags & 4)!=0)=?8)
             AND (?9 IS NULL OR ((flags & 2)!=0)=?9) AND (?10 IS NULL OR ((flags & 16)!=0)=?10)
             AND (?11 IS NULL OR ((flags & 8)!=0)=?11)
             ORDER BY uid DESC LIMIT ?4"
        );
        self.0
            .prepare_cached(&sql)
            .db()?
            .query_map(
                params![
                    mailbox,
                    before,
                    pattern,
                    limit,
                    search.since,
                    search.before,
                    search.read,
                    search.starred,
                    search.answered,
                    search.draft,
                    search.deleted,
                    sender,
                    recipient,
                    address_match
                ],
                read_entry,
            )
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }
    fn entries_before(&self, mailbox: Id, before: i64, limit: u16) -> Result<Vec<Entry>> {
        self.entry_page(mailbox, before, limit, true)
    }
    fn entries(&self, mailbox: Id, after: u32, limit: u16) -> Result<Vec<Entry>> {
        self.entry_page(mailbox, i64::from(after), limit, false)
    }
    fn original(&self, mailbox: Id, uid: u32) -> Result<String> {
        self.0
            .query_row(
                "SELECT original FROM entries WHERE mailbox=? AND uid=?",
                params![mailbox, uid],
                |r| r.get(0),
            )
            .db()
    }
}

impl Db<'_> {
    fn entry_page(
        &self,
        mailbox: Id,
        cursor: i64,
        limit: u16,
        newest_first: bool,
    ) -> Result<Vec<Entry>> {
        let order = if newest_first {
            "uid < ? ORDER BY uid DESC"
        } else {
            "uid > ? ORDER BY uid"
        };
        let sql = format!(
            "SELECT uid,flags,bytes,internal_date,internal_offset_minutes FROM entries JOIN originals ON originals.id=original WHERE mailbox=? AND {order} LIMIT ?"
        );
        self.0
            .prepare_cached(&sql)
            .db()?
            .query_map(params![mailbox, cursor, limit], read_entry)
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }
}

fn read_entry(r: &rusqlite::Row) -> rusqlite::Result<Entry> {
    Ok(Entry {
        uid: r.get(0)?,
        flags: r.get(1)?,
        bytes: r.get::<_, i64>(2)? as u64,
        internal_date: r.get(3)?,
        internal_offset_minutes: r.get(4)?,
    })
}

/// Appends the queue filter as `AND …` conditions with numbered parameters after those already in `args`.
fn queue_conditions(
    filter: &QueueFilter,
    with_state: bool,
    args: &mut Vec<rusqlite::types::Value>,
) -> String {
    let mut sql = String::new();
    if with_state && filter.state.as_deref() == Some("active") {
        sql.push_str(" AND state IN ('pending','sending')");
    }
    let mut add = |condition: &str, value: &str| {
        args.push(value.to_owned().into());
        sql.push_str(&condition.replace('?', &format!("?{}", args.len())));
    };
    if let Some(state) = filter
        .state
        .as_deref()
        .filter(|state| with_state && *state != "active")
    {
        add(" AND state=?", state);
    }
    if let Some(recipient) = &filter.recipient {
        add(" AND recipient=?", recipient);
    }
    if let Some(domain) = &filter.sender_domain {
        // Exact suffix match: no LIKE wildcards to escape in a domain name.
        add(" AND lower(substr(sender,-length(?)-1))='@'||?", domain);
    }
    sql
}
