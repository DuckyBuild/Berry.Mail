//! Internet mail routing using the host's DNS resolver.
mod dmarc;
mod policy;
pub mod scheduler;
mod spf;
mod verification;
pub use policy::{PolicyInspection, PolicyState, check_dmarc, check_spf};
pub type DmarcInspection = PolicyInspection;
use hickory_resolver::{
    ResolveError, TokioResolver,
    proto::{ProtoErrorKind, op::ResponseCode},
};
use rand::seq::SliceRandom;
use std::{io, net::IpAddr};
pub use verification::{
    RecordCheck, RecordConflict, ReverseCheck, VerificationStatus, bounded_check, check_ownership,
    check_records, check_reverse, verification_resolver,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoutingError {
    Temporary,
    NoMail,
    UnknownDomain,
    Loop,
}

#[derive(Clone)]
pub struct MailDns(TokioResolver);

impl MailDns {
    pub fn system() -> io::Result<Self> {
        let mut builder = TokioResolver::builder_tokio()?;
        builder.options_mut().ip_strategy = hickory_resolver::config::LookupIpStrategy::Ipv4AndIpv6;
        Ok(Self(builder.build()))
    }
    pub fn with_resolver(resolver: TokioResolver) -> Self {
        Self(resolver)
    }

    pub async fn exchanges(
        &self,
        domain: &str,
        local_host: &str,
    ) -> Result<Vec<String>, RoutingError> {
        if let Some(ip) = address_literal(domain) {
            return Ok(vec![ip.to_string()]);
        }
        let records = self.published_exchanges(domain).await?;
        order_exchanges(records, domain, local_host)
    }

    async fn published_exchanges(&self, domain: &str) -> Result<Vec<(u16, String)>, RoutingError> {
        let fqdn = format!("{}.", domain.trim_end_matches('.'));
        Ok(match self.0.mx_lookup(fqdn).await {
            Ok(lookup) => lookup
                .iter()
                .map(|mx| (mx.preference(), mx.exchange().to_utf8()))
                .collect(),
            Err(e) if no_data(&e) => Vec::new(),
            Err(e) if e.is_nx_domain() => return Err(RoutingError::UnknownDomain),
            Err(_) => return Err(RoutingError::Temporary),
        })
    }

    pub async fn addresses(&self, host: &str) -> Result<Vec<IpAddr>, RoutingError> {
        if let Ok(ip) = host.parse() {
            return Ok(vec![ip]);
        }
        self.0
            .lookup_ip(format!("{host}."))
            .await
            .map(|ips| ips.iter().collect())
            .map_err(|_| RoutingError::Temporary)
    }
}
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PublishedMx {
    Published { records: Vec<(u16, String)> },
    Missing,
    Unreachable,
}

/// Inspect published MX records without synthesizing delivery fallbacks or pruning routes.
pub async fn inspect_mx(resolver: Option<&MailDns>, domain: &str) -> PublishedMx {
    let Some(dns) = resolver else {
        return PublishedMx::Unreachable;
    };
    match tokio::time::timeout(
        std::time::Duration::from_secs(5),
        dns.published_exchanges(domain),
    )
    .await
    {
        Ok(Ok(mut records)) if !records.is_empty() => {
            records.sort_unstable();
            PublishedMx::Published { records }
        }
        Ok(Ok(_)) | Ok(Err(RoutingError::UnknownDomain)) => PublishedMx::Missing,
        _ => PublishedMx::Unreachable,
    }
}

fn address_literal(domain: &str) -> Option<IpAddr> {
    let literal = domain.strip_prefix('[')?.strip_suffix(']')?;
    if literal
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("IPv6:"))
    {
        literal[5..]
            .parse::<std::net::Ipv6Addr>()
            .ok()
            .map(IpAddr::V6)
    } else {
        literal.parse::<std::net::Ipv4Addr>().ok().map(IpAddr::V4)
    }
}

fn no_data(e: &ResolveError) -> bool {
    matches!(
        e.proto().map(|p| p.kind()),
        Some(ProtoErrorKind::NoRecordsFound {
            response_code: ResponseCode::NoError,
            ..
        })
    )
}

fn order_exchanges(
    mut records: Vec<(u16, String)>,
    domain: &str,
    local_host: &str,
) -> Result<Vec<String>, RoutingError> {
    if records.is_empty() {
        records.push((0, domain.to_owned()));
    }
    if records.len() == 1 && records[0] == (0, ".".into()) {
        return Err(RoutingError::NoMail);
    }
    // Ignore a null record mixed with real exchanges (RFC 7505 section 3).
    records.retain(|(_, host)| host != ".");
    if records.is_empty() {
        return Err(RoutingError::Temporary);
    }
    for (_, host) in &mut records {
        *host = host.trim_end_matches('.').to_ascii_lowercase();
    }
    if let Some(cutoff) = records
        .iter()
        .filter(|(_, h)| h.eq_ignore_ascii_case(local_host))
        .map(|(p, _)| *p)
        .min()
    {
        records.retain(|(p, _)| *p < cutoff);
        if records.is_empty() {
            return Err(RoutingError::Loop);
        }
    }
    records.shuffle(&mut rand::rng());
    records.sort_by_key(|(preference, _)| *preference);
    let mut seen = std::collections::HashSet::new();
    Ok(records
        .into_iter()
        .filter_map(|(_, host)| seen.insert(host.clone()).then_some(host))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loop_removal_keeps_only_strictly_better_preferences() {
        let records = vec![
            (5, "best.example.".into()),
            (10, "secondary.example.".into()),
            (10, "SELF.EXAMPLE.".into()),
            (20, "last.example.".into()),
        ];
        assert_eq!(
            order_exchanges(records, "example", "self.example").unwrap(),
            ["best.example"]
        );
        assert_eq!(
            order_exchanges(vec![], "self.example", "self.example"),
            Err(RoutingError::Loop)
        );
    }
    #[test]
    fn null_mx_with_real_exchanges_and_address_literals() {
        let records = vec![(0, ".".into()), (10, "mail.example.".into())];
        assert_eq!(
            order_exchanges(records, "example", "other").unwrap(),
            ["mail.example"]
        );
        assert_eq!(
            address_literal("[IPv6:2001:db8::1]").unwrap().to_string(),
            "2001:db8::1"
        );
        assert_eq!(
            address_literal("[192.0.2.1]").unwrap().to_string(),
            "192.0.2.1"
        );
    }
}
