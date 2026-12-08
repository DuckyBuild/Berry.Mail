//! Evaluate the visible author's domain using locally observed authentication.
use super::policies::Policies;
use mail_auth::{
    AuthenticatedMessage, DkimOutput, DmarcResult, MessageAuthenticator, Parameters, SpfOutput,
    SpfResult, Txt,
    common::{parse::TxtRecordParser, to_a_label},
    dkim::Signature,
    dmarc::verify::DmarcParameters,
    hickory_resolver::proto::rr::RData,
};
use rmail_core::{
    DmarcCheck, DmarcStatus, SignatureCheck, SignatureStatus, SpfCheck, SpfStatus,
    read_header_block, valid_hostname,
};
use std::{
    fs::File,
    io::{self, Seek, SeekFrom},
    time::Duration,
};
use tokio::sync::{OnceCell, Semaphore};

pub(super) fn inspect(
    mut file: File,
    offset: u64,
    spf: &SpfCheck,
    dkim: &[SignatureCheck],
) -> io::Result<DmarcCheck> {
    file.seek(SeekFrom::Start(offset))?;
    let headers = read_header_block(file)?;
    Ok(tokio::runtime::Handle::current().block_on(check(
        headers.as_deref(),
        spf,
        dkim,
        &super::MAIL_AUTH,
    )))
}

async fn check(
    headers: Option<&[u8]>,
    spf: &SpfCheck,
    dkim: &[SignatureCheck],
    resolver: &OnceCell<MessageAuthenticator>,
) -> DmarcCheck {
    static SLOTS: Semaphore = Semaphore::const_new(4);
    let mut result = DmarcCheck {
        domain: None,
        status: DmarcStatus::Unchecked,
        policy: None,
    };
    let Some(message) = headers.and_then(AuthenticatedMessage::parse) else {
        return result;
    };
    if message
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(b"from"))
        .count()
        != 1
    {
        return result;
    }
    for from in &message.from {
        let Some((_, domain)) = from.rsplit_once('@') else {
            return result;
        };
        let domain = to_a_label(domain);
        if !valid_hostname(&domain)
            || !domain.contains('.')
            || result.domain.as_deref().is_some_and(|d| d != domain)
        {
            result.domain = None;
            return result;
        }
        result.domain = Some(domain.into_owned());
    }
    if result.domain.is_none() {
        return result;
    }
    let Ok(_slot) = SLOTS.try_acquire() else {
        return result;
    };
    let evaluation = tokio::time::timeout(Duration::from_secs(4), async {
        let auth = resolver
            .get_or_try_init(|| async { MessageAuthenticator::new_system_conf() })
            .await
            .ok()?;
        let envelope = spf.domain.as_deref().unwrap_or("");
        let spf_output = SpfOutput::new(envelope.to_owned()).with_result(match spf.status {
            SpfStatus::Pass => SpfResult::Pass,
            SpfStatus::TemporaryError | SpfStatus::Unchecked => SpfResult::TempError,
            _ => SpfResult::None,
        });
        // DMARC consumes only the authenticated domain and outcome of each signature.
        let signatures: Vec<_> = dkim
            .iter()
            .filter_map(|s| {
                let domain = s.domain.as_ref()?;
                let outcome = match s.status {
                    SignatureStatus::Pass => DkimOutput::pass(),
                    SignatureStatus::TemporaryError => DkimOutput::temp_err(mail_auth::Error::Dns(
                        mail_auth::DnsError::Resolver(String::new()),
                    )),
                    _ => return None,
                };
                Some((
                    Signature {
                        d: domain.clone(),
                        ..Default::default()
                    },
                    outcome,
                ))
            })
            .collect();
        let outputs: Vec<_> = signatures
            .iter()
            .map(|(sig, outcome)| outcome.clone().with_signature(sig))
            .collect();
        let output = evaluate(auth, &message, &outputs, envelope, &spf_output).await?;
        let status = match output.result() {
            DmarcResult::Pass => DmarcStatus::Pass,
            DmarcResult::Fail(_)
                if dkim.iter().any(|s| {
                    s.status == SignatureStatus::Unchecked
                        || (s.status == SignatureStatus::TemporaryError && s.domain.is_none())
                }) =>
            {
                DmarcStatus::Unchecked
            }
            DmarcResult::Fail(_) => DmarcStatus::Fail,
            DmarcResult::TempError(_) => DmarcStatus::TemporaryError,
            DmarcResult::PermError(_) => DmarcStatus::PermanentError,
            DmarcResult::None => DmarcStatus::None,
        };
        Some((
            status,
            output.dmarc_record().map(|_| output.policy().to_string()),
        ))
    })
    .await;
    (result.status, result.policy) = evaluation
        .ok()
        .flatten()
        .unwrap_or((DmarcStatus::TemporaryError, None));
    result
}

