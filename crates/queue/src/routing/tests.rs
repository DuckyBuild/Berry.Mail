use super::*;
use hickory_resolver::{
    TokioResolver,
    config::{LookupIpStrategy, NameServerConfig, ResolverConfig},
    name_server::TokioConnectionProvider,
    proto::{
        op::{Message, MessageType, ResponseCode},
        rr::{
            Name, RData, Record, RecordType,
            rdata::{A, AAAA, CNAME, MX, PTR, TXT},
        },
        xfer::Protocol,
    },
};
use rmail_core::MailCore;
use rmail_storage::LocalStore;
use std::{
    fs,
    io::{Read, Seek, Write},
    sync::{Arc, Mutex},
};
use tokio::{
    net::{TcpListener, UdpSocket},
    sync::oneshot,
};

struct TestDns {
    client: MailDns,
    queries: Arc<Mutex<Vec<(String, RecordType)>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for TestDns {
    fn drop(&mut self) {
        self.task.abort();
    }
}
async fn authoritative_dns() -> TestDns {
    dns_with_default_address(A::new(127, 0, 0, 1)).await
}

async fn dns_with_default_address(default_address: A) -> TestDns {
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = udp.local_addr().unwrap();
    let queries = Arc::new(Mutex::new(Vec::new()));
    let history = queries.clone();
    let task = tokio::spawn(async move {
        let mut buf = [0; 2048];
        loop {
            let (n, client) = udp.recv_from(&mut buf).await.unwrap();
            let request = Message::from_vec(&buf[..n]).unwrap();
            let query = request.queries()[0].clone();
            let hostname = query.name().to_utf8();
            let kind = query.query_type();
            history.lock().unwrap().push((hostname.clone(), kind));
            let mut reply = Message::new();
            reply
                .set_id(request.id())
                .set_message_type(MessageType::Response)
                .set_authoritative(true)
                .set_recursion_desired(request.recursion_desired())
                .set_recursion_available(true)
                .add_query(query.clone());
            let mx = |p, host| RData::MX(MX::new(p, Name::from_ascii(host).unwrap()));
            let ptr = |host| RData::PTR(PTR(Name::from_ascii(host).unwrap()));
            let records = match (hostname.as_str(), kind) {
                ("dual-mx.example.org.", RecordType::MX) => vec![mx(10, "dual.example.org.")],
                ("mixed-mx.example.org.", RecordType::MX) => vec![mx(10, "mixed.example.org.")],
                ("dual.example.org.", RecordType::A) => vec![RData::A(default_address)],
                ("dual.example.org.", RecordType::AAAA) => {
                    vec![RData::AAAA(AAAA("fd00::1".parse().unwrap()))]
                }
                ("mixed.example.org.", RecordType::A) => {
                    vec![RData::A(default_address), RData::A(A::new(10, 0, 0, 1))]
                }
                ("private-mx.example.org.", RecordType::MX) => {
                    vec![mx(10, "internal.example.org.")]
                }
                ("partial-mx.example.org.", RecordType::MX) => vec![mx(10, "partial.example.org.")],
                ("internal.example.org." | "partial.example.org.", RecordType::A) => {
                    vec![RData::A(A::new(192, 168, 1, 2))]
                }
                ("internal.example.org.", RecordType::AAAA) => {
                    vec![RData::AAAA(AAAA("fd00::1".parse().unwrap()))]
                }
                ("partial-v6-mx.example.org.", RecordType::MX) => {
                    vec![mx(10, "partial-v6.example.org.")]
                }
                ("partial-v6.example.org.", RecordType::A)
                | ("partial.example.org.", RecordType::AAAA) => {
                    reply.set_response_code(ResponseCode::ServFail);
                    vec![]
                }
                ("broken-mx.example.org.", RecordType::MX) => vec![mx(10, "missing.example.org.")],
                ("v6-mx.example.org.", RecordType::MX) => vec![mx(10, "v6-only.example.org.")],
                ("alias-mx.example.org.", RecordType::MX) => vec![mx(10, "alias.example.org.")],
                ("down-mx.example.org.", RecordType::MX) => vec![mx(10, "down.example.org.")],
                ("ipv6.test.", RecordType::MX) => vec![mx(10, "mx.ipv6.test.")],
                ("mx.ipv6.test.", RecordType::AAAA) => {
                    vec![RData::AAAA(AAAA(std::net::Ipv6Addr::LOCALHOST))]
                }
                ("mx.ipv6.test." | "v6-only.example.org.", RecordType::A) => vec![],
                ("v6-only.example.org." | "partial-v6.example.org.", RecordType::AAAA) => {
                    vec![RData::AAAA(AAAA("2606:4700::8".parse().unwrap()))]
                }
                ("shared.example.org.", RecordType::MX) => {
                    vec![mx(10, "second.example.org."), mx(10, "first.example.org.")]
                }
                ("repeat.example.org.", RecordType::MX) => vec![
                    mx(20, "first.example.org."),
                    mx(10, "second.example.org."),
                    mx(5, "first.example.org."),
                ],
                ("target.example.org.", RecordType::MX) => {
                    vec![mx(20, "second.example.org."), mx(10, "first.example.org.")]
                }
                ("10.8.8.8.in-addr.arpa.", RecordType::PTR) => {
                    vec![ptr("another.example.org."), ptr("Mail.example.org.")]
                }
                (name, RecordType::PTR) if name.ends_with(".ip6.arpa.") => {
                    vec![ptr("v6.example.org.")]
                }
                ("12.8.8.8.in-addr.arpa.", RecordType::PTR) => {
                    reply.set_response_code(ResponseCode::ServFail);
                    vec![]
                }
                ("spf-ok.example.", RecordType::TXT) => vec![
                    RData::TXT(TXT::new(vec!["site-verification=x".into()])),
                    RData::TXT(TXT::new(vec![
                        "V=SPF1 include:relay.".into(),
                        "example -all".into(),
                    ])),
                ],
                ("spf-bad.example.", RecordType::TXT) => {
                    vec![RData::TXT(TXT::new(vec!["v=spf1 ip4:bad -all".into()]))]
                }
                ("spf-dup.example.", RecordType::TXT) => vec![
                    RData::TXT(TXT::new(vec!["v=spf1 -all".into()])),
                    RData::TXT(TXT::new(vec!["v=spf1 ~all".into()])),
                ],
                ("spf-fresh.example.", RecordType::TXT) => {
                    vec![RData::TXT(TXT::new(vec!["v=spf10 unrelated".into()]))]
                }
                ("_dmarc.protected.example.", RecordType::TXT) => vec![RData::TXT(TXT::new(vec![
                    "v=DMARC1; ".into(),
                    "p=reject".into(),
                ]))],
                ("_dmarc.dup.example.", RecordType::TXT) => vec![
                    RData::TXT(TXT::new(vec!["v=DMARC1; p=none".into()])),
                    RData::TXT(TXT::new(vec!["v=DMARC1; p=reject".into()])),
                ],
                ("_dmarc.bad.example.", RecordType::TXT) => {
                    vec![RData::TXT(TXT::new(vec!["v=DMARC1; p=bad".into()]))]
                }
                ("_dmarc.down.example.", _) => {
                    reply.set_response_code(ResponseCode::ServFail);
                    vec![]
                }
                ("dkim.example.org.", RecordType::TXT) => vec![RData::TXT(TXT::new(vec![
                    "v=DKIM1; ".into(),
                    "p=test".into(),
                ]))],
                ("mixed._domainkey.example.org.", RecordType::TXT) => vec![
                    RData::TXT(TXT::new(vec!["v=DKIM1; ".into(), "p=test".into()])),
                    RData::TXT(TXT::new(vec!["unrelated-verification=value".into()])),
                ],
                ("_rmail-verify.alias-outage.example.org.", RecordType::TXT)
                | ("_rmail-verify.alias.example.org.", RecordType::TXT | RecordType::CNAME) => {
                    vec![RData::CNAME(CNAME(
                        Name::from_ascii("_rmail-verify.example.org.").unwrap(),
                    ))]
                }
                ("_rmail-verify.example.org.", RecordType::TXT) => vec![
                    RData::TXT(TXT::new(vec!["rmail-verification=".into(), "old".into()])),
                    RData::TXT(TXT::new(vec![
                        "rmail-verification=".into(),
                        "current".into(),
                    ])),
                    RData::TXT(TXT::new(vec!["unrelated".into()])),
                ],
                ("duplicate.example.org.", RecordType::TXT) => vec![
                    RData::TXT(TXT::new(vec!["one".into()])),
                    RData::TXT(TXT::new(vec!["two".into()])),
                ],
                (
                    "alias-outage.example.org." | "_rmail-verify.alias-outage.example.org.",
                    RecordType::CNAME,
                ) => {
                    reply.set_response_code(ResponseCode::ServFail);
                    vec![]
                }
                ("alias-outage.example.org.", RecordType::A)
                | ("alias.example.org.", RecordType::A | RecordType::CNAME) => vec![RData::CNAME(
                    CNAME(Name::from_ascii("first.example.org.").unwrap()),
                )],
                ("null.example.org.", RecordType::MX) => vec![mx(0, ".")],
                ("missing.example.org.", _) => {
                    reply.set_response_code(ResponseCode::NXDomain);
                    vec![]
                }
                ("down.example.org.", _) => {
                    reply.set_response_code(ResponseCode::ServFail);
                    vec![]
                }
                ("multi.example.org.", RecordType::A) => vec![
                    RData::A(A::new(192, 0, 2, 1)),
                    RData::A(A::new(192, 0, 2, 2)),
                ],
                ("multi.example.org.", RecordType::AAAA) => vec![
                    RData::AAAA(AAAA("2001:db8::1".parse().unwrap())),
                    RData::AAAA(AAAA("2001:db8::2".parse().unwrap())),
                ],
                ("v6.example.org.", RecordType::AAAA) => {
                    vec![RData::AAAA(AAAA("2606:4700:4700::1111".parse().unwrap()))]
                }
                (_, RecordType::A) => vec![RData::A(default_address)],
                _ => vec![],
            };
            for data in records {
                reply.add_answer(Record::from_rdata(query.name().clone(), 10, data));
            }
            udp.send_to(&reply.to_vec().unwrap(), client).await.unwrap();
        }
    });
    let mut config = ResolverConfig::new();
    config.add_name_server(NameServerConfig::new(addr, Protocol::Udp));
    let mut builder =
        TokioResolver::builder_with_config(config, TokioConnectionProvider::default());
    builder.options_mut().attempts = 1;
    builder.options_mut().ip_strategy = LookupIpStrategy::Ipv4AndIpv6;
    TestDns {
        client: MailDns::with_resolver(builder.build()),
        queries,
        task,
    }
}

#[tokio::test]
async fn distinguishes_negative_dns_responses_and_implicit_mx() {
    let dns = authoritative_dns().await;
    for (domain, error) in [
        ("null.example.org", RoutingError::NoMail),
        ("missing.example.org", RoutingError::UnknownDomain),
        ("down.example.org", RoutingError::Temporary),
    ] {
        assert_eq!(dns.client.exchanges(domain, "mail.local").await, Err(error));
    }
    let domain = "fallback.example.org";
    assert_eq!(
        dns.client.exchanges(domain, "mail.local").await.unwrap(),
        [domain]
    );
    assert!(!dns.client.addresses(domain).await.unwrap().is_empty());
    let queries = dns.queries.lock().unwrap();
    assert!(
        queries
            .iter()
            .all(|(host, kind)| *kind == RecordType::MX || host == "fallback.example.org.")
    );
}

#[tokio::test]
async fn direct_mx_retries_next_host_after_tls_name_mismatch() {
    let dns = authoritative_dns().await;
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    core.bootstrap("root", "password").unwrap();
    let admin = core.login("root", "password").unwrap();
    let domain = core.create_domain(&admin, "target.example.org", 0).unwrap();
    let account = core
        .create_account(&admin, domain, "bob", "password", 0)
        .unwrap();
    let bob = core.login("bob@target.example.org", "password").unwrap();
    let inbox = core.mailboxes(&bob, account).unwrap()[0].id;

    let cert = rcgen::generate_simple_self_signed(vec!["second.example.org".into()]).unwrap();
    let chain = dir.path().join("chain.pem");
    let key = dir.path().join("key.pem");
    fs::write(&chain, cert.cert.pem()).unwrap();
    fs::write(&key, cert.signing_key.serialize_pem()).unwrap();
    let tls = rmail_tls::Certificate::load(&chain, &key).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.cert.der().clone()).unwrap();
    let client = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut routes = Routes::new("sending.example.test".into(), Route::Direct).unwrap();
    routes.mx_port = listener.local_addr().unwrap().port();
    routes.dns.set(dns.client.clone()).ok().unwrap();
    routes
        .connector
        .set(TlsConnector::from(Arc::new(client)))
        .ok()
        .unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(rmail_smtp::serve(
        listener,
        core.clone(),
        "second.example.org".into(),
        rmail_smtp::ListenerMode::Inbound(Some(tls)),
        async {
            let _ = stopped.await;
        },
    ));
    let origin = tempfile::tempdir().unwrap();
    let source = MailCore::new(LocalStore::start(origin.path()).unwrap());
    let (source_admin, _) = crate::tests::account(&source, "sending.example.test", "alice");
    let published =
        crate::tests::provision_dkim(&source, &source_admin, "mail.sending.example.test");
    let sender = "alice@sending.example.test";
    let session = source.login(sender, crate::tests::PASSWORD).unwrap();
    let raw = &b"From: Alice <alice@sending.example.test>\r\nSubject: direct\r\n\r\n.test\r\n"[..];
    source
        .submit(&session, sender, vec!["bob@target.example.org".into()], raw)
        .unwrap();
    let job = source.claim_delivery().unwrap().unwrap();
    let (file, signature) = source.prepare_delivery(&job).unwrap();
    let mut stored = Vec::new();
    source
        .delivery_body(&job)
        .unwrap()
        .read_to_end(&mut stored)
        .unwrap();
    assert_eq!(stored, raw);
    assert!(matches!(
        routes.deliver(&job, file, &signature).await,
        DeliveryOutcome::Delivered(250)
    ));
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    let mut received = String::new();
    core.open(&bob, inbox, 1)
        .unwrap()
        .read_to_string(&mut received)
        .unwrap();
    assert!(crate::tests::verifies(&received, &published).await);
    assert!(received.contains("by second.example.org with ESMTPS"));
    assert!(received.ends_with("\r\n.test\r\n"));
    let queried: Vec<_> = dns
        .queries
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, ty)| *ty == RecordType::A)
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(queried, ["first.example.org.", "second.example.org."]);
}

