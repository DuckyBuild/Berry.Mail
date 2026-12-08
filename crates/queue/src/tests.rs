use super::*;
use rcgen::generate_simple_self_signed;
use rmail_smtp::{ListenerMode, serve};
use rmail_storage::LocalStore;
use std::{fs, io::Read, sync::Arc};
use tokio::{net::TcpListener, sync::oneshot};
use tokio_rustls::TlsConnector;

pub(super) const PASSWORD: &str = "queue-integration-test";
pub(super) fn account(
    core: &MailCore<LocalStore>,
    domain: &str,
    local: &str,
) -> (rmail_core::SessionToken, i64) {
    core.bootstrap("root", PASSWORD).unwrap();
    let admin = core.login("root", PASSWORD).unwrap();
    let domain = core.create_domain(&admin, domain, 0).unwrap();
    let id = core
        .create_account(&admin, domain, local, PASSWORD, 0)
        .unwrap();
    core.create_alias(&admin, domain, "alias", id).unwrap();
    (admin, id)
}
pub(super) fn provision_dkim(
    core: &MailCore<LocalStore>,
    admin: &rmail_core::SessionToken,
    hostname: &str,
) -> PublishedKey {
    let source_domain = core.managed_domains(admin, 0, 1).unwrap().items[0].id;
    let plan = core
        .set_dns_settings(
            admin,
            source_domain,
            rmail_core::DnsSettings {
                hostname: hostname.into(),
                ipv4: None,
                ipv6: None,
                ipv6_confirmed: false,
            },
        )
        .unwrap();
    let key_record = plan
        .records
        .iter()
        .find(|record| record.value.starts_with("v=DKIM1"))
        .unwrap();
    PublishedKey::new(key_record)
}
fn relay_identity(directory: &std::path::Path) -> (rmail_tls::Certificate, TlsConnector) {
    let identity = generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let chain = directory.join("cert.pem");
    let key = directory.join("key.pem");
    fs::write(&chain, identity.cert.pem()).unwrap();
    fs::write(&key, identity.signing_key.serialize_pem()).unwrap();
    let identity_config = rmail_tls::Certificate::load(&chain, &key).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(identity.cert.der().clone()).unwrap();
    let connector = TlsConnector::from(Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ));
    (identity_config, connector)
}

async fn inbound_test_relay(
    core: &MailCore<LocalStore>,
    hostname: &'static str,
    peer: &'static str,
    certificate: rmail_tls::Certificate,
    connector: TlsConnector,
) -> (
    Relay,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel();
    let receiver = tokio::spawn(serve(
        listener,
        core.clone(),
        hostname.into(),
        ListenerMode::Inbound(Some(certificate)),
        async {
            let _ = stopped.await;
        },
    ));
    let relay = Relay(
        SmtpClientBuilder::new_with_tls_connector("localhost".to_owned(), port, connector)
            .implicit_tls(false)
            .helo_host(peer)
            .timeout(Duration::from_secs(5)),
    );
    (relay, stop, receiver)
}

#[tokio::test]
async fn relay_size_limit_includes_signature_before_sending_envelope() {
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    account(&core, "target.test", "existing");
    let (cert, connector) = relay_identity(dir.path());
    let (relay, stop, receiver) =
        inbound_test_relay(&core, "mx.target.test", "source.test", cert, connector).await;
    let signature = "DKIM-Signature: test\r\n";
    let (probe, limit) = relay.connect().await.unwrap();
    probe.quit().await.unwrap();
    let limit = limit.unwrap() as u64;
    let job = DeliveryJob {
        id: 1,
        original: String::new(),
        sender: "sender@source.test".into(),
        recipient: "absent@target.test".into(),
        attempt: 1,
        original_sender: None,
    };
    for extra in [0, 1] {
        let mut file = tempfile::tempfile().unwrap();
        let prefix = b"Return-Path: <sender@source.test>\r\n";
        std::io::Write::write_all(&mut file, prefix).unwrap();
        file.set_len(prefix.len() as u64 + limit - signature.len() as u64 + extra)
            .unwrap();
        let outcome = relay.deliver(&job, file, signature).await;
        if extra == 0 {
            // The relay accepted MAIL at its exact limit and proceeded to RCPT.
            assert!(matches!(
                outcome,
                DeliveryOutcome::PermanentWithStatus {
                    code: Some(550),
                    subject: 1,
                    detail: 1
                }
            ));
        } else {
            assert!(matches!(
                outcome,
                DeliveryOutcome::PermanentWithStatus {
                    code: None,
                    subject: 3,
                    detail: 4
                }
            ));
        }
    }
    stop.send(()).unwrap();
    receiver.await.unwrap().unwrap();
}

async fn deliver_next(core: &MailCore<LocalStore>, relay: &Relay) {
    let job = core.claim_delivery().unwrap().unwrap();
    let (original, header) = core.prepare_delivery(&job).unwrap();
    let outcome = relay.deliver(&job, original, &header).await;
    assert!(matches!(outcome, DeliveryOutcome::Delivered(250)));
    core.finish_delivery(job, outcome).unwrap();
}

fn confirmation_code(
    core: &MailCore<LocalStore>,
    owner: &rmail_core::SessionToken,
    inbox: i64,
    uid: u32,
) -> String {
    let mut message = String::new();
    core.open(owner, inbox, uid)
        .unwrap()
        .read_to_string(&mut message)
        .unwrap();
    message
        .lines()
        .find(|line| line.len() == 64 && line.bytes().all(|c| c.is_ascii_hexdigit()))
        .unwrap()
        .into()
}

