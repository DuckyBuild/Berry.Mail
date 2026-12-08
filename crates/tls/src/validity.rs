use serde::Serialize;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ValidityStatus {
    NotYetValid,
    Current,
    Expiring,
    Expired,
}

#[derive(Serialize)]
pub struct CertificateValidity {
    pub not_before: i64,
    pub expires_at: i64,
    pub status: ValidityStatus,
}

impl CertificateValidity {
    pub(super) fn at(not_before: i64, expires_at: i64, now: i64) -> Self {
        const NOTICE_SECONDS: i64 = 30 * 24 * 60 * 60;
        let status = if now < not_before {
            ValidityStatus::NotYetValid
        } else if now > expires_at {
            ValidityStatus::Expired
        } else if expires_at.saturating_sub(now) <= NOTICE_SECONDS {
            ValidityStatus::Expiring
        } else {
            ValidityStatus::Current
        };
        Self {
            not_before,
            expires_at,
            status,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validity_includes_endpoints_and_warns_at_thirty_days() {
        let end = 40 * 86400;
        for (now, want) in [
            (-1, ValidityStatus::NotYetValid),
            (0, ValidityStatus::Current),
            (10 * 86400 - 1, ValidityStatus::Current),
            (10 * 86400, ValidityStatus::Expiring),
            (end, ValidityStatus::Expiring),
            (end + 1, ValidityStatus::Expired),
        ] {
            assert_eq!(CertificateValidity::at(0, end, now).status, want);
        }
    }
}
