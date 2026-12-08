use super::{MailDns, no_data};
use hickory_resolver::proto::rr::RecordType;
use serde::Serialize;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyState {
    Published,
    Review,
    Parent,
    Duplicate,
    Missing,
    Unreachable,
}

#[derive(Serialize)]
pub struct PolicyInspection {
    pub owner: String,
    pub state: PolicyState,
    pub values: Vec<String>,
    pub suggestion: Option<String>,
}

impl PolicyInspection {
    pub(super) fn result(owner: &str, state: PolicyState, values: Vec<String>) -> Self {
        Self {
            owner: owner.to_owned(),
            state,
            values,
            suggestion: None,
        }
    }
    pub fn unavailable(owner: &str) -> Self {
        Self::result(owner, PolicyState::Unreachable, Vec::new())
    }
}

pub async fn check_spf(
    resolver: Option<&MailDns>,
    domain: &str,
    senders: &[std::net::IpAddr],
) -> PolicyInspection {
    if let Some(dns) = resolver
        && let Ok(result) = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            dns.inspect_spf(domain, senders),
        )
        .await
    {
        return result;
    }
    PolicyInspection::unavailable(&format!("{domain}."))
}

pub async fn check_dmarc(resolver: Option<&MailDns>, domain: &str) -> PolicyInspection {
    if let Some(dns) = resolver
        && let Ok(result) = tokio::time::timeout(
            std::time::Duration::from_secs(12),
            dns.inspect_dmarc(domain),
        )
        .await
    {
        return result;
    }
    PolicyInspection::unavailable(&format!("_dmarc.{domain}."))
}

impl MailDns {
    pub(super) async fn txt_values(&self, owner: &str) -> Result<Vec<String>, ()> {
        match self.0.txt_lookup(owner).await {
            Ok(records) => Ok(records
                .iter()
                .map(|txt| {
                    let bytes: Vec<_> = txt
                        .txt_data()
                        .iter()
                        .flat_map(|part| part.iter().copied())
                        .collect();
                    String::from_utf8_lossy(&bytes).into_owned()
                })
                .collect()),
            Err(e) if e.is_nx_domain() || no_data(&e) => Ok(Vec::new()),
            Err(_) => Err(()),
        }
    }
    pub(super) async fn has_alias(&self, owner: &str) -> Result<bool, ()> {
        match self.0.lookup(owner, RecordType::CNAME).await {
            Ok(_) => Ok(true),
            Err(e) if e.is_nx_domain() || no_data(&e) => Ok(false),
            Err(_) => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resolver_failure_does_not_suggest_publishing_policies() {
        let spf = check_spf(None, "example.org", &["192.0.2.1".parse().unwrap()]).await;
        let dmarc = check_dmarc(None, "example.org").await;
        assert_eq!(spf.owner, "example.org.");
        assert_eq!(dmarc.owner, "_dmarc.example.org.");
        for policy in [spf, dmarc] {
            assert_eq!(policy.state, PolicyState::Unreachable);
            assert!(policy.values.is_empty());
            assert!(policy.suggestion.is_none());
        }
    }
}