#[tokio::test]
async fn restored_queue_resumes_only_unfinished_recipients_with_the_original_signing_key() {
    let work = tempfile::tempdir().unwrap();
    let live = work.path().join("live");
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    let source = MailCore::new(LocalStore::start(&live).unwrap());
    let (admin, sender_id) = account(&source, "source.test", "alice");
    let published_key = provision_dkim(&source, &admin, "mail.source.test");
    let sender = source.login("alice@source.test", PASSWORD).unwrap();

    let target = MailCore::new(LocalStore::start(&work.path().join("target")).unwrap());
    let (target_admin, account_id) = account(&target, "target.test", "bob");
    let domain = target.managed_domains(&target_admin, 0, 1).unwrap().items[0].id;
    let second_id = target
        .create_account(&target_admin, domain, "carol", PASSWORD, 0)
        .unwrap();
    let second = target.login("carol@target.test", PASSWORD).unwrap();
    let second_inbox = target.mailboxes(&second, second_id).unwrap()[0].id;
    let reader = target.login("bob@target.test", PASSWORD).unwrap();
    let inbox = target.mailboxes(&reader, account_id).unwrap()[0].id;
    let (identity, connector) = relay_identity(work.path());
    let (relay, stop, receiver) =
        inbound_test_relay(&target, "target.test", "source.test", identity, connector).await;

    let raw = b"From: alice@source.test\r\nSubject: migrate\r\n\r\nMigration body\r\n";
    source
        .submit(
            &sender,
            "alice@source.test",
            vec!["missing@target.test".into()],
            &raw[..],
        )
        .unwrap();
    let rejected = source.claim_delivery().unwrap().unwrap();
    let rejected_id = rejected.id;
    let (file, signature) = source.prepare_delivery(&rejected).unwrap();
    let outcome = relay.deliver(&rejected, file, &signature).await;
    assert!(matches!(
        outcome,
        DeliveryOutcome::PermanentWithStatus {
            code: Some(550),
            ..
        }
    ));
    source.finish_delivery(rejected, outcome).unwrap();
    source
        .submit(
            &sender,
            "alice@source.test",
            vec!["bob@target.test".into(), "carol@target.test".into()],
            &raw[..],
        )
        .unwrap();
    deliver_next(&source, &relay).await;
    let interrupted = source.claim_delivery().unwrap().unwrap();
    let before = target.entries(&reader, inbox, 0, 10).unwrap().len()
        + target.entries(&second, second_inbox, 0, 10).unwrap().len();
    assert_eq!(before, 1);
    // Capture an online snapshot after the second claim and before its SMTP transaction.
    rmail_storage::backup(&live, &snapshot).unwrap();
    drop(source);
    rmail_storage::restore(&snapshot, &restored).unwrap();
    let recovered = MailCore::new(LocalStore::start(&restored).unwrap());
    assert!(matches!(
        recovered.queue_entries(&admin, 0, 10),
        Err(Error::Authentication)
    ));
    let admin = recovered.login("root", PASSWORD).unwrap();
    let rows = recovered.queue_entries(&admin, 0, 10).unwrap();
    assert_eq!(rows.len(), 3);
    for row in rows {
        assert_eq!(
            row.state,
            if row.id == rejected_id {
                "failed"
            } else if row.id == interrupted.id {
                "pending"
            } else {
                "delivered"
            }
        );
    }
    deliver_next(&recovered, &relay).await;
    drop(recovered);
    let restarted = MailCore::new(LocalStore::start(&restored).unwrap());
    assert!(restarted.claim_delivery().unwrap().is_none());
    let rows = restarted.queue_entries(&admin, 0, 10).unwrap();
    for row in rows {
        if row.id == rejected_id {
            assert_eq!((row.state.as_str(), row.attempts), ("failed", 1));
            continue;
        }
        assert_eq!(row.state, "delivered");
        assert_eq!(row.attempts, if row.id == interrupted.id { 2 } else { 1 });
    }
    for _ in 0..2 {
        restarted
            .report_delivery_failure("mail.source.test")
            .unwrap();
    }
    let sender = restarted.login("alice@source.test", PASSWORD).unwrap();
    let inbox_id = restarted.mailboxes(&sender, sender_id).unwrap()[0].id;
    let notices = restarted.entries(&sender, inbox_id, 0, 10).unwrap();
    assert_eq!(notices.len(), 1);
    let mut notice = String::new();
    restarted
        .open(&sender, inbox_id, notices[0].uid)
        .unwrap()
        .read_to_string(&mut notice)
        .unwrap();
    assert!(notice.contains("Final-Recipient: rfc822; missing@target.test"));
    for (owner, mailbox) in [(&reader, inbox), (&second, second_inbox)] {
        let messages = target.entries(owner, mailbox, 0, 10).unwrap();
        assert_eq!(messages.len(), 1);
        let mut raw = String::new();
        target
            .open(owner, mailbox, messages[0].uid)
            .unwrap()
            .read_to_string(&mut raw)
            .unwrap();
        assert!(raw.ends_with("Migration body\r\n"));
        assert!(verifies(&raw, &published_key).await);
    }
    stop.send(()).unwrap();
    receiver.await.unwrap().unwrap();
}