#[tokio::test]
async fn direct_delivery_reaches_an_ipv6_only_exchange() {
    let dns = authoritative_dns().await;
    let dir = tempfile::tempdir().unwrap();
    let target = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let (target_admin, target_account) = crate::tests::account(&target, "ipv6.test", "bob");
    let user = target
        .login("bob@ipv6.test", crate::tests::PASSWORD)
        .unwrap();
    let inbox = target.find_own_folder(&user, "Inbox").unwrap().unwrap();

    let listener = TcpListener::bind("[::1]:0").await.unwrap();
    let mut routes = Routes::new("source.test".into(), Route::Direct).unwrap();
    routes.mx_port = listener.local_addr().unwrap().port();
    routes.dns.set(dns.client.clone()).ok().unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(rmail_smtp::serve(
        listener,
        target.clone(),
        "mx.ipv6.test".into(),
        rmail_smtp::ListenerMode::Inbound(None),
        async {
            let _ = stopped.await;
        },
    ));

    let source_dir = tempfile::tempdir().unwrap();
    let source = MailCore::new(LocalStore::start(source_dir.path()).unwrap());
    let (admin, _) = crate::tests::account(&source, "source.test", "alice");
    let sender = source
        .login("alice@source.test", crate::tests::PASSWORD)
        .unwrap();
    let raw = b"From: alice@source.test\r\nSubject: IPv6 delivery\r\n\r\nIPv6 body\r\n";
    source
        .submit(
            &sender,
            "alice@source.test",
            vec!["bob@ipv6.test".into()],
            raw.as_slice(),
        )
        .unwrap();
    let job = source.claim_delivery().unwrap().unwrap();
    let (file, header) = source.prepare_delivery(&job).unwrap();
    let outcome =
        tokio::time::timeout(Duration::from_secs(30), routes.deliver(&job, file, &header))
            .await
            .unwrap();
    source.finish_delivery(job, outcome).unwrap();
    let rows = source.queue_entries(&admin, 0, 2).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].state.as_str(), rows[0].last_code),
        ("delivered", Some(250))
    );
    let target_domain = target.managed_domains(&target_admin, 0, 1).unwrap().items[0].id;
    target
        .set_catch_all(&target_admin, target_domain, Some(target_account))
        .unwrap();
    let draft = source
        .save_draft(
            &sender,
            None,
            rmail_core::DraftContent {
                to: r#""last,first>desk"@ipv6.test"#.into(),
                subject: "Quoted recipient".into(),
                markdown: "Delivery to a quoted mailbox".into(),
                ..Default::default()
            },
        )
        .unwrap();
    source
        .send_draft(&sender, draft.id, draft.revision)
        .unwrap();
    let job = source.claim_delivery().unwrap().unwrap();
    assert_eq!(job.recipient, r#""last,first>desk"@ipv6.test"#);
    let (file, signature) = source.prepare_delivery(&job).unwrap();
    let outcome = tokio::time::timeout(
        Duration::from_secs(30),
        routes.deliver(&job, file, &signature),
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, DeliveryOutcome::Delivered(250)),
        "{outcome:?}"
    );
    source.finish_delivery(job, outcome).unwrap();
    let mut quoted_message = String::new();
    target
        .open(&user, inbox.id, 2)
        .unwrap()
        .read_to_string(&mut quoted_message)
        .unwrap();
    assert!(quoted_message.contains(r#""last,first>desk"@ipv6.test"#));
    assert!(quoted_message.contains("Delivery to a quoted mailbox"));
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();

    assert_eq!(target.mailbox_status(&user, inbox.id).unwrap().messages, 2);
    let mut received = String::new();
    target
        .open(&user, inbox.id, 1)
        .unwrap()
        .read_to_string(&mut received)
        .unwrap();
    assert!(received.contains("([IPv6:::1]) by mx.ipv6.test"));
    assert!(received.as_bytes().ends_with(raw));
}

/// Simulate unencrypted mail exchanges. Both DNS names resolve to the listener,
/// so the accept count also proves whether the secondary was contacted.
#[tokio::test]
async fn retries_before_data_and_defers_after_an_ambiguous_final_reply() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    for lose_final_reply in [false, true] {
        let dns = authoritative_dns().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut routes = Routes::new("sender.example.org".into(), Route::Direct).unwrap();
        routes.mx_port = listener.local_addr().unwrap().port();
        routes.dns.set(dns.client.clone()).ok().unwrap();
        let message = b"Subject: test\r\n\r\n.body\r\n";
        let signature = "DKIM-Signature: test\r\n";
        let size = message.len() + signature.len();
        let peer = tokio::spawn(async move {
            let expected = if lose_final_reply { 1 } else { 2 };
            for index in 0..expected {
                let (socket, _) = listener.accept().await.unwrap();
                let (reader, mut writer) = socket.into_split();
                let mut lines = BufReader::new(reader).lines();
                writer
                    .write_all(b"220 peer.example.org ready\r\n")
                    .await
                    .unwrap();
                assert_eq!(
                    lines.next_line().await.unwrap().unwrap(),
                    "EHLO sender.example.org"
                );
                writer
                    .write_all(if index == 0 {
                        b"250 peer.example.org\r\n"
                    } else {
                        b"250-peer.example.org\r\n250 SIZE 99999\r\n"
                    })
                    .await
                    .unwrap();
                assert_eq!(
                    lines.next_line().await.unwrap().unwrap(),
                    if index == 0 {
                        "MAIL FROM:<a@sender.example.org>".to_owned()
                    } else {
                        format!("MAIL FROM:<a@sender.example.org> SIZE={size}")
                    }
                );
                writer.write_all(b"250 OK\r\n").await.unwrap();
                assert_eq!(
                    lines.next_line().await.unwrap().unwrap(),
                    "RCPT TO:<b@target.example.org>"
                );
                if index == 0 && !lose_final_reply {
                    writer
                        .write_all(b"451 4.2.2 Mailbox full\r\n")
                        .await
                        .unwrap();
                    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("QUIT"));
                    writer.write_all(b"221 Closing\r\n").await.unwrap();
                    continue;
                }
                writer.write_all(b"250 OK\r\n").await.unwrap();
                assert_eq!(lines.next_line().await.unwrap().unwrap(), "DATA");
                writer.write_all(b"354 Proceed\r\n").await.unwrap();
                let mut decoded = Vec::new();
                while let Some(line) = lines.next_line().await.unwrap() {
                    if line == "." {
                        break;
                    }
                    decoded.extend_from_slice(line.strip_prefix('.').unwrap_or(&line).as_bytes());
                    decoded.extend_from_slice(b"\r\n");
                }
                assert_eq!(decoded.len(), size);
                assert_eq!(decoded, [signature.as_bytes(), message].concat());
                if !lose_final_reply {
                    writer.write_all(b"250 Stored\r\n").await.unwrap();
                    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("QUIT"));
                    // The peer closes during QUIT after accepting this recipient.
                }
            }
        });
        let job = DeliveryJob {
            id: 1,
            original: String::new(),
            sender: "a@sender.example.org".into(),
            recipient: "b@target.example.org".into(),
            attempt: 1,
            original_sender: None,
        };
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"Return-Path: <a@sender.example.org>\r\n")
            .unwrap();
        let wire_start = file.stream_position().unwrap();
        file.write_all(message).unwrap();
        file.seek(std::io::SeekFrom::Start(wire_start)).unwrap();
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            routes.deliver(&job, file, signature),
        )
        .await
        .unwrap();
        peer.await.unwrap();
        if lose_final_reply {
            assert!(matches!(outcome, DeliveryOutcome::Temporary(_)));
            assert!(
                !dns.queries
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(name, _)| name == "second.example.org.")
            );
        } else {
            assert!(matches!(outcome, DeliveryOutcome::Delivered(250)));
        }
    }
}

