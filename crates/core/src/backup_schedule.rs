use super::{AdminChange, Error, MailCore, Result, SessionToken, Store, require};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupSchedule {
    pub minute_utc: u16,
    pub retention_days: Option<NonZeroU32>,
}

/// Live observation from the daily backup worker in this process.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize)]
pub struct BackupActivity {
    #[serde(flatten)]
    pub phase: BackupPhase,
    pub last_completed_at: Option<i64>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BackupPhase {
    #[default]
    Starting,
    Disabled,
    Waiting,
    Running,
    ScheduleUnavailable {
        retry_at: i64,
    },
    Failed {
        retry_at: i64,
    },
}

impl<S: Store> MailCore<S> {
    pub fn scheduled_backup_policy(&self) -> Result<Option<BackupSchedule>> {
        self.0.transaction(|db| db.backup_schedule())
    }

    pub fn admin_backup_schedule(&self, session: &SessionToken) -> Result<Option<BackupSchedule>> {
        self.authorized(session, |db, p| {
            require(db.server_admin(p)?)?;
            db.backup_schedule()
        })
    }

    pub fn set_backup_schedule(
        &self,
        session: &SessionToken,
        schedule: Option<BackupSchedule>,
    ) -> Result<()> {
        self.authorized(session, move |db, p| {
            require(db.server_admin(p)?)?;
            if schedule.is_some_and(|s| s.minute_utc >= 1440) {
                return Err(Error::Invalid);
            }
            if db.backup_schedule()? != schedule {
                db.set_backup_schedule(schedule)?;
                db.record_change(p, AdminChange::BackupScheduleChanged(schedule))?;
            }
            Ok(())
        })
    }
}