#[tokio::test]
async fn relay_connection_test_authenticates_over_both_tls_modes_without_submitting() {
    let directory = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(directory.path()).unwrap());
    let (admin, id) = account(&core, "relay.test", "operator");
    let owner = core.login("operator@relay.test", PASSWORD).unwrap();
    let inbox = core.mailboxes(&owner, id).unwrap()[0].id;
    let (identity, connector) = relay_identity(directory.path());
    for implicit_tls in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(serve(
            listener,
            core.clone(),
            "relay.test".into(),
            ListenerMode::Submission {
                certificate: identity.clone(),
                implicit_tls,
            },
            async {
                let _ = stopped.await;
            },
        ));
        let mut routes = Routes::new("sender.test".into(), Route::Direct).unwrap();
        for (domain, password) in [("good.test", PASSWORD), ("wrong.test", "wrong-password")] {
            let builder = SmtpClientBuilder::new_with_tls_connector(
                "localhost".to_owned(),
                port,
                connector.clone(),
            )
            .implicit_tls(implicit_tls)
            .helo_host("sender.test")
            .credentials(("operator@relay.test".to_owned(), password.to_owned()));
            routes
                .set_domain(domain, Route::Relay(Relay(builder)))
                .unwrap();
        }
        assert!(routes.test_relay(None).await.is_err());
        routes.test_relay(Some("GOOD.TEST.")).await.unwrap();
        let error = routes.test_relay(Some("wrong.test")).await.unwrap_err();
        assert_eq!(error.to_string(), "Relay authentication failed (SMTP 535)");
        assert!(core.queue_entries(&admin, 0, 1).unwrap().is_empty());
        assert!(core.entries(&owner, inbox, 0, 1).unwrap().is_empty());
        stop.send(()).unwrap();
        server.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn relay_authentication_refusal_survives_restart_and_manual_retry() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("sender");
    let sender = MailCore::new(LocalStore::start(&data).unwrap());
    let (admin, _) = account(&sender, "source.test", "alice");
    provision_dkim(&sender, &admin, "mail.source.test");
    let owner = sender.login("alice@source.test", PASSWORD).unwrap();
    sender
        .submit(
            &owner,
            "alice@source.test",
            vec!["bob@target.test".into()],
            &b"From: alice@source.test\r\nSubject: retry\r\n\r\nQueued message\r\n"[..],
        )
        .unwrap();

    let target = MailCore::new(LocalStore::start(&dir.path().join("relay")).unwrap());
    let (operator, _) = account(&target, "source.test", "alice");
    let domain = target.create_domain(&operator, "target.test", 0).unwrap();
    let bob = target
        .create_account(&operator, domain, "bob", PASSWORD, 0)
        .unwrap();
    let reader = target.login("bob@target.test", PASSWORD).unwrap();
    let inbox = target.mailboxes(&reader, bob).unwrap()[0].id;
    let (certificate, connector) = relay_identity(dir.path());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel();
    let receiver = tokio::spawn(serve(
        listener,
        target.clone(),
        "relay.test".into(),
        ListenerMode::Submission {
            certificate,
            implicit_tls: true,
        },
        async {
            let _ = stopped.await;
        },
    ));
    let relay = |password: &str| {
        Relay(
            SmtpClientBuilder::new_with_tls_connector(
                "localhost".to_owned(),
                port,
                connector.clone(),
            )
            .implicit_tls(true)
            .helo_host("mail.source.test")
            .credentials(("alice@source.test".to_owned(), password.to_owned())),
        )
    };

    let job = sender.claim_delivery().unwrap().unwrap();
    let id = job.id;
    let (file, header) = sender.prepare_delivery(&job).unwrap();
    let outcome = relay("wrong-password").deliver(&job, file, &header).await;
    sender.finish_delivery(job, outcome).unwrap();
    drop(sender);

    let sender = MailCore::new(LocalStore::start(&data).unwrap());
    let row = sender.queue_entries(&admin, 0, 1).unwrap().remove(0);
    assert_eq!(
        (row.id, row.state.as_str(), row.last_code, row.attempts),
        (id, "pending", Some(535), 1)
    );
    assert!(row.failure_notice.is_none());
    assert!(target.entries(&reader, inbox, 0, 10).unwrap().is_empty());
    sender.retry_delivery(&admin, id).unwrap();
    deliver_next(&sender, &relay(PASSWORD)).await;
    let row = sender.queue_entries(&admin, 0, 1).unwrap().remove(0);
    assert_eq!(
        (row.id, row.state.as_str(), row.last_code, row.attempts),
        (id, "delivered", Some(250), 2)
    );
    assert_eq!(target.entries(&reader, inbox, 0, 10).unwrap().len(), 1);
    stop.send(()).unwrap();
    receiver.await.unwrap().unwrap();
}

#[tokio::test]
async fn relay_connection_test_bounds_silent_greetings_and_requires_starttls() {
    for silent in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay = Relay::new(
            "127.0.0.1".into(),
            listener.local_addr().unwrap().port(),
            false,
            "source.test",
            Some(("operator".into(), "private".into())),
        )
        .unwrap();
        let probe = tokio::spawn(async move { relay.test_connection().await });
        let (mut socket, _) = listener.accept().await.unwrap();
        if silent {
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(31)).await;
            assert_eq!(
                probe.await.unwrap().unwrap_err().kind(),
                io::ErrorKind::TimedOut
            );
        } else {
            socket.write_all(b"220 relay.test ready\r\n").await.unwrap();
            let mut peer = BufReader::new(socket);
            let mut command = String::new();
            peer.read_line(&mut command).await.unwrap();
            assert_eq!(command, "EHLO source.test\r\n");
            peer.get_mut()
                .write_all(b"250-relay.test\r\n250 AUTH PLAIN\r\n")
                .await
                .unwrap();
            assert_eq!(
                probe.await.unwrap().unwrap_err().to_string(),
                "Relay does not advertise STARTTLS"
            );
            command.clear();
            assert_eq!(peer.read_line(&mut command).await.unwrap(), 0);
        }
    }
}