#[tokio::test]
async fn mx_size_preflight_tries_other_exchanges_before_failing_the_recipient() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    for second in [
        "250 SIZE 99",
        "250 SIZE 100",
        "250 SIZE 0",
        "250 SIZE",
        "421 Busy",
    ] {
        let dns = authoritative_dns().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut routes = Routes::new("sender.example.org".into(), Route::Direct).unwrap();
        routes.mx_port = listener.local_addr().unwrap().port();
        routes.dns.set(dns.client.clone()).ok().unwrap();
        let peer = tokio::spawn(async move {
            for reply in ["250 SIZE 99", second] {
                let (socket, _) = listener.accept().await.unwrap();
                let (reader, mut writer) = socket.into_split();
                let mut lines = BufReader::new(reader).lines();
                if reply.starts_with("421") {
                    writer.write_all(b"421 Busy\r\n").await.unwrap();
                    continue;
                }
                writer.write_all(b"220 peer ready\r\n").await.unwrap();
                assert_eq!(
                    lines.next_line().await.unwrap().unwrap(),
                    "EHLO sender.example.org"
                );
                writer
                    .write_all(format!("250-peer\r\n{reply}\r\n").as_bytes())
                    .await
                    .unwrap();
                if reply == "250 SIZE 99" {
                    assert_eq!(lines.next_line().await.unwrap().unwrap(), "QUIT");
                    writer.write_all(b"221 Bye\r\n").await.unwrap();
                } else {
                    for (command, result) in [
                        ("MAIL FROM:<a@sender.example.org> SIZE=100", "250 OK"),
                        ("RCPT TO:<b@target.example.org>", "250 OK"),
                        ("DATA", "354 Send message"),
                    ] {
                        assert_eq!(lines.next_line().await.unwrap().unwrap(), command);
                        writer
                            .write_all(format!("{result}\r\n").as_bytes())
                            .await
                            .unwrap();
                    }
                }
            }
        });
        let job = DeliveryJob {
            id: 1,
            original: String::new(),
            sender: "a@sender.example.org".into(),
            recipient: "b@target.example.org".into(),
            attempt: 1,
            original_sender: None,
        };
        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            routes.direct_session(&job, Some(100)),
        )
        .await
        .unwrap();
        match second {
            "250 SIZE 99" => assert!(matches!(
                outcome,
                Err(DeliveryOutcome::PermanentWithStatus {
                    code: None,
                    subject: 3,
                    detail: 4
                })
            )),
            "421 Busy" => assert!(matches!(
                outcome,
                Err(DeliveryOutcome::Temporary(Some(421)))
            )),
            _ => assert!(outcome.is_ok()),
        }
        tokio::time::timeout(Duration::from_secs(5), peer)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn verifies_published_records_without_delivery_fallbacks() {
    use rmail_dns::VerificationStatus::*;
    let dns = dns_with_default_address(A::new(8, 8, 8, 8)).await;
    use rmail_dns::{PublishedMx, inspect_mx};
    for (name, expected) in [
        (
            "target",
            PublishedMx::Published {
                records: vec![
                    (10, "first.example.org.".into()),
                    (20, "second.example.org.".into()),
                ],
            },
        ),
        (
            "null",
            PublishedMx::Published {
                records: vec![(0, ".".into())],
            },
        ),
        ("fallback", PublishedMx::Missing),
        ("missing", PublishedMx::Missing),
        ("down", PublishedMx::Unreachable),
    ] {
        assert_eq!(
            inspect_mx(Some(&dns.client), &format!("{name}.example.org")).await,
            expected
        );
    }
    for (kind, name, value, priority, expected) in [
        ("A", "first", "8.8.8.8", None, Verified),
        ("A", "first", "127.0.0.2", None, Invalid),
        ("A", "multi", "192.0.2.2", None, Warning),
        ("AAAA", "multi", "2001:db8::1", None, Warning),
        ("A", "multi", "192.0.2.3", None, Invalid),
        ("A", "alias", "127.0.0.1", None, Invalid),
        ("A", "alias-outage", "127.0.0.1", None, Unreachable),
        ("AAAA", "first", "::1", None, Missing),
        ("AAAA", "v6", "2606:4700:4700::1111", None, Verified),
        ("AAAA", "v6", "2001:db8::9", None, Invalid),
        ("MX", "target", "second.example.org.", Some(20), Warning),
        (
            "MX",
            "private-mx",
            "internal.example.org.",
            Some(10),
            Invalid,
        ),
        (
            "MX",
            "partial-mx",
            "partial.example.org.",
            Some(10),
            Unreachable,
        ),
        (
            "MX",
            "partial-v6-mx",
            "partial-v6.example.org.",
            Some(10),
            Unreachable,
        ),
        ("MX", "dual-mx", "dual.example.org.", Some(10), Warning),
        ("MX", "mixed-mx", "mixed.example.org.", Some(10), Warning),
        ("MX", "broken-mx", "missing.example.org.", Some(10), Invalid),
        ("MX", "v6-mx", "v6-only.example.org.", Some(10), Verified),
        ("MX", "alias-mx", "alias.example.org.", Some(10), Invalid),
        ("MX", "down-mx", "down.example.org.", Some(10), Unreachable),
        ("MX", "shared", "first.example.org.", Some(10), Warning),
        ("MX", "repeat", "first.example.org.", Some(20), Verified),
        ("MX", "target", "FIRST.EXAMPLE.ORG.", Some(10), Verified),
        ("MX", "target", "first.example.org.", Some(20), Invalid),
        ("MX", "fallback", "fallback.example.org.", Some(0), Missing),
        ("MX", "null", "null.example.org.", Some(10), Invalid),
        ("MX", "missing", "first.example.org.", Some(10), Missing),
        ("MX", "down", "first.example.org.", Some(10), Unreachable),
        ("TXT", "dkim", "v=DKIM1; p=test", None, Verified),
        ("TXT", "dkim", "v=DKIM1; p=other", None, Invalid),
        ("TXT", "duplicate", "one", None, Invalid),
        ("TXT", "mixed._domainkey", "v=DKIM1; p=test", None, Invalid),
    ] {
        let record = rmail_core::DnsRecord {
            kind,
            fqdn: format!("{name}.example.org."),
            relative_name: None,
            value: value.into(),
            priority,
        };
        let result = dns.client.check_record(&record).await;
        assert_eq!(result.status, expected, "{kind} {name}");
        assert_eq!(
            result.conflict,
            match name {
                "target" if expected == Warning => Some(rmail_dns::RecordConflict::PreferredMx),
                "multi" if expected == Warning =>
                    Some(rmail_dns::RecordConflict::AdditionalAddress),
                "dual-mx" | "mixed-mx" => Some(rmail_dns::RecordConflict::MxMixedAddresses),
                "private-mx" => Some(rmail_dns::RecordConflict::MxNonPublicAddress),
                "broken-mx" | "alias-mx" => Some(rmail_dns::RecordConflict::MxTargetAddress),
                "shared" => Some(rmail_dns::RecordConflict::SharedMx),
                "null" => Some(rmail_dns::RecordConflict::NullMx),
                "duplicate" | "mixed._domainkey" => Some(rmail_dns::RecordConflict::MultipleTxt),
                "alias" => Some(rmail_dns::RecordConflict::Cname),
                _ => None,
            }
        );
    }
}

