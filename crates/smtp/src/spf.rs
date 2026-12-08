//! Evaluate the SMTP envelope identity against the actual connection peer.
use super::policies::Policies;
use mail_auth::{
    MessageAuthenticator, Parameters, SpfResult, Txt,
    common::parse::TxtRecordParser,
    hickory_resolver::proto::rr::RData,
    spf::{Spf, verify::SpfParameters},
};
use rmail_core::{SpfCheck, SpfIdentity, SpfStatus, valid_hostname};
use std::{net::IpAddr, time::Duration};
use tokio::sync::{OnceCell, Semaphore};

// mail-auth selects the first parseable TXT record. Check each selected policy
// (including include and redirect targets) against the complete DNS record set.
async fn evaluate(auth: &MessageAuthenticator, params: SpfParameters<'_>) -> SpfStatus {
    let policies = Policies::default();
    let outcome = auth
        .verify_spf(Parameters::new(params).with_txt_cache(&policies))
        .await;
    for (name, evaluated) in policies.0.into_inner().unwrap() {
        let expected = match evaluated {
            Txt::Spf(policy) => Some(policy),
            Txt::Error(_) if outcome.result() == SpfResult::None => None,
            _ => continue,
        };
        let Ok(answer) = auth.resolver().txt_lookup(name.as_ref()).await else {
            return SpfStatus::TemporaryError;
        };
        let mut candidates = answer.answers().iter().filter_map(|rr| {
            let RData::TXT(txt) = &rr.data else {
                return None;
            };
            let value: Vec<u8> = txt
                .txt_data
                .iter()
                .flat_map(|part| part.iter().copied())
                .collect();
            value
                .split(|&b| b == b' ')
                .next()?
                .eq_ignore_ascii_case(b"v=spf1")
                .then_some(value)
        });
        let Some(record) = candidates.next() else {
            if expected.is_some() {
                return SpfStatus::PermanentError;
            }
            continue;
        };
        if candidates.next().is_some() {
            return SpfStatus::PermanentError;
        }
        let Ok(published) = Spf::parse(&record) else {
            return SpfStatus::PermanentError;
        };
        if expected.as_deref() != Some(&published) {
            return SpfStatus::TemporaryError;
        }
    }
    match outcome.result() {
        SpfResult::Pass => SpfStatus::Pass,
        SpfResult::Fail => SpfStatus::Fail,
        SpfResult::SoftFail => SpfStatus::SoftFail,
        SpfResult::Neutral => SpfStatus::Neutral,
        SpfResult::None => SpfStatus::None,
        SpfResult::TempError => SpfStatus::TemporaryError,
        SpfResult::PermError => SpfStatus::PermanentError,
    }
}

pub(super) fn inspect(peer: IpAddr, helo: &str, receiver: &str, sender: &str) -> SpfCheck {
    tokio::runtime::Handle::current().block_on(check(
        &super::MAIL_AUTH,
        peer,
        helo,
        receiver,
        sender,
    ))
}

async fn check(
    resolver: &OnceCell<MessageAuthenticator>,
    peer: IpAddr,
    helo: &str,
    receiver: &str,
    sender: &str,
) -> SpfCheck {
    static SLOTS: Semaphore = Semaphore::const_new(4);
    let (identity, domain) = if sender.is_empty() {
        (SpfIdentity::Helo, helo)
    } else {
        (
            SpfIdentity::MailFrom,
            sender.rsplit_once('@').map_or("", |(_, d)| d),
        )
    };
    let domain = domain.strip_suffix('.').unwrap_or(domain);
    if !valid_hostname(domain) || !domain.contains('.') || domain.parse::<IpAddr>().is_ok() {
        return SpfCheck {
            identity,
            domain: None,
            status: SpfStatus::None,
        };
    }
    let status = if let Ok(_slot) = SLOTS.try_acquire() {
        tokio::time::timeout(Duration::from_secs(4), async {
            let Ok(auth) = resolver
                .get_or_try_init(|| async { MessageAuthenticator::new_system_conf() })
                .await
            else {
                return SpfStatus::TemporaryError;
            };
            let peer = peer.to_canonical();
            let params = if sender.is_empty() {
                SpfParameters::verify_ehlo(peer, domain, receiver)
            } else {
                SpfParameters::verify_mail_from(peer, helo, receiver, sender)
            };
            evaluate(auth, params).await
        })
        .await
        .unwrap_or(SpfStatus::TemporaryError)
    } else {
        SpfStatus::Unchecked
    };
    SpfCheck {
        identity,
        domain: Some(domain.to_ascii_lowercase()),
        status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dns::TestDns;

    #[tokio::test]
    async fn dns_service_failure_is_temporary() {
        let dns = TestDns::with_response(|_| {
            (
                mail_auth::hickory_resolver::proto::op::ResponseCode::ServFail,
                vec![],
            )
        })
        .await;
        let result = check(
            &dns.resolver,
            "192.0.2.1".parse().unwrap(),
            "helo.example",
            "receiver.example",
            "alice@sender.example",
        )
        .await;
        assert_eq!(result.status, SpfStatus::TemporaryError);
    }

    #[tokio::test]
    async fn envelope_and_null_path_use_the_connected_ip_and_distinct_identities() {
        let dns = TestDns::start(|name| match name {
            "mail.example." => vec![
                vec![b"V=SPF1 ip4:192.0.2.1 ".to_vec(), b"-all".to_vec()],
                vec![b"site=other".to_vec()],
            ],
            "helo.example." => vec![vec![b"v=spf1 ip6:2001:db8::1 ~all".to_vec()]],
            "invalid.example." => vec![vec![b"v=spf1 include:duplicate.example +all".to_vec()]],
            "duplicate.example." => {
                vec![vec![b"v=spf1 +all".to_vec()], vec![b"v=spf1 -all".to_vec()]]
            }
            _ => vec![],
        })
        .await;
        for (sender, ip, status) in [
            ("alice@mail.example", "::ffff:192.0.2.1", SpfStatus::Pass),
            ("alice@mail.example", "192.0.2.2", SpfStatus::Fail),
            ("", "2001:db8::1", SpfStatus::Pass),
            ("", "192.0.2.1", SpfStatus::SoftFail),
            ("a@invalid.example", "192.0.2.1", SpfStatus::PermanentError),
            ("a@absent.example", "192.0.2.1", SpfStatus::None),
        ] {
            let observed = check(
                &dns.resolver,
                ip.parse().unwrap(),
                "helo.example",
                "receiver.example",
                sender,
            )
            .await;
            assert_eq!(observed.status, status, "{sender} {ip}");
            let (identity, domain) = match sender.rsplit_once('@') {
                Some((_, domain)) => (SpfIdentity::MailFrom, domain),
                None => (SpfIdentity::Helo, "helo.example"),
            };
            assert_eq!(observed.identity, identity);
            assert_eq!(observed.domain.as_deref(), Some(domain));
        }
        let skipped = check(
            &OnceCell::new(),
            "127.0.0.1".parse().unwrap(),
            "[127.0.0.1]",
            "receiver.example",
            "",
        )
        .await;
        assert_eq!(skipped.status, SpfStatus::None);
        assert_eq!(skipped.domain, None);
    }
}