#[tokio::test]
async fn authenticated_submission_survives_restart_and_crosses_tls_relay() {
    let source_dir = tempfile::tempdir().unwrap();
    let target_dir = tempfile::tempdir().unwrap();
    let source = MailCore::new(LocalStore::start(source_dir.path()).unwrap());
    let target = MailCore::new(LocalStore::start(target_dir.path()).unwrap());
    let (source_admin, source_account) = account(&source, "source.test", "alice");
    let cache = provision_dkim(&source, &source_admin, "mail.source.test");
    let domain = source.managed_domains(&source_admin, 0, 1).unwrap().items[0].id;
    source
        .set_quota(
            &source_admin,
            rmail_core::QuotaTarget::Domain(domain),
            None,
            Some(2),
        )
        .unwrap();
    let (_, id) = account(&target, "target.test", "bob");
    let owner = target.login("bob@target.test", PASSWORD).unwrap();
    let inbox = target.mailboxes(&owner, id).unwrap()[0].id;

    let (identity_config, connector) = relay_identity(source_dir.path());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel();
    let submission = tokio::spawn(serve(
        listener,
        source,
        "source.test".into(),
        ListenerMode::Submission {
            certificate: identity_config.clone(),
            implicit_tls: true,
        },
        async {
            let _ = stopped.await;
        },
    ));
    let builder =
        SmtpClientBuilder::new_with_tls_connector("localhost".to_string(), port, connector.clone())
            .helo_host("test.local")
            .timeout(Duration::from_secs(5));
    let mut anon = builder.connect().await.unwrap();
    assert_eq!(
        anon.cmd(b"MAIL FROM:<alice@source.test>\r\n")
            .await
            .unwrap()
            .code,
        530
    );
    assert_eq!(
        anon.cmd(b"MAIL FROM:<alice@source.test> AUTH=<>\r\n")
            .await
            .unwrap()
            .code,
        530
    );
    drop(anon);
    let mut sender = builder
        .credentials(("alice@source.test".to_string(), PASSWORD.to_string()))
        .connect()
        .await
        .unwrap();
    assert_eq!(
        sender
            .cmd(b"MAIL FROM:<unknown@source.test>\r\n")
            .await
            .unwrap()
            .code,
        553
    );
    for (command, code) in [
        (
            "MAIL FROM:<unknown@source.test> AUTH=alice@source.test",
            553,
        ),
        ("MAIL FROM:<alias@source.test> AUTH=bad+XY@example.org", 501),
        ("MAIL FROM:<alias@source.test> AUTH=<> AUTH=<>", 555),
        ("MAIL FROM:<alias@source.test> AUTH=<> SIZE=10", 250),
        ("RSET", 250),
        (
            "MAIL FROM:<alias@source.test> SIZE=100 AUTH=e+3Dmc2@example.com",
            250,
        ),
    ] {
        assert_eq!(
            sender.cmd(format!("{command}\r\n")).await.unwrap().code,
            code
        );
    }
    assert_eq!(
        sender
            .cmd(b"RCPT TO:<missing@source.test>\r\n")
            .await
            .unwrap()
            .code,
        550
    );
    sender
        .rcpt_to("bob@target.test", &Default::default())
        .await
        .unwrap();
    sender
        .rcpt_to("missing@target.test", &Default::default())
        .await
        .unwrap();
    let mut raw =
        b"From: Alice <alice@source.test>\r\nTo: Bob <bob@target.test>\r\nSubject: queue\r\nMessage-ID: <queue-thread@source.test>\r\n\r\n"
            .to_vec();
    // Cross multiple signer and SMTP buffers with whitespace, empty lines and dot stuffing.
    for _ in 0..2048 {
        raw.extend_from_slice(b".multiline body  \t\r\n\r\n");
    }
    raw.extend_from_slice(b".a line without its dot lost");
    sender.data(&raw).await.unwrap();
    sender.cmd(b"QUIT\r\n").await.unwrap();
    stop.send(()).unwrap();
    submission.await.unwrap().unwrap();

    let source = MailCore::new(LocalStore::start(source_dir.path()).unwrap());
    let before_disable = source.login("alice@source.test", PASSWORD).unwrap();
    let draft = source
        .save_draft(
            &before_disable,
            None,
            rmail_core::DraftContent {
                to: "bob@target.test".into(),
                subject: "Waiting for sending budget".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(matches!(
        source.send_draft(&before_disable, draft.id, draft.revision),
        Err(Error::SendingLimit)
    ));
    source
        .set_domain_active(&source_admin, domain, false)
        .unwrap();
    assert!(matches!(
        source.draft(&before_disable, draft.id),
        Err(Error::Authentication)
    ));
    let (relay, stop, receiver) = inbound_test_relay(
        &target,
        "target.test",
        "source.test",
        identity_config.clone(),
        connector.clone(),
    )
    .await;
    let (closing, shutdown) = watch::channel(false);
    let verification_relay = Relay(relay.0.clone());
    let mut routes = Routes::new("source.test".into(), Route::Direct).unwrap();
    routes
        .set_domain("SOURCE.TEST.", Route::Relay(relay))
        .unwrap();
    let key_file = fs::read_dir(source_dir.path().join("keys"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|p| p.extension().is_some_and(|ext| ext == "pk8"))
        .unwrap();
    let saved_key = source_dir.path().join("withheld.pk8");
    fs::rename(&key_file, &saved_key).unwrap();
    let worker = tokio::spawn(run(source.clone(), routes, shutdown));
    let deferred = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let rows = source.queue_entries(&source_admin, 0, 10).unwrap();
            if rows.len() == 2
                && rows
                    .iter()
                    .all(|row| row.attempts == 1 && row.state == "pending")
            {
                break rows;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(target.entries(&owner, inbox, 0, 10).unwrap().is_empty());
    fs::rename(saved_key, key_file).unwrap();
    let db = rusqlite::Connection::open(source_dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER hold_result BEFORE UPDATE OF state ON delivery_queue
        WHEN NEW.state='delivered' BEGIN SELECT RAISE(ABORT,'test storage failure'); END;",
    )
    .unwrap();
    for row in deferred {
        source.retry_delivery(&source_admin, row.id).unwrap();
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if !target.entries(&owner, inbox, 0, 10).unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    // The peer has accepted DATA. Allow the worker to encounter the local write failure.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        source
            .queue_entries(&source_admin, 0, 10)
            .unwrap()
            .iter()
            .any(|row| row.recipient == "bob@target.test" && row.state == "sending")
    );
    db.execute_batch("DROP TRIGGER hold_result").unwrap();
    drop(db);
    // Wait for the second recipient's negative reply to become durable as well.
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let states = source.queue_entries(&source_admin, 0, 10).unwrap();
            if states
                .iter()
                .any(|e| e.state == "delivered" && e.last_code == Some(250))
                && states
                    .iter()
                    .any(|e| e.state == "failed" && e.last_code == Some(550))
                && states
                    .iter()
                    .any(|e| e.failure_notice == Some(rmail_core::FailureNoticeStatus::Delivered))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    closing.send_replace(true);
    worker.await.unwrap().unwrap();
    drop(source);
    let source = MailCore::new(LocalStore::start(source_dir.path()).unwrap());
    source.report_delivery_failure("source.test").unwrap();
    let states = source.queue_entries(&source_admin, 0, 10).unwrap();
    let failed = states.iter().find(|entry| entry.state == "failed").unwrap();
    assert_eq!(failed.failure_status.as_deref(), Some("5.1.1"));
    assert_eq!(
        failed.failure_notice,
        Some(rmail_core::FailureNoticeStatus::Delivered)
    );
    let delivered = states
        .iter()
        .find(|entry| entry.state == "delivered")
        .unwrap();
    assert!(delivered.failure_notice.is_none());
    assert_eq!(delivered.attempts, 2);
    assert_eq!(target.entries(&owner, inbox, 0, 10).unwrap().len(), 1);
    source
        .set_domain_active(&source_admin, domain, true)
        .unwrap();
    let sender_session = source.login("alice@source.test", PASSWORD).unwrap();
    let inbox_id = source.mailboxes(&sender_session, source_account).unwrap()[0].id;
    assert_eq!(
        source.draft(&sender_session, draft.id).unwrap().revision,
        draft.revision
    );
    assert_eq!(
        source
            .quota_usage(&source_admin, rmail_core::QuotaTarget::Domain(domain))
            .unwrap()
            .sent_today,
        2
    );
    source
        .set_quota(
            &source_admin,
            rmail_core::QuotaTarget::Domain(domain),
            None,
            Some(0),
        )
        .unwrap();
    let notices = source.entries(&sender_session, inbox_id, 0, 10).unwrap();
    assert_eq!(notices.len(), 1);
    let mut dsn = String::new();
    source
        .open(&sender_session, inbox_id, notices[0].uid)
        .unwrap()
        .read_to_string(&mut dsn)
        .unwrap();
    assert!(dsn.contains(
        "In-Reply-To: <queue-thread@source.test>\r\nReferences: <queue-thread@source.test>\r\n"
    ));
    assert!(dsn.contains("The destination mailbox does not exist.\r\nLast delivery code: 550\r\n"));
    assert!(!dsn.contains(".multiline body"));
    assert_eq!(states.len(), 2);
    assert!(dsn.contains("Final-Recipient: rfc822; missing@target.test\r\n"));
    assert!(dsn.contains("Status: 5.1.1\r\nDiagnostic-Code: smtp; 550\r\n"));
    source
        .request_destination(&sender_session, "bob@target.test")
        .unwrap();
    deliver_next(&source, &verification_relay).await;
    source
        .confirm_destination(
            &sender_session,
            confirmation_code(&target, &owner, inbox, 2),
        )
        .unwrap();
    assert_eq!(
        source
            .destination(&sender_session)
            .unwrap()
            .verified
            .as_deref(),
        Some("bob@target.test")
    );
    assert!(!source.destination(&sender_session).unwrap().enabled);
    source
        .set_forward_route(&sender_session, Some("bob@target.test".into()))
        .unwrap();
    let raw = b"Return-Path: <Origin@outside.test>\r\nFrom: Origin@outside.test\r\nSubject: forwarding\r\n\r\nforwarded body\r\n";
    source
        .receive_from(
            "Origin@outside.test",
            vec!["alice@source.test".into()],
            raw.as_slice(),
        )
        .unwrap();
    let mut local = Vec::new();
    let entries = source.entries(&sender_session, inbox_id, 0, 10).unwrap();
    source
        .open(&sender_session, inbox_id, entries.last().unwrap().uid)
        .unwrap()
        .read_to_end(&mut local)
        .unwrap();
    assert_eq!(local, raw);
    let forward = source.claim_delivery().unwrap().unwrap();
    assert_eq!(forward.sender, "alice@source.test");
    let (file, header) = source.prepare_delivery(&forward).unwrap();
    let outcome = verification_relay.deliver(&forward, file, &header).await;
    assert!(matches!(outcome, DeliveryOutcome::Delivered(250)));
    source.finish_delivery(forward, outcome).unwrap();
    let mut routed = String::new();
    target
        .open(&owner, inbox, 3)
        .unwrap()
        .read_to_string(&mut routed)
        .unwrap();
    assert!(routed.contains("X-RMail-Forwarded: yes\r\n"));
    assert!(routed.contains("From: Origin@outside.test\r\n"));
    assert!(routed.ends_with("forwarded body\r\n"));
    source
        .receive_from(
            "alice@source.test",
            vec!["alice@source.test".into()],
            routed.as_bytes(),
        )
        .unwrap();
    assert!(source.claim_delivery().unwrap().is_none());
    // Confirm the reciprocal route over SMTP. Bob then mails Alice, whose route
    // returns a copy to Bob. Bob's enabled route must stop at the forwarding marker.
    let (reverse, stop_reverse, reverse_receiver) = inbound_test_relay(
        &source,
        "source.test",
        "target.test",
        identity_config,
        connector,
    )
    .await;
    target
        .request_destination(&owner, "alice@source.test")
        .unwrap();
    deliver_next(&target, &reverse).await;
    let last = source
        .entries(&sender_session, inbox_id, 0, 10)
        .unwrap()
        .pop()
        .unwrap();
    target
        .confirm_destination(
            &owner,
            confirmation_code(&source, &sender_session, inbox_id, last.uid),
        )
        .unwrap();
    target
        .set_forward_route(&owner, Some("alice@source.test".into()))
        .unwrap();
    target
        .submit(
            &owner,
            "bob@target.test",
            vec!["alice@source.test".into()],
            b"From: bob@target.test\r\nSubject: reciprocal routes\r\n\r\nround trip\r\n".as_slice(),
        )
        .unwrap();
    deliver_next(&target, &reverse).await;
    deliver_next(&source, &verification_relay).await;
    assert!(source.claim_delivery().unwrap().is_none());
    assert!(target.claim_delivery().unwrap().is_none());
    let mut returned = String::new();
    target
        .open(&owner, inbox, 4)
        .unwrap()
        .read_to_string(&mut returned)
        .unwrap();
    assert_eq!(returned.matches("X-RMail-Forwarded: yes\r\n").count(), 1);
    assert!(returned.ends_with("round trip\r\n"));
    stop_reverse.send(()).unwrap();
    reverse_receiver.await.unwrap().unwrap();
    source.set_forward_route(&sender_session, None).unwrap();
    source
        .receive_from(
            "Origin@outside.test",
            vec!["alice@source.test".into()],
            raw.as_slice(),
        )
        .unwrap();
    assert!(source.claim_delivery().unwrap().is_none());
    stop.send(()).unwrap();
    receiver.await.unwrap().unwrap();
    let mut received = String::new();
    target
        .open(&owner, inbox, 1)
        .unwrap()
        .read_to_string(&mut received)
        .unwrap();
    assert_eq!(received.matches("Return-Path:").count(), 1);
    assert_eq!(received.matches("Received:").count(), 2);
    assert!(verifies(&received, &cache).await);
    assert!(!verifies(&received.replace("a line without", "a line with"), &cache).await);
    assert!(
        !verifies(
            &received.replace("Subject: queue", "Subject: changed"),
            &cache
        )
        .await
    );
    assert!(received.ends_with("\r\n.a line without its dot lost\r\n"));
}

#[tokio::test]
async fn notice_storage_failure_does_not_stop_other_recipients() {
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let (admin, _) = account(&core, "source.test", "alice");
    let sender = core.login("alice@source.test", PASSWORD).unwrap();
    for address in ["first@target.test", "second@target.test"] {
        core.submit(
            &sender,
            "alice@source.test",
            vec![address.into()],
            &b"From: alice@source.test\r\n\r\nmessage\r\n"[..],
        )
        .unwrap();
    }
    let failed = core.claim_delivery().unwrap().unwrap();
    core.finish_delivery(failed, DeliveryOutcome::Permanent(550))
        .unwrap();
    let db = rusqlite::Connection::open(dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER hold_notice BEFORE UPDATE OF reported ON delivery_queue
        BEGIN SELECT RAISE(ABORT,'test storage failure'); END;",
    )
    .unwrap();
    // A local relay gives the remaining job a deterministic temporary failure.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = Relay::new(
        "127.0.0.1".into(),
        listener.local_addr().unwrap().port(),
        false,
        "source.test",
        None,
    )
    .unwrap();
    let peer = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.write_all(b"421 Try again later\r\n").await.unwrap();
    });
    let (stop, shutdown) = watch::channel(false);
    let routes = Routes::new("source.test".into(), Route::Relay(relay)).unwrap();
    let worker = tokio::spawn(run(core.clone(), routes, shutdown));
    tokio::time::timeout(Duration::from_secs(5), peer)
        .await
        .unwrap()
        .unwrap();
    db.execute_batch("DROP TRIGGER hold_notice").unwrap();
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let rows = core.queue_entries(&admin, 0, 2).unwrap();
            if rows
                .iter()
                .any(|row| row.failure_notice == Some(rmail_core::FailureNoticeStatus::Delivered))
                && rows
                    .iter()
                    .any(|row| row.state == "pending" && row.last_code == Some(421))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    stop.send_replace(true);
    worker.await.unwrap().unwrap();
}

// Resolve only the key emitted by the DNS wizard for this private test domain.
pub(super) struct PublishedKey(std::collections::HashMap<Box<str>, mail_auth::Txt>);
impl PublishedKey {
    fn new(record: &rmail_core::DnsRecord) -> Self {
        use mail_auth::common::{parse::TxtRecordParser, verify::DomainKey};
        Self(
            [(
                record.fqdn.clone().into_boxed_str(),
                DomainKey::parse(record.value.as_bytes()).unwrap().into(),
            )]
            .into(),
        )
    }
}
impl mail_auth::ResolverCache<Box<str>, mail_auth::Txt> for PublishedKey {
    fn get<Q>(&self, key: &Q) -> Option<mail_auth::Txt>
    where
        Box<str>: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        Some(self.0.get(key).expect("Unexpected DKIM DNS query").clone())
    }
    fn remove<Q>(&self, _: &Q) -> Option<mail_auth::Txt>
    where
        Box<str>: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        unreachable!()
    }
    fn insert(&self, _: Box<str>, _: mail_auth::Txt, _: std::time::Instant) {
        unreachable!()
    }
}
pub(super) async fn verifies(raw: &str, cache: &PublishedKey) -> bool {
    use mail_auth::{AuthenticatedMessage, DkimResult, MessageAuthenticator, Parameters};
    let message = AuthenticatedMessage::parse(raw.as_bytes()).unwrap();
    let results = MessageAuthenticator::new_cloudflare()
        .unwrap()
        .verify_dkim(Parameters::new(&message).with_txt_cache(cache))
        .await;
    assert_eq!(results.len(), 1);
    matches!(results[0].result(), DkimResult::Pass)
}

