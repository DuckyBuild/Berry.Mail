use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcmeConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hostnames: Vec<String>,
    pub http_challenge_address: Option<SocketAddr>,
    pub staging: bool,
}

/// UTC timestamps report the running renewal worker's schedule.
#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RenewalState {
    Scheduled { at: i64 },
    Issuing,
    Renewing,
    Retry { at: i64 },
}
