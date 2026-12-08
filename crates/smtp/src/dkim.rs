//! Locally observed DKIM results are stored separately from untrusted message headers.
use mail_auth::{
    AuthenticatedMessage, DkimResult, MessageAuthenticator,
    common::crypto::{Algorithm, HashAlgorithm, HashContext, HashImpl, Sha1, Sha256},
    dkim::canonicalize::BodyHasher,
};
use rmail_core::{SignatureCheck, SignatureStatus, read_header_block, valid_hostname};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    time::Duration,
};
use tokio::sync::{OnceCell, Semaphore};

fn single(status: SignatureStatus) -> Vec<SignatureCheck> {
    vec![SignatureCheck {
        status,
        domain: None,
    }]
}

fn hash_body(message: &mut AuthenticatedMessage<'_>, mut body: impl Read) -> io::Result<()> {
    let mut hashers: Vec<_> = message
        .body_hashes
        .iter()
        .map(|(mode, algorithm, length, _)| {
            let context = match algorithm {
                HashAlgorithm::Sha1 => Sha1::hasher(),
                HashAlgorithm::Sha256 => Sha256::hasher(),
            };
            BodyHasher::new(context, *mode, *length)
        })
        .collect();
    if !hashers.is_empty() {
        let mut block = [0; 16384];
        loop {
            let n = body.read(&mut block)?;
            if n == 0 {
                break;
            }
            for hasher in &mut hashers {
                hasher.write(&block[..n]);
            }
        }
    }
    for (hash, hasher) in message.body_hashes.iter_mut().zip(hashers) {
        hash.3 = hasher.finish().0.complete().as_ref().to_vec();
    }
    Ok(())
}

pub(super) fn inspect(file: File, trace_length: u64) -> io::Result<Vec<SignatureCheck>> {
    inspect_with(file, trace_length, &super::MAIL_AUTH)
}

fn inspect_with(
    mut file: File,
    trace_length: u64,
    resolver: &OnceCell<MessageAuthenticator>,
) -> io::Result<Vec<SignatureCheck>> {
    static CHECKS: Semaphore = Semaphore::const_new(4);
    file.seek(SeekFrom::Start(trace_length))?;
    let Some(headers) = read_header_block(&mut file)? else {
        return Ok(single(SignatureStatus::Unchecked));
    };
    let count = headers
        .split(|&b| b == b'\n')
        .filter(|line| {
            line.iter().position(|&b| b == b':').is_some_and(|i| {
                line[..i]
                    .trim_ascii_end()
                    .eq_ignore_ascii_case(b"DKIM-Signature")
            })
        })
        .count();
    if count == 0 {
        return Ok(Vec::new());
    }
    let Ok(_slot) = CHECKS.try_acquire() else {
        return Ok(single(SignatureStatus::Unchecked));
    };
    if count > 8 {
        return Ok(single(SignatureStatus::Unchecked));
    }
    let Some(mut message) = AuthenticatedMessage::parse(&headers) else {
        return Ok(single(SignatureStatus::PermanentError));
    };
    // Bound the header matching work per signature before verification.
    if message.body_offset as usize != headers.len()
        || message.dkim_headers.len() > count
        || message.headers.len() > 1024
        || message.dkim_headers.iter().any(|h| h.header.h.len() > 128)
    {
        return Ok(single(SignatureStatus::Unchecked));
    }
    file.seek(SeekFrom::Start(trace_length + headers.len() as u64))?;
    let mut local = Vec::new();
    let has_from = message
        .headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(b"from"));
    message.dkim_headers.retain(|header| {
        let sig = &header.header;
        let usable = has_from
            && sig.a != Algorithm::RsaSha1
            && valid_hostname(&sig.d)
            && valid_hostname(&sig.s)
            && sig.h.iter().any(|name| name.eq_ignore_ascii_case("from"));
        if !usable {
            local.push(SignatureCheck {
                status: SignatureStatus::PermanentError,
                domain: valid_hostname(&sig.d).then(|| sig.d.to_ascii_lowercase()),
            });
        }
        usable
    });
    if message.dkim_headers.is_empty() {
        local.resize_with(count, || SignatureCheck {
            status: SignatureStatus::PermanentError,
            domain: None,
        });
        return Ok(local);
    }
    hash_body(&mut message, file)?;
    let result = tokio::runtime::Handle::current().block_on(async {
        let Ok(resolver) = resolver
            .get_or_try_init(|| async { MessageAuthenticator::new_system_conf() })
            .await
        else {
            return single(SignatureStatus::TemporaryError);
        };
        let Ok(results) =
            tokio::time::timeout(Duration::from_secs(5), resolver.verify_dkim(&message)).await
        else {
            return single(SignatureStatus::TemporaryError);
        };
        local.extend(results.into_iter().map(|out| {
            let domain = out.signature().map(|s| s.d.to_ascii_lowercase());
            let status = match out.result() {
                DkimResult::Pass => SignatureStatus::Pass,
                DkimResult::PermError(_) => SignatureStatus::PermanentError,
                DkimResult::Fail(_)
                | DkimResult::Neutral(mail_auth::Error::Dkim(
                    mail_auth::dkim::DkimError::FailedBodyHashMatch,
                )) => SignatureStatus::Fail,
                DkimResult::TempError(_) => SignatureStatus::TemporaryError,
                DkimResult::Neutral(_) | DkimResult::None => SignatureStatus::Neutral,
            };
            SignatureCheck { status, domain }
        }));
        local.resize_with(count, || SignatureCheck {
            status: SignatureStatus::PermanentError,
            domain: None,
        });
        local
    });
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use mail_auth::{
        common::{crypto::Ed25519Key, headers::HeaderWriter},
        dkim::DkimSigner,
    };
    use std::io::Write;

    #[tokio::test]
    async fn verifies_streamed_body_with_published_key_and_detects_changes() {
        let key = Ed25519Key::from_pkcs8_der(&Ed25519Key::generate_pkcs8().unwrap()).unwrap();
        let txt = format!(
            "v=DKIM1; k=ed25519; p={}",
            STANDARD.encode(key.public_key())
        );
        let dns = crate::test_dns::TestDns::start(move |name| {
            assert_eq!(name, "s._domainkey.example.org.");
            vec![vec![txt.as_bytes().to_vec()]]
        })
        .await;
        tokio::task::spawn_blocking(move || {
            let source = format!(
                "From: alice@example.org\r\nSubject: signed\r\n\r\n{}",
                "signed line\r\n".repeat(5000)
            );
            let signature = DkimSigner::from_key(key)
                .domain("example.org")
                .selector("s")
                .headers(["From", "Subject"])
                .sign(source.as_bytes())
                .unwrap()
                .to_header();
            let trace = b"Received: by local.test\r\n";
            for (suffix, expected) in [
                ("", SignatureStatus::Pass),
                ("changed\r\n", SignatureStatus::Fail),
            ] {
                let mut file = tempfile::tempfile().unwrap();
                file.write_all(trace).unwrap();
                write!(file, "{signature}{source}{suffix}").unwrap();
                let results = inspect_with(file, trace.len() as u64, &dns.resolver).unwrap();
                assert_eq!(results.len(), 1);
                assert_eq!(results[0].domain.as_deref(), Some("example.org"));
                assert_eq!(results[0].status, expected);
            }
        })
        .await
        .unwrap();
    }
}