#[tokio::test]
async fn claim_storage_retry_recovers_and_shutdown_interrupts_the_wait() {
    let (stop, mut shutdown) = watch::channel(false);
    let mut calls = 0;
    let result = retry_storage(&mut shutdown, "claim", move || {
        calls += 1;
        match calls {
            1 => Err(Error::StorageFull),
            2 => Err(Error::Storage),
            _ => Ok(calls),
        }
    })
    .await
    .unwrap();
    assert_eq!(result, Some(3));

    let (attempted, observed) = oneshot::channel();
    let mut signal = Some(attempted);
    let task = tokio::spawn(async move {
        retry_storage(&mut shutdown, "claim", move || {
            if let Some(tx) = signal.take() {
                tx.send(()).unwrap();
            }
            Err::<(), _>(Error::StorageFull)
        })
        .await
    });
    observed.await.unwrap();
    stop.send_replace(true);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn relay_session_waits_for_a_delayed_greeting() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    for elapsed in [299, 601] {
        let relay = Relay::new(
            "127.0.0.1".into(),
            listener.local_addr().unwrap().port(),
            false,
            "source.test",
            None,
        )
        .unwrap();
        let session = tokio::spawn(async move { relay.0.connect().await });
        let (mut peer, _) = listener.accept().await.unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(elapsed)).await;
        tokio::time::resume();
        if elapsed < 600 {
            peer.write_all(b"421 Busy\r\n").await.unwrap();
            assert_eq!(
                reply_code(&session.await.unwrap().err().unwrap()),
                Some(421)
            );
        } else {
            assert!(matches!(
                session.await.unwrap(),
                Err(mail_send::Error::Timeout)
            ));
        }
    }
}

