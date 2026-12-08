//! Daily UTC snapshots, using the published snapshot itself as the restart checkpoint.
use chrono::{DateTime, NaiveDate, NaiveTime, Timelike, Utc};
use rmail_core::{BackupActivity, BackupPhase};
use std::{
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tokio::sync::watch;

pub fn parse_time(input: &str) -> Result<NaiveTime, &'static str> {
    if matches!(
        input.as_bytes(),
        [b'0'..=b'9', b'0'..=b'9', b':', b'0'..=b'9', b'0'..=b'9']
    ) && let Ok(time) = NaiveTime::parse_from_str(input, "%H:%M")
    {
        return Ok(time);
    }
    Err("Expected a UTC time in HH:MM format")
}

fn maintain(
    data: &Path,
    today: NaiveDate,
    keep_days: Option<std::num::NonZeroU32>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let backups = data.join("backups");
    if keep_days.is_some() && !backups.symlink_metadata()?.is_dir() {
        return Err("Retention requires a regular backups directory".into());
    }
    let path = backups.join(format!("daily-{today}"));
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => rmail_storage::verify_backup(&path)?,
        Ok(_) => return Err("Daily backup path is occupied".into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            rmail_storage::scheduled_backup(data, &path)?;
            tracing::info!(date = %today, "Daily backup created");
            if keep_days.is_some() {
                rmail_storage::verify_backup(&path)?;
            }
        }
        Err(err) => return Err(err.into()),
    }
    let Some(days) = keep_days else {
        return Ok(());
    };
    let mut expired = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir(&backups)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let filename = entry.file_name();
        let Some(filename) = filename.to_str() else {
            continue;
        };
        let name = filename.strip_prefix(".expired-").unwrap_or(filename);
        if let Some(date) = name
            .strip_prefix("daily-")
            .and_then(|s| s.parse::<NaiveDate>().ok())
            && name == format!("daily-{date}")
            && (today - date).num_days() >= i64::from(days.get())
        {
            expired.insert(name.to_owned());
        }
    }
    for name in expired {
        rmail_storage::retire_scheduled_backup(&backups, &name)?;
    }
    Ok(())
}

fn timestamp() -> i64 {
    DateTime::<Utc>::from(SystemTime::now()).timestamp()
}