async fn evaluate<'a>(
    auth: &MessageAuthenticator,
    message: &'a AuthenticatedMessage<'a>,
    signatures: &[DkimOutput<'a>],
    envelope: &str,
    spf: &SpfOutput,
) -> Option<mail_auth::DmarcOutput> {
    let policies = Policies::default();
    let mut validated = std::collections::HashSet::new();
    loop {
        let params = DmarcParameters::new(message, signatures, envelope, spf);
        let output = auth
            .verify_dmarc(Parameters::new(params).with_txt_cache(&policies))
            .await;
        // mail-auth selects the first parseable record. RFC 9989 discards all
        // policies at a multiply published owner and continues the tree walk.
        let names: Vec<_> = policies
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| !validated.contains(*name))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let mut discarded = false;
        for (name, previous) in names {
            let lookup = auth.resolver().txt_lookup(name.as_ref()).await.ok()?;
            let mut candidates = lookup.answers().iter().filter_map(|r| {
                let RData::TXT(txt) = &r.data else {
                    return None;
                };
                let bytes: Vec<_> = txt
                    .txt_data
                    .iter()
                    .flat_map(|s| s.iter().copied())
                    .collect();
                let tag = bytes.split(|&b| b == b';').next()?;
                let separator = tag.iter().position(|&b| b == b'=')?;
                (tag[..separator].trim_ascii_end().eq_ignore_ascii_case(b"v")
                    && tag[separator + 1..].trim_ascii() == b"DMARC1")
                    .then_some(bytes)
            });
            let policy = candidates
                .next()
                .filter(|_| candidates.next().is_none())
                .and_then(|bytes| mail_auth::dmarc::Dmarc::parse(&bytes).ok());
            let unchanged = match (&previous, &policy) {
                (Txt::Dmarc(old), Some(new)) => old.as_ref() == new,
                (
                    Txt::Error(mail_auth::Error::Dns(mail_auth::DnsError::InvalidRecordType)),
                    None,
                ) => true,
                _ => false,
            };
            if !unchanged {
                let value = policy
                    .map(|p| Txt::Dmarc(std::sync::Arc::new(p)))
                    .unwrap_or(Txt::Error(mail_auth::Error::Dns(
                        mail_auth::DnsError::InvalidRecordType,
                    )));
                policies.0.lock().unwrap().insert(name.clone(), value);
                discarded = true;
            }
            validated.insert(name);
        }
        if !discarded {
            return Some(output);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dns::TestDns;
    use rmail_core::SpfIdentity;
    #[tokio::test]
    async fn aligns_only_local_results_and_discovers_parent_policy() {
        let dns = TestDns::start(|name| match name {
            "_dmarc.example.org." => vec![vec![
                b"v=DMARC1; p=".to_vec(),
                b"quarantine; psd=n".to_vec(),
            ]],
            "_dmarc.strict.example.org." => {
                vec![vec![b"v=DMARC1; p=reject; adkim=s; aspf=s".to_vec()]]
            }
            "_dmarc.testing.example.org." => vec![vec![b"v=DMARC1; p=quarantine; t=y".to_vec()]],
            "_dmarc.dup.example.org." => vec![
                vec![b"v=DMARC1; p=none; psd=n".to_vec()],
                vec![b"v = DMARC1; p=reject".to_vec()],
            ],
            _ => vec![],
        })
        .await;
        for (author, sender, status, signature, expected, policy) in [
            (
                "child.example.org",
                "mx.example.org",
                SpfStatus::Pass,
                None,
                DmarcStatus::Pass,
                Some("quarantine"),
            ),
            (
                "strict.example.org",
                "mx.example.org",
                SpfStatus::Pass,
                None,
                DmarcStatus::Fail,
                Some("reject"),
            ),
            (
                "strict.example.org",
                "other.net",
                SpfStatus::Fail,
                Some("strict.example.org"),
                DmarcStatus::Pass,
                Some("reject"),
            ),
            (
                "strict.example.org",
                "strict.example.org",
                SpfStatus::TemporaryError,
                None,
                DmarcStatus::TemporaryError,
                Some("reject"),
            ),
            (
                "dup.example.org",
                "dup.example.org",
                SpfStatus::Pass,
                None,
                DmarcStatus::Pass,
                Some("quarantine"),
            ),
            (
                "testing.example.org",
                "unrelated.test",
                SpfStatus::Fail,
                None,
                DmarcStatus::Fail,
                Some("none"),
            ),
            (
                "absent.example",
                "absent.example",
                SpfStatus::Pass,
                None,
                DmarcStatus::None,
                None,
            ),
        ] {
            let header = format!(
                "From: Test <test@{author}>\r\nAuthentication-Results: other; dmarc=pass\r\n\r\n"
            );
            let spf = SpfCheck {
                domain: Some(sender.into()),
                identity: SpfIdentity::MailFrom,
                status,
            };
            let dkim: Vec<_> = signature
                .map(|d: &str| SignatureCheck {
                    domain: Some(d.into()),
                    status: SignatureStatus::Pass,
                })
                .into_iter()
                .collect();
            let r = check(Some(header.as_bytes()), &spf, &dkim, &dns.resolver).await;
            assert_eq!(
                (r.status, r.policy.as_deref()),
                (expected, policy),
                "{author}"
            );
        }
        let spf = SpfCheck {
            domain: Some("example.org".into()),
            identity: SpfIdentity::MailFrom,
            status: SpfStatus::Pass,
        };
        let r = check(
            Some(b"From: a@example.org\r\nFrom: b@example.org\r\n\r\n"),
            &spf,
            &[],
            &dns.resolver,
        )
        .await;
        assert_eq!(r.status, DmarcStatus::Unchecked);
    }
}