#[tokio::test]
async fn ownership_matches_one_whole_txt_record_at_the_challenge_name() {
    use rmail_dns::VerificationStatus::*;
    let dns = authoritative_dns().await;
    for (fqdn, value, expected) in [
        (
            "_rmail-verify.example.org.",
            "rmail-verification=current",
            Verified,
        ),
        (
            "_rmail-verify.example.org.",
            "rmail-verification=old",
            Verified,
        ),
        (
            "_rmail-verify.example.org.",
            "rmail-verification=CURRENT",
            Invalid,
        ),
        (
            "_rmail-verify.example.org.",
            "rmail-verification=currentunrelated",
            Invalid,
        ),
        (
            "_rmail-verify.alias.example.org.",
            "rmail-verification=current",
            Invalid,
        ),
        (
            "_rmail-verify.alias-outage.example.org.",
            "rmail-verification=current",
            Unreachable,
        ),
        (
            "missing.example.org.",
            "rmail-verification=current",
            Missing,
        ),
        (
            "down.example.org.",
            "rmail-verification=current",
            Unreachable,
        ),
    ] {
        let proof = rmail_core::OwnershipChallenge {
            record: rmail_core::DnsRecord {
                kind: "TXT",
                fqdn: fqdn.into(),
                relative_name: None,
                value: value.into(),
                priority: None,
            },
            verified_at: None,
        };
        assert_eq!(
            rmail_dns::check_ownership(Some(&dns.client), &proof).await,
            expected,
            "{fqdn} {value}"
        );
    }
}

