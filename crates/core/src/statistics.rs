use super::{DirectoryPage, Error, Id, MailCore, Result, SessionToken, Store, directory, require};
use serde::Serialize;
use std::{
    sync::Mutex,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

#[derive(Serialize)]
pub struct AdminMailEntry {
    pub mailbox: Id,
    pub uid: u32,
    pub address: String,
    pub date: i64,
    pub bytes: i64,
}

impl AdminMailEntry {
    pub const PAGE_SIZE: usize = 10;
}

pub enum MailProtocol {
    Smtp,
    Imap,
}

struct CpuSample {
    at: Instant,
    time: Option<Duration>,
    percent: Option<f64>,
}

impl CpuSample {
    fn update(&mut self, now: Instant, time: Option<Duration>) -> Option<f64> {
        let elapsed = now.duration_since(self.at);
        if elapsed >= Duration::from_secs(1) {
            self.percent = time
                .zip(self.time)
                .filter(|_| elapsed <= Duration::from_secs(30))
                .and_then(|(end, start)| end.checked_sub(start))
                .map(|cpu| 100.0 * cpu.as_secs_f64() / elapsed.as_secs_f64());
            self.at = now;
            self.time = time;
        }
        self.percent
    }
}

pub(super) struct Runtime {
    started: Instant,
    cpu: Mutex<CpuSample>,
    smtp: AtomicUsize,
    imap: AtomicUsize,
}

impl Runtime {
    pub(super) fn new() -> Self {
        let started = Instant::now();
        Self {
            started,
            cpu: Mutex::new(CpuSample {
                at: started,
                time: rmail_system::process_cpu_time(),
                percent: None,
            }),
            smtp: AtomicUsize::new(0),
            imap: AtomicUsize::new(0),
        }
    }
}

#[must_use]
pub struct ActiveConnection<'a>(&'a AtomicUsize);
impl Drop for ActiveConnection<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Serialize)]
pub struct RuntimeStatistics {
    pub process_cpu_percent: Option<f64>,
    pub resident_memory_bytes: Option<u64>,
    pub version: &'static str,
    pub uptime_seconds: u64,
    pub smtp_connections: usize,
    pub imap_connections: usize,
}

/// Counts of recipient deliveries in the durable queue, including terminal states.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct QueueCounts {
    pub pending: i64,
    pub sending: i64,
    pub delivered: i64,
    pub failed: i64,
    pub cancelled: i64,
}

pub enum MailTraffic {
    Received,
    Submitted,
}

#[derive(Serialize)]
pub struct MonthlyForwarding {
    pub month: String,
    pub deliveries: i64,
    pub complete: bool,
}

#[derive(Serialize)]
pub struct DailyTraffic {
    pub utc_day: i64,
    pub received: i64,
    pub submitted: i64,
    pub spam_deliveries: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forwarded_deliveries: Option<i64>,
}

#[derive(Serialize)]
pub struct ServerStatistics {
    pub domains: i64,
    pub accounts: i64,
    /// Logical bytes charged to mailboxes across all domains.
    pub mailbox_bytes: i64,
    pub queue: QueueCounts,
    pub daily_traffic: Vec<DailyTraffic>,
}

#[derive(Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuditFilter {
    pub query: String,
    pub action: String,
}

#[derive(Serialize)]
pub struct AdminEvent {
    pub id: i64,
    pub occurred: i64,
    pub actor: String,
    pub action: String,
    pub subject: String,
}

#[derive(Serialize)]
pub struct Overview {
    pub recent_events: Vec<AdminEvent>,
    pub available_disk_bytes: Option<u64>,
    pub server: ServerStatistics,
    pub runtime: RuntimeStatistics,
}

