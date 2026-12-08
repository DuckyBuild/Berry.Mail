//! Conservative DNS publication guidance. An existing owner or parent policy
//! requires review before publishing a new record at a child domain.
use super::{MailDns, PolicyInspection, PolicyState};
fn published(values: &[String]) -> bool {
    let policies: Vec<_> = values
        .iter()
        .filter(|v| {
            v.split(';').next().is_some_and(|tag| {
                tag.split_once('=')
                    .is_some_and(|(name, value)| name.trim() == "v" && value.trim() == "DMARC1")
            })
        })
        .collect();
    if policies.len() != 1 {
        return false;
    }
    let mut actions = policies[0]
        .split(';')
        .filter_map(|tag| tag.trim().split_once('='))
        .filter(|(name, _)| name.trim() == "p")
        .map(|(_, v)| v.trim());
    matches!(actions.next(), Some("none" | "quarantine" | "reject")) && actions.next().is_none()
}

impl MailDns {
    pub async fn inspect_dmarc(&self, domain: &str) -> PolicyInspection {
        let mut current = domain;
        for _ in 0..8 {
            let owner = format!("_dmarc.{current}.");
            let values = match self.txt_values(&owner).await {
                Ok(data) => data,
                Err(()) => return PolicyInspection::unavailable(&owner),
            };
            if !values.is_empty() {
                let state = if current != domain {
                    PolicyState::Parent
                } else if published(&values) {
                    PolicyState::Published
                } else {
                    PolicyState::Review
                };
                return PolicyInspection::result(&owner, state, values);
            }
            // A dangling alias also occupies the owner. Suppress new TXT guidance.
            match self.has_alias(&owner).await {
                Ok(true) => {
                    return PolicyInspection::result(&owner, PolicyState::Review, Vec::new());
                }
                Ok(false) => (),
                Err(()) => return PolicyInspection::unavailable(&owner),
            }
            if let Some((_, parent)) = current.split_once('.') {
                current = parent;
            } else {
                let mut result = PolicyInspection::result(
                    &format!("_dmarc.{domain}."),
                    PolicyState::Missing,
                    Vec::new(),
                );
                result.suggestion = Some("v=DMARC1; p=none".into());
                return result;
            }
        }
        PolicyInspection::result(
            &format!("_dmarc.{current}."),
            PolicyState::Review,
            Vec::new(),
        )
    }
}