#[tokio::test]
async fn reverse_dns_checks_configured_name_and_original_address() {
    use rmail_dns::VerificationStatus::*;
    let dns = authoritative_dns().await;
    assert_eq!(
        dns.client
            .verify_forward("multi.example.org", "192.0.2.2".parse().unwrap())
            .await,
        Verified
    );
    let reserved = rmail_core::DnsSettings {
        hostname: "v6.example.org".into(),
        ipv4: None,
        ipv6: Some("2001:db8::8".parse().unwrap()),
        ipv6_confirmed: true,
    };
    assert!(
        rmail_dns::check_reverse(Some(&dns.client), &reserved)
            .await
            .is_empty()
    );
    // Publication filters exclude documentation ranges for both address families. All queries go to the local fixture.
    for (address, host, reverse, forward) in [
        ("8.8.8.10", "mail.example.org", Verified, Some(Invalid)),
        ("8.8.8.10", "nomatch.example.org", Invalid, None),
        ("8.8.8.11", "mail.example.org", Missing, None),
        ("8.8.8.12", "mail.example.org", Unreachable, None),
        (
            "2606:4700:4700::1111",
            "v6.example.org",
            Verified,
            Some(Verified),
        ),
    ] {
        let settings = rmail_core::DnsSettings {
            hostname: host.into(),
            ipv4: address.parse().ok(),
            ipv6: address.parse().ok(),
            ipv6_confirmed: true,
        };
        let checks = rmail_dns::check_reverse(Some(&dns.client), &settings).await;
        assert_eq!(checks.len(), 1, "{address}");
        assert_eq!(checks[0].address.to_string(), address);
        assert_eq!(checks[0].ptr, reverse);
        assert_eq!(checks[0].forward_confirmation, forward);
    }
}