impl<S: Store> MailCore<S> {
    pub fn track_connection(&self, protocol: MailProtocol) -> ActiveConnection<'_> {
        let count = match protocol {
            MailProtocol::Smtp => &self.1.smtp,
            MailProtocol::Imap => &self.1.imap,
        };
        count.fetch_add(1, Ordering::Relaxed);
        ActiveConnection(count)
    }
    /// Sample process CPU independently of dashboard traffic.
    pub fn sample_process_cpu(&self) -> Option<f64> {
        self.1
            .cpu
            .lock()
            .ok()?
            .update(Instant::now(), rmail_system::process_cpu_time())
    }

    fn runtime_snapshot(&self) -> RuntimeStatistics {
        RuntimeStatistics {
            process_cpu_percent: self.sample_process_cpu(),
            resident_memory_bytes: rmail_system::resident_memory_bytes().ok(),
            version: env!("CARGO_PKG_VERSION"),
            uptime_seconds: self.1.started.elapsed().as_secs(),
            smtp_connections: self.1.smtp.load(Ordering::Relaxed),
            imap_connections: self.1.imap.load(Ordering::Relaxed),
        }
    }
    pub fn runtime_statistics(&self, session: &SessionToken) -> Result<RuntimeStatistics> {
        self.authorized(session, |db, p| require(db.server_admin(p)?))?;
        Ok(self.runtime_snapshot())
    }
    pub fn overview(&self, session: &SessionToken) -> Result<Overview> {
        let (server, recent_events) = self.authorized(session, |db, principal| {
            require(db.server_admin(principal)?)?;
            Ok((
                db.server_statistics()?,
                db.admin_events(0, 20, &AuditFilter::default())?,
            ))
        })?;
        Ok(Overview {
            recent_events,
            available_disk_bytes: self.0.available_disk_bytes(),
            server,
            runtime: self.runtime_snapshot(),
        })
    }
    pub fn audit_events(
        &self,
        session: &SessionToken,
        after: Id,
        limit: u16,
        filter: AuditFilter,
    ) -> Result<DirectoryPage<AdminEvent>> {
        directory::validate(after, limit)?;
        if filter.query.len() > 512
            || filter.action.len() > 64
            || filter.query.chars().any(char::is_control)
            || !filter
                .action
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c == b'_')
        {
            return Err(Error::Invalid);
        }
        self.authorized(session, move |db, actor| {
            require(db.server_admin(actor)?)?;
            Ok(directory::page(
                db.admin_events(after, limit + 1, &filter)?,
                limit,
                |row| row.id,
            ))
        })
    }
    pub fn admin_mail_entries(
        &self,
        session: &SessionToken,
        domain: Option<Id>,
        folder: String,
        offset: u32,
    ) -> Result<Vec<AdminMailEntry>> {
        self.authorized(session, move |db, principal| {
            require(db.server_admin(principal)?)?;
            if !matches!(folder.as_str(), "Inbox" | "Sent" | "Spam" | "Trash") {
                return Err(Error::Invalid);
            }
            if let Some(id) = domain {
                db.domain_exists(id)?;
            }
            db.admin_mail_entries(domain, &folder, offset)
        })
    }

    pub fn domain_traffic(
        &self,
        session: &SessionToken,
        domain: super::Id,
    ) -> Result<Vec<DailyTraffic>> {
        self.authorized(session, move |db, principal| {
            super::manage(db, principal, domain)?;
            db.domain_exists(domain)?;
            db.domain_traffic(domain)
        })
    }
    pub fn monthly_forwarding(
        &self,
        session: &SessionToken,
        domain: Id,
    ) -> Result<Vec<MonthlyForwarding>> {
        self.authorized(session, move |db, principal| {
            super::manage(db, principal, domain)?;
            db.domain_exists(domain)?;
            db.monthly_forwarding(domain)
        })
    }
    pub fn server_statistics(&self, session: &SessionToken) -> Result<ServerStatistics> {
        self.authorized(session, |db, principal| {
            require(db.server_admin(principal)?)?;
            db.server_statistics()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_usage_measures_one_core_as_one_hundred_percent() {
        let start = Instant::now();
        let mut sample = CpuSample {
            at: start,
            time: Some(Duration::ZERO),
            percent: None,
        };
        let read = |sample: &mut CpuSample, ms, cpu: Option<u64>| {
            sample.update(
                start + Duration::from_millis(ms),
                cpu.map(Duration::from_millis),
            )
        };
        assert_eq!(read(&mut sample, 500, Some(100)), None);
        assert_eq!(read(&mut sample, 1000, Some(1500)), Some(150.0));
        assert_eq!(read(&mut sample, 1200, Some(1500)), Some(150.0));
        assert_eq!(read(&mut sample, 2000, None), None);
        assert_eq!(read(&mut sample, 3000, Some(1500)), None);
        assert_eq!(read(&mut sample, 4000, Some(1500)), Some(0.0));
        // Re-establish the baseline after a long gap, e.g. a suspended host.
        assert_eq!(read(&mut sample, 64000, Some(2500)), None);
        assert_eq!(read(&mut sample, 69000, Some(5000)), Some(50.0));
    }
}