pub async fn run<S: rmail_core::Store>(
    data: PathBuf,
    core: rmail_core::MailCore<S>,
    cli: Option<rmail_core::BackupSchedule>,
    recipient: Option<age::x25519::Recipient>,
    status: watch::Sender<BackupActivity>,
    mut stop: watch::Receiver<bool>,
) -> io::Result<()> {
    let mut completed = None;
    let mut last_completed_at = None;
    while !*stop.borrow() {
        let now = DateTime::<Utc>::from(SystemTime::now());
        let date = now.date_naive();
        let mut delay = Duration::from_secs(60);
        let schedule = if cli.is_some() {
            Ok(cli)
        } else {
            let core = core.clone();
            tokio::task::spawn_blocking(move || core.scheduled_backup_policy()).await?
        };
        let phase = match schedule {
            Err(error) => {
                tracing::warn!(%error, "Could not read backup schedule");
                BackupPhase::ScheduleUnavailable {
                    retry_at: timestamp() + delay.as_secs() as i64,
                }
            }
            Ok(None) => BackupPhase::Disabled,
            Ok(Some(policy))
                if now.num_seconds_from_midnight() / 60 >= u32::from(policy.minute_utc)
                    && completed != Some(date) =>
            {
                status.send_modify(|s| s.phase = BackupPhase::Running);
                let root = data.clone();
                let key = recipient.clone();
                match tokio::task::spawn_blocking(move || match key {
                    Some(key) => super::encrypted_schedule::maintain(
                        &root,
                        date,
                        policy.retention_days,
                        &key,
                    ),
                    None => maintain(&root, date, policy.retention_days),
                })
                .await?
                {
                    Ok(()) => {
                        completed = Some(date);
                        last_completed_at = Some(timestamp());
                        BackupPhase::Waiting
                    }
                    Err(error) => {
                        tracing::warn!(%date, %error, "Daily backup failed");
                        delay = Duration::from_secs(300);
                        BackupPhase::Failed {
                            retry_at: timestamp() + delay.as_secs() as i64,
                        }
                    }
                }
            }
            Ok(Some(_)) => BackupPhase::Waiting,
        };
        let activity = BackupActivity {
            phase,
            last_completed_at,
        };
        status.send_if_modified(|previous| {
            let changed = *previous != activity;
            *previous = activity;
            changed
        });
        tokio::select! {
            _ = tokio::time::sleep(delay) => {},
            _ = stop.changed() => break,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saved_schedule_runs_after_restart_and_keeps_permissions_scoped() {
        let temp = tempfile::tempdir().unwrap();
        let core =
            rmail_core::MailCore::new(rmail_storage::LocalStore::start(temp.path()).unwrap());
        core.bootstrap("operator", "password").unwrap();
        let admin = core.login("operator", "password").unwrap();
        let domain = core.create_domain(&admin, "example.test", 0).unwrap();
        core.create_account(&admin, domain, "user", "password", 0)
            .unwrap();
        let user = core.login("user@example.test", "password").unwrap();
        let schedule = rmail_core::BackupSchedule {
            minute_utc: 0,
            retention_days: None,
        };
        assert!(core.admin_backup_schedule(&user).is_err());
        assert!(core.set_backup_schedule(&user, Some(schedule)).is_err());
        assert!(
            core.set_backup_schedule(
                &admin,
                Some(rmail_core::BackupSchedule {
                    minute_utc: 1440,
                    ..schedule
                })
            )
            .is_err()
        );
        core.set_backup_schedule(&admin, Some(schedule)).unwrap();
        drop(core);
        let core =
            rmail_core::MailCore::new(rmail_storage::LocalStore::start(temp.path()).unwrap());
        let (stop, rx) = watch::channel(false);
        let (status, current) = watch::channel(BackupActivity::default());
        let worker = tokio::spawn(run(
            temp.path().to_owned(),
            core.clone(),
            None,
            None,
            status,
            rx,
        ));
        let backups = temp.path().join("backups");
        let snapshot = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(path) = std::fs::read_dir(&backups)
                    .unwrap()
                    .flatten()
                    .map(|e| e.path())
                    .find(|p| {
                        p.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with("daily-")
                    })
                {
                    break path;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        stop.send(true).unwrap();
        worker.await.unwrap().unwrap();
        assert_eq!(current.borrow().phase, BackupPhase::Waiting);
        assert!(current.borrow().last_completed_at.is_some());
        rmail_storage::verify_backup(&snapshot).unwrap();
        core.set_backup_schedule(&admin, None).unwrap();
        assert_eq!(core.scheduled_backup_policy().unwrap(), None);
    }

    #[tokio::test]
    async fn failed_backup_reports_retry_until_a_snapshot_succeeds() {
        let temp = tempfile::tempdir().unwrap();
        let core =
            rmail_core::MailCore::new(rmail_storage::LocalStore::start(temp.path()).unwrap());
        let date = DateTime::<Utc>::from(SystemTime::now()).date_naive();
        let path = temp.path().join(format!("backups/daily-{date}"));
        std::fs::write(&path, b"occupied").unwrap();
        let (stop, rx) = watch::channel(false);
        let (status, mut feed) = watch::channel(BackupActivity::default());
        let policy = rmail_core::BackupSchedule {
            minute_utc: 0,
            retention_days: None,
        };
        let start = timestamp();
        let worker = tokio::spawn(run(
            temp.path().to_owned(),
            core,
            Some(policy),
            None,
            status,
            rx,
        ));
        let failed = *tokio::time::timeout(
            Duration::from_secs(10),
            feed.wait_for(|s| matches!(s.phase, BackupPhase::Failed { .. })),
        )
        .await
        .unwrap()
        .unwrap();
        let BackupPhase::Failed { retry_at } = failed.phase else {
            unreachable!()
        };
        assert!((start + 300..=timestamp() + 300).contains(&retry_at));
        assert_eq!(failed.last_completed_at, None);
        std::fs::remove_file(&path).unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(301)).await;
        tokio::time::resume();
        tokio::time::timeout(
            Duration::from_secs(10),
            feed.wait_for(|s| s.phase == BackupPhase::Waiting && s.last_completed_at.is_some()),
        )
        .await
        .unwrap()
        .unwrap();
        stop.send(true).unwrap();
        worker.await.unwrap().unwrap();
        rmail_storage::verify_backup(&path).unwrap();
    }

    #[test]
    fn daily_schedule_accepts_valid_utc_hours_and_minutes() {
        for time in ["00:00", "09:30", "23:59"] {
            assert!(parse_time(time).is_ok());
        }
        for time in ["24:00", "00:60", "9:30", " 9:30", "00:00:00"] {
            assert!(parse_time(time).is_err());
        }
    }

    #[test]
    fn retention_requires_a_verified_replacement_and_only_expires_owned_dates() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path();
        let _store = rmail_storage::LocalStore::start(data).unwrap();
        let backups = data.join("backups");
        let today = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        let keep = std::num::NonZeroU32::new(2);
        let day = |n| NaiveDate::from_ymd_opt(2026, 12, n).unwrap();
        for n in [1, 2, 4, 5, 6] {
            maintain(data, day(n), None).unwrap();
        }
        let manual = backups.join("daily-2026-12-03");
        rmail_storage::backup(data, &manual).unwrap();
        let annotated = NaiveDate::from_ymd_opt(2026, 11, 28).unwrap();
        maintain(data, annotated, None).unwrap();
        let note = backups.join("daily-2026-11-28/operator-note");
        std::fs::write(&note, b"keep").unwrap();
        let interrupted = backups.join(".expired-daily-2026-12-01");
        std::fs::rename(backups.join("daily-2026-12-01"), &interrupted).unwrap();
        std::fs::remove_dir_all(interrupted.join("messages")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&manual, backups.join("daily-2026-11-30")).unwrap();
        let seal = backups.join("daily-2026-12-05/snapshot-v1.sha256");
        let good = std::fs::read(&seal).unwrap();
        std::fs::write(&seal, b"damaged").unwrap();
        assert!(maintain(data, today, keep).is_err());
        assert!(interrupted.is_dir() && backups.join("daily-2026-12-02").is_dir());
        std::fs::write(&seal, good).unwrap();
        maintain(data, today, keep).unwrap();
        assert!(!interrupted.exists() && !backups.join("daily-2026-12-02").exists());
        assert_eq!(std::fs::read(note).unwrap(), b"keep");
        for n in [3, 4, 5, 6] {
            rmail_storage::verify_backup(&backups.join(format!("daily-{}", day(n)))).unwrap();
        }
        #[cfg(unix)]
        assert!(backups.join("daily-2026-11-30").is_symlink());
    }

    #[test]
    fn scheduled_backup_preserves_existing_snapshot_and_detects_corruption() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let store = rmail_storage::LocalStore::start(&data).unwrap();
        let core = rmail_core::MailCore::new(store);
        let date = NaiveDate::from_ymd_opt(2026, 12, 5).unwrap();
        maintain(&data, date, None).unwrap();
        core.bootstrap("operator", "password").unwrap();
        maintain(&data, date, None).unwrap();
        let path = data.join("backups/daily-2026-12-05");
        let restored = temp.path().join("restored");
        rmail_storage::restore(&path, &restored).unwrap();
        assert!(
            rmail_core::MailCore::new(rmail_storage::LocalStore::start(&restored).unwrap())
                .setup_required()
                .unwrap()
        );
        std::fs::write(path.join("snapshot-v1.sha256"), "damaged").unwrap();
        assert!(maintain(&data, date, None).is_err());
        assert!(rmail_storage::restore(&path, &temp.path().join("rejected")).is_err());
        assert!(!temp.path().join("rejected").exists());
        assert_eq!(
            std::fs::read(path.join("snapshot-v1.sha256")).unwrap(),
            b"damaged"
        );
        maintain(&data, date.succ_opt().unwrap(), None).unwrap();
        assert!(!core.setup_required().unwrap());
    }
}