#[tokio::test]
async fn dmarc_guidance_preserves_existing_and_parent_policies() {
    use rmail_dns::PolicyState::*;
    let dns = authoritative_dns().await;
    for (domain, state) in [
        ("protected.example", Published),
        ("child.protected.example", Parent),
        ("dup.example", Review),
        ("bad.example", Review),
        ("down.example", Unreachable),
        ("fresh.example", Missing),
    ] {
        let result = dns.client.inspect_dmarc(domain).await;
        assert_eq!(result.state, state, "{domain}");
        assert_eq!(result.suggestion.is_some(), state == Missing);
        if matches!(state, Parent | Published) {
            assert_eq!(result.owner, "_dmarc.protected.example.");
            assert_eq!(result.values, ["v=DMARC1; p=reject"]);
        }
    }
}

#[tokio::test]
async fn spf_guidance_requires_missing_policy_and_confirmed_addresses() {
    use rmail_dns::PolicyState::*;
    let dns = authoritative_dns().await;
    let senders = ["192.0.2.1".parse().unwrap(), "2001:db8::1".parse().unwrap()];
    for (domain, state) in [
        ("spf-ok.example", Published),
        ("spf-dup.example", Duplicate),
        ("spf-bad.example", Review),
        ("spf-fresh.example", Missing),
        ("down.example.org", Unreachable),
    ] {
        let result = dns.client.inspect_spf(domain, &senders).await;
        assert_eq!(result.state, state, "{domain}");
        assert_eq!(
            result.suggestion.as_deref(),
            (state == Missing).then_some("v=spf1 ip4:192.0.2.1 ip6:2001:db8::1 -all")
        );
        if state == Published {
            assert_eq!(result.values, ["V=SPF1 include:relay.example -all"]);
        }
        if state == Missing {
            assert!(result.values.is_empty());
        }
    }
    assert!(
        dns.client
            .inspect_spf("spf-fresh.example", &[])
            .await
            .suggestion
            .is_none()
    );
}

