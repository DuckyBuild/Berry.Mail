use super::{MailDns, PolicyInspection, PolicyState};
use std::net::IpAddr;

impl MailDns {
    pub async fn inspect_spf(&self, domain: &str, senders: &[IpAddr]) -> PolicyInspection {
        let owner = format!("{domain}.");
        let mut records = match self.txt_values(&owner).await {
            Ok(values) => values,
            Err(()) => return PolicyInspection::unavailable(&owner),
        };
        // Keep malformed version-1 candidates for review, never unrelated TXT data.
        records.retain(|value| {
            value
                .trim_start()
                .get(..6)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("v=spf1"))
                && !value
                    .trim_start()
                    .as_bytes()
                    .get(6)
                    .is_some_and(u8::is_ascii_digit)
        });
        let state = match records.as_slice() {
            [] => match self.has_alias(&owner).await {
                Ok(false) => PolicyState::Missing,
                Ok(true) => PolicyState::Review,
                Err(()) => PolicyState::Unreachable,
            },
            [record]
                if record
                    .split(' ')
                    .next()
                    .is_some_and(|v| v.eq_ignore_ascii_case("v=spf1"))
                    && record.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
                    && mailrs_spf::record::Record::parse(&record.to_ascii_lowercase()).is_ok() =>
            {
                PolicyState::Published
            }
            [_] => PolicyState::Review,
            _ => PolicyState::Duplicate,
        };
        let mut result = PolicyInspection::result(&owner, state, records);
        if state == PolicyState::Missing && !senders.is_empty() {
            let hosts = senders
                .iter()
                .map(|ip| format!("{}:{ip}", if ip.is_ipv4() { "ip4" } else { "ip6" }))
                .collect::<Vec<_>>()
                .join(" ");
            result.suggestion = Some(format!("v=spf1 {hosts} -all"));
        }
        result
    }
}
