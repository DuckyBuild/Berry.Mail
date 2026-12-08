//! A local, credential-free snapshot of the sockets bound by this process.
use rmail_system::{ServerStatus, server_status};
pub use rmail_tls::AcmeConfig;
use serde::{Deserialize, Serialize};
use std::{fs::File, io, net::SocketAddr, path::Path};

const SNAPSHOT: &str = "runtime-config.json";

#[derive(Clone, Copy, Default, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
}

impl From<LogLevel> for tracing::Level {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Error => Self::ERROR,
            LogLevel::Warn => Self::WARN,
            LogLevel::Info => Self::INFO,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct RuntimeConfig {
    pub hostname: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dashboard_enrollment: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub require_verified_forwarding_domain: bool,
    #[serde(default)]
    pub log_level: LogLevel,
    #[serde(flatten)]
    pub delivery: rmail_core::DeliveryModes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_backup_at_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_backup_recipient: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_retention_days: Option<std::num::NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acme: Option<AcmeConfig>,
    pub listeners: Vec<Listener>,
}

#[derive(Serialize, Deserialize)]
pub struct Listener {
    pub protocol: String,
    pub address: SocketAddr,
}

impl RuntimeConfig {
    pub fn listener(&mut self, protocol: &str, address: SocketAddr) {
        self.listeners.push(Listener {
            protocol: protocol.into(),
            address,
        });
    }

    pub fn publish(&self, directory: &Path) -> io::Result<()> {
        let file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&file, self)?;
        file.persist(directory.join(SNAPSHOT))?;
        Ok(())
    }

    pub fn read(directory: &Path) -> io::Result<Self> {
        match server_status(directory)? {
            ServerStatus::Running => {
                let mut config: Self =
                    serde_json::from_reader(File::open(directory.join(SNAPSHOT))?)?;
                if config.dashboard_enrollment {
                    config.acme = crate::acme::enrollment::saved(directory)?;
                }
                if config.daily_backup_at_utc.is_none()
                    && let Some(schedule) = rmail_storage::stored_backup_schedule(directory)
                        .map_err(io::Error::other)?
                {
                    config.daily_backup_at_utc = Some(format!(
                        "{:02}:{:02}",
                        schedule.minute_utc / 60,
                        schedule.minute_utc % 60
                    ));
                    config.backup_retention_days = schedule.retention_days;
                }
                Ok(config)
            }
            ServerStatus::Stopped => Err(io::Error::other("Server is stopped")),
            ServerStatus::Uninitialized => Err(io::Error::other("Data directory is uninitialized")),
        }
    }
}