#[tokio::test]
async fn local_routing_failures_preserve_dsn_status_without_an_smtp_reply() {
    let dns = authoritative_dns().await;
    let routes = Routes::new("first.example.org".into(), Route::Direct).unwrap();
    routes.dns.set(dns.client.clone()).ok().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let (admin, account) = crate::tests::account(&core, "source.test", "sender");
    let session = core
        .login("sender@source.test", crate::tests::PASSWORD)
        .unwrap();
    let inbox = core
        .mailboxes(&session, account)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Inbox")
        .unwrap()
        .id;
    for (domain, status) in [
        ("null.example.org", Some("5.1.10")),
        ("missing.example.org", Some("5.1.2")),
        ("target.example.org", Some("5.4.6")),
        ("down.example.org", None),
    ] {
        let recipient = format!("user@{domain}");
        core.submit(
            &session,
            "sender@source.test",
            vec![recipient.clone()],
            &b"From: sender@source.test\r\n\r\nTest\r\n"[..],
        )
        .unwrap();
        let job = core.claim_delivery().unwrap().unwrap();
        let id = job.id;
        let (file, signature) = core.prepare_delivery(&job).unwrap();
        let outcome = routes.deliver(&job, file, &signature).await;
        core.finish_delivery(job, outcome).unwrap();
        let row = core.queue_entries(&admin, id - 1, 1).unwrap().remove(0);
        assert_eq!(row.last_code, None);
        assert_eq!(row.failure_status.as_deref(), status);
        let before = core.mailbox_status(&session, inbox).unwrap().messages;
        core.report_delivery_failure("source.test").unwrap();
        if let Some(status) = status {
            assert_eq!(row.state, "failed");
            let entries = core.entries(&session, inbox, 0, 10).unwrap();
            assert_eq!(entries.len(), before as usize + 1);
            let mut notice = String::new();
            core.open(&session, inbox, entries.last().unwrap().uid)
                .unwrap()
                .read_to_string(&mut notice)
                .unwrap();
            assert!(notice.contains(&format!("Final-Recipient: rfc822; {recipient}\r\n")));
            assert!(notice.contains(&format!("Status: {status}\r\n")));
            assert!(!notice.contains("Diagnostic-Code: smtp;"));
        } else {
            assert_eq!(row.state, "pending");
            assert_eq!(
                core.mailbox_status(&session, inbox).unwrap().messages,
                before
            );
        }
    }
}