#[tokio::test]
async fn final_delivery_reply_is_available_while_the_peer_holds_quit_open() {
    for (reply, accepted) in [("250 Stored", true), ("550 5.7.1 Refused", false)] {
        let (stream, remote) = tokio::io::duplex(256);
        let client = SmtpClient {
            stream,
            timeout: Duration::from_secs(30),
        };
        let sending = tokio::spawn(send_body(
            (client, SESSIONS.acquire().await.unwrap()),
            tempfile::tempfile().unwrap(),
            "",
        ));
        let mut peer = BufReader::new(remote);
        let mut line = String::new();
        peer.read_line(&mut line).await.unwrap();
        assert_eq!(line, ".\r\n");
        peer.get_mut()
            .write_all(format!("{reply}\r\n").as_bytes())
            .await
            .unwrap();
        let outcome = tokio::time::timeout(Duration::from_secs(2), sending)
            .await
            .unwrap()
            .unwrap();
        if accepted {
            assert!(matches!(outcome, DeliveryOutcome::Delivered(250)));
        } else {
            assert!(matches!(
                outcome,
                DeliveryOutcome::PermanentWithStatus {
                    code: Some(550),
                    subject: 7,
                    detail: 1
                }
            ));
        }
        line.clear();
        peer.read_line(&mut line).await.unwrap();
        assert_eq!(line, "QUIT\r\n");
        peer.get_mut().write_all(b"221 Goodbye\r\n").await.unwrap();
        assert!(peer.fill_buf().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn invalid_stored_lines_abort_data_and_notify_the_sender_once() {
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let (admin, owner) = account(&core, "source.test", "sender");
    let session = core.login("sender@source.test", PASSWORD).unwrap();
    let inbox = core
        .mailboxes(&session, owner)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Inbox")
        .unwrap()
        .id;
    let overlong = [vec![b'x'; 999], b"\r\n".to_vec()].concat();
    for (index, bad_line) in [
        overlong.as_slice(),
        b"bare LF\n",
        b"bare\rCR\r\n",
        b"unterminated",
    ]
    .into_iter()
    .enumerate()
    {
        let mut original = b"From: sender@source.test\r\n\r\n".to_vec();
        original.extend(b"valid prefix\r\n".repeat(800));
        original.extend_from_slice(bad_line);
        core.submit(
            &session,
            "sender@source.test",
            vec!["one@target.test".into()],
            original.as_slice(),
        )
        .unwrap();
        let job = core.claim_delivery().unwrap().unwrap();
        let (file, signature) = core.prepare_delivery(&job).unwrap();
        let (stream, mut remote) = tokio::io::duplex(1024);
        let client = SmtpClient {
            stream,
            timeout: Duration::from_secs(5),
        };
        let sending = send_body(
            (client, SESSIONS.acquire().await.unwrap()),
            file,
            &signature,
        );
        let mut received = Vec::new();
        let outcome = tokio::time::timeout(Duration::from_secs(5), async {
            let (outcome, read) = tokio::join!(sending, remote.read_to_end(&mut received));
            read.unwrap();
            outcome
        })
        .await
        .unwrap();
        assert!(received.len() >= 8192 && original.starts_with(&received));
        let id = job.id;
        core.finish_delivery(job, outcome).unwrap();
        let row = core.queue_entries(&admin, id - 1, 1).unwrap().remove(0);
        assert_eq!(row.state, "failed");
        assert_eq!(row.failure_status.as_deref(), Some("5.6.0"));
        assert_eq!(row.last_code, None);
        assert!(core.claim_delivery().unwrap().is_none());
        for _ in 0..2 {
            core.report_delivery_failure("source.test").unwrap();
        }
        let entries = core.entries(&session, inbox, 0, 10).unwrap();
        assert_eq!(entries.len(), index + 1);
        let mut notice = String::new();
        core.open(&session, inbox, entries.last().unwrap().uid)
            .unwrap()
            .read_to_string(&mut notice)
            .unwrap();
        assert!(notice.contains("Status: 5.6.0\r\n"));
        assert!(!notice.contains("Diagnostic-Code: smtp;"));
    }
}

#[tokio::test]
async fn body_transfer_retries_only_after_writes_stop_progressing() {
    for stalled in [false, true] {
        let mut file = tempfile::tempfile().unwrap();
        let message = b"Line of mail.\r\n".repeat(64);
        std::io::Write::write_all(&mut file, &message).unwrap();
        std::io::Seek::rewind(&mut file).unwrap();
        let (stream, mut peer) = tokio::io::duplex(128);
        let client = SmtpClient {
            stream,
            timeout: Duration::from_secs(30),
        };
        let sending = tokio::spawn(send_body(
            (client, SESSIONS.acquire().await.unwrap()),
            file,
            "",
        ));
        let mut bytes = [0; 128];
        peer.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, message[..128]);
        tokio::time::pause();
        if stalled {
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_secs(181)).await;
            assert!(matches!(
                sending.await.unwrap(),
                DeliveryOutcome::Temporary(None)
            ));
        } else {
            let mut expected = message[128..].to_vec();
            expected.extend_from_slice(b".\r\n");
            for chunk in expected.chunks(128) {
                tokio::time::advance(Duration::from_secs(90)).await;
                let received = &mut bytes[..chunk.len()];
                peer.read_exact(received).await.unwrap();
                assert_eq!(received, chunk);
            }
            peer.write_all(b"250 Stored\r\n").await.unwrap();
            assert!(matches!(
                sending.await.unwrap(),
                DeliveryOutcome::Delivered(250)
            ));
        }
        tokio::time::resume();
    }
}

#[tokio::test]
async fn final_reply_has_its_own_ten_minute_deadline() {
    for delayed_reply in [true, false] {
        let (stream, remote) = tokio::io::duplex(128);
        let client = SmtpClient {
            stream,
            timeout: Duration::from_secs(30),
        };
        let sending = tokio::spawn(send_body(
            (client, SESSIONS.acquire().await.unwrap()),
            tempfile::tempfile().unwrap(),
            "",
        ));
        let mut peer = BufReader::new(remote);
        let mut line = String::new();
        peer.read_line(&mut line).await.unwrap();
        assert_eq!(line, ".\r\n");
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(590)).await;
        tokio::task::yield_now().await;
        assert!(!sending.is_finished());
        if delayed_reply {
            peer.get_mut().write_all(b"250 Stored\r\n").await.unwrap();
            assert!(matches!(
                sending.await.unwrap(),
                DeliveryOutcome::Delivered(250)
            ));
        } else {
            tokio::time::advance(Duration::from_secs(11)).await;
            assert!(matches!(
                sending.await.unwrap(),
                DeliveryOutcome::Temporary(None)
            ));
        }
        tokio::time::resume();
    }
}