#[tokio::test]
async fn direct_mx_records_greetings_and_requires_all_hosts_to_refuse_mail() {
    use tokio::io::AsyncWriteExt;
    let dns = authoritative_dns().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut routes = Routes::new("sender.example.org".into(), Route::Direct).unwrap();
    routes.mx_port = listener.local_addr().unwrap().port();
    routes.dns.set(dns.client.clone()).ok().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let (admin, account) = crate::tests::account(&core, "source.test", "sender");
    let sender = "sender@source.test";
    let session = core.login(sender, crate::tests::PASSWORD).unwrap();
    let inbox = core
        .mailboxes(&session, account)
        .unwrap()
        .into_iter()
        .find(|folder| folder.name == "Inbox")
        .unwrap()
        .id;
    let recipients = [
        "one@target.example.org",
        "two@target.example.org",
        "three@target.example.org",
        "four@target.example.org",
        "five@target.example.org",
    ];
    core.submit(
        &session,
        sender,
        recipients.iter().map(|s| s.to_string()).collect(),
        &b"From: sender@source.test\r\n\r\nhello\r\n"[..],
    )
    .unwrap();
    let peers = tokio::spawn(async move {
        for greeting in [
            Some("421 Service busy\r\n"),
            None,
            Some("421 Service busy\r\n"),
            Some("554 Service unavailable\r\n"),
            Some("521 5.2.1 Mail disabled\r\n"),
            None,
            Some("421 Service busy\r\n"),
            Some("521 5.2.1 Mail disabled\r\n"),
            Some("521 5.2.1 Mail disabled\r\n"),
            Some("521 5.2.1 Mail disabled\r\n"),
        ] {
            let (mut socket, _) = listener.accept().await.unwrap();
            if let Some(greeting) = greeting {
                socket.write_all(greeting.as_bytes()).await.unwrap();
            }
        }
    });
    for (expected, failure) in [
        (421, None),
        (554, None),
        (521, None),
        (521, None),
        (521, Some("5.2.1")),
    ] {
        let job = core.claim_delivery().unwrap().unwrap();
        let (file, sig) = core.prepare_delivery(&job).unwrap();
        let outcome =
            tokio::time::timeout(Duration::from_secs(5), routes.deliver(&job, file, &sig))
                .await
                .unwrap();
        let id = job.id;
        core.finish_delivery(job, outcome).unwrap();
        let row = core.queue_entries(&admin, id - 1, 1).unwrap().remove(0);
        assert_eq!(
            row.state,
            if failure.is_some() {
                "failed"
            } else {
                "pending"
            }
        );
        assert_eq!(row.last_code, Some(expected));
        assert_eq!(row.failure_status.as_deref(), failure);
        core.report_delivery_failure("source.test").unwrap();
        let entries = core.entries(&session, inbox, 0, 10).unwrap();
        if let Some(status) = failure {
            assert_eq!(entries.len(), 1);
            let mut notice = String::new();
            core.open(&session, inbox, entries[0].uid)
                .unwrap()
                .read_to_string(&mut notice)
                .unwrap();
            assert!(notice.contains(&format!("Final-Recipient: rfc822; {}\r\n", row.recipient)));
            assert!(notice.contains(&format!("Status: {status}\r\n")));
            assert!(notice.contains("Diagnostic-Code: smtp; 521"));
        } else {
            assert!(entries.is_empty());
        }
    }
    peers.await.unwrap();
}

#[tokio::test]
async fn silent_mx_greeting_leaves_time_for_the_next_exchange() {
    use tokio::io::AsyncWriteExt;
    let dns = authoritative_dns().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut routes = Routes::new("sender.example.org".into(), Route::Direct).unwrap();
    routes.mx_port = listener.local_addr().unwrap().port();
    routes.dns.set(dns.client.clone()).ok().unwrap();
    let delivery = tokio::spawn(async move {
        let job = DeliveryJob {
            id: 1,
            original: String::new(),
            sender: "sender@source.test".into(),
            recipient: "one@target.example.org".into(),
            attempt: 1,
            original_sender: None,
        };
        routes
            .deliver(&job, tempfile::tempfile().unwrap(), "")
            .await
    });
    let (_silent_peer, _) = listener.accept().await.unwrap();
    tokio::task::yield_now().await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(299)).await;
    tokio::task::yield_now().await;
    // A busy first exchange still has time to greet the sender.
    tokio::select! {
        biased;
        _ = listener.accept() => panic!("backup MX was tried prematurely"),
        _ = std::future::ready(()) => {}
    }
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::time::resume();
    let (mut backup, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
        .await
        .expect("backup MX must be tried after the greeting deadline")
        .unwrap();
    backup
        .write_all(b"421 4.3.2 Backup busy\r\n")
        .await
        .unwrap();
    assert!(matches!(
        delivery.await.unwrap(),
        DeliveryOutcome::TemporaryWithStatus {
            code: 421,
            subject: 3,
            detail: 2
        }
    ));
}

#[tokio::test]
async fn connected_exchange_can_finish_after_lookup_budget_expires() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let dns = authoritative_dns().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut routes = Routes::new("sender.example.org".into(), Route::Direct).unwrap();
    routes.mx_port = listener.local_addr().unwrap().port();
    routes.dns.set(dns.client.clone()).ok().unwrap();
    let task = tokio::spawn(async move {
        let job = DeliveryJob {
            id: 1,
            original: String::new(),
            sender: "a@sender.test".into(),
            recipient: "b@target.example.org".into(),
            attempt: 1,
            original_sender: None,
        };
        routes.direct_session(&job, None).await
    });
    let (stream, _) = listener.accept().await.unwrap();
    let mut peer = BufReader::new(stream);
    peer.get_mut().write_all(b"220 Ready\r\n").await.unwrap();
    for (command, seconds, reply) in [
        ("EHLO sender.example.org", 0, "250 Ready"),
        ("MAIL FROM:<a@sender.test>", 295, "250 OK"),
        ("RCPT TO:<b@target.example.org>", 295, "250 OK"),
        ("DATA", 110, "354 Proceed"),
    ] {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(2), peer.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(line.trim_end(), command);
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(seconds)).await;
        tokio::time::resume();
        peer.get_mut()
            .write_all(format!("{reply}\r\n").as_bytes())
            .await
            .unwrap();
    }
    assert!(
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap()
            .is_ok()
    );
}