#[tokio::test]
async fn envelope_refusal_respects_the_peers_closing_reply() {
    let job = DeliveryJob {
        id: 1,
        original: String::new(),
        sender: "sender@source.test".into(),
        recipient: "recipient@target.test".into(),
        attempt: 1,
        original_sender: None,
    };
    for closing in [false, true] {
        let (stream, remote) = tokio::io::duplex(256);
        let client = SmtpClient {
            stream,
            timeout: Duration::from_secs(2),
        };
        let peer = tokio::spawn(async move {
            let mut reader = BufReader::new(remote);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "MAIL FROM:<sender@source.test>\r\n");
            let reply = if closing {
                "421 Closing\r\n"
            } else {
                "550 5.7.1 Denied\r\n"
            };
            reader.get_mut().write_all(reply.as_bytes()).await.unwrap();
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            if closing {
                assert!(line.is_empty());
            } else {
                assert_eq!(line, "QUIT\r\n");
            }
        });
        let outcome = begin_data(client, &job, None, None, false)
            .await
            .err()
            .expect("MAIL refused");
        if closing {
            assert!(matches!(outcome, DeliveryOutcome::Temporary(Some(421))));
        } else {
            assert!(matches!(
                outcome,
                DeliveryOutcome::PermanentWithStatus {
                    code: Some(550),
                    subject: 7,
                    detail: 1
                }
            ));
        }
        tokio::time::timeout(Duration::from_secs(2), peer)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn envelope_commands_allow_slow_responses_and_expire_individually() {
    for expire_at in [None, Some(0), Some(1), Some(2)] {
        let (stream, remote) = tokio::io::duplex(256);
        let task = tokio::spawn(async move {
            let job = DeliveryJob {
                id: 1,
                original: String::new(),
                sender: "a@sender.test".into(),
                recipient: "b@target.test".into(),
                attempt: 1,
                original_sender: None,
            };
            begin_data(
                SmtpClient {
                    stream,
                    timeout: Duration::from_secs(30),
                },
                &job,
                None,
                None,
                true,
            )
            .await
        });
        let mut peer = BufReader::new(remote);
        for (i, (command, seconds, reply)) in [
            ("MAIL FROM:<a@sender.test> AUTH=<>", 300, "250 OK"),
            ("RCPT TO:<b@target.test>", 300, "250 OK"),
            ("DATA", 120, "354 Proceed"),
        ]
        .into_iter()
        .enumerate()
        {
            let mut line = String::new();
            peer.read_line(&mut line).await.unwrap();
            assert_eq!(line.trim_end(), command);
            tokio::time::advance(Duration::from_secs(seconds - 1)).await;
            tokio::task::yield_now().await;
            assert!(!task.is_finished(), "{command} timed out early");
            if expire_at == Some(i) {
                tokio::time::advance(Duration::from_secs(2)).await;
                break;
            }
            peer.get_mut()
                .write_all(format!("{reply}\r\n").as_bytes())
                .await
                .unwrap();
        }
        let result = task.await.unwrap();
        if expire_at.is_some() {
            assert!(matches!(result, Err(DeliveryOutcome::Temporary(None))));
        } else {
            assert!(result.is_ok());
        }
    }
}

#[tokio::test]
async fn slow_recipients_leave_capacity_for_other_jobs_with_a_fixed_limit() {
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let (admin, account_id) = account(&core, "source.test", "alice");
    let sender = core.login("alice@source.test", PASSWORD).unwrap();
    core.submit(
        &sender,
        "alice@source.test",
        (1..=5).map(|i| format!("user{i}@target.test")).collect(),
        &b"From: alice@source.test\r\n\r\nmessage\r\n"[..],
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay = Relay::new(
        "127.0.0.1".into(),
        listener.local_addr().unwrap().port(),
        false,
        "source.test",
        None,
    )
    .unwrap();
    let routes = Routes::new("source.test".into(), Route::Relay(relay)).unwrap();
    let (stop, shutdown) = watch::channel(false);
    let worker = tokio::spawn(run(core.clone(), routes, shutdown));
    let mut peers = Vec::new();
    for _ in 0..4 {
        peers.push(
            tokio::time::timeout(Duration::from_secs(3), listener.accept())
                .await
                .unwrap()
                .unwrap()
                .0,
        );
    }
    let rows = core.queue_entries(&admin, 0, 10).unwrap();
    assert_eq!(rows.iter().filter(|row| row.state == "sending").count(), 4);
    assert_eq!(rows.iter().filter(|row| row.attempts == 0).count(), 1);
    // The retry window of another pending recipient ends while all four peers are silent.
    core.submit(
        &sender,
        "alice@source.test",
        vec!["expired@target.test".into()],
        &b"From: alice@source.test\r\n\r\nexpired\r\n"[..],
    )
    .unwrap();
    let db = rusqlite::Connection::open(dir.path().join("database/mailserver.db")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE delivery_queue SET expires=0 WHERE recipient='expired@target.test'",
            []
        )
        .unwrap(),
        1
    );
    let inbox = core
        .mailboxes(&sender, account_id)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Inbox")
        .unwrap();
    tokio::time::timeout(Duration::from_secs(4), async {
        while core.mailbox_status(&sender, inbox.id).unwrap().messages == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("expiry notice while all delivery slots are occupied");
    let expired = core
        .queue_entries(&admin, 0, 10)
        .unwrap()
        .into_iter()
        .find(|row| row.recipient == "expired@target.test")
        .unwrap();
    assert_eq!(expired.attempts, 0);
    assert_eq!(expired.failure_status.as_deref(), Some("5.4.7"));
    assert_eq!(
        expired.failure_notice,
        Some(rmail_core::FailureNoticeStatus::Delivered)
    );
    peers[0].write_all(b"421 Busy\r\n").await.unwrap();
    peers.push(
        tokio::time::timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap()
            .0,
    );
    // Leave the peers connected so shutdown must interrupt the pending greetings.
    stop.send_replace(true);
    tokio::time::timeout(Duration::from_secs(8), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let rows = core.queue_entries(&admin, 0, 10).unwrap();
    assert!(
        rows.iter()
            .filter(|row| row.recipient != "expired@target.test")
            .all(|row| row.state == "pending" && row.attempts == 1)
    );
    assert_eq!(
        rows.iter().filter(|row| row.last_code == Some(421)).count(),
        1
    );
}
