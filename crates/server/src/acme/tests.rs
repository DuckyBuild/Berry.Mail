use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn serves_only_the_current_http_challenge() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(http::serve(
        listener,
        watch::channel(vec![
            http::Challenge::new("mail.example.org", "abc", "abc.thumbprint"),
            http::Challenge::new("imap.example.org", "xyz", "xyz.thumbprint"),
        ])
        .1,
    ));
    for (method, host, path, expected) in [
        (
            "GET",
            "mail.example.org",
            "/.well-known/acme-challenge/abc",
            200,
        ),
        (
            "GET",
            "MAIL.EXAMPLE.ORG:80",
            "/.well-known/acme-challenge/abc",
            200,
        ),
        (
            "GET",
            "other.example.org",
            "/.well-known/acme-challenge/abc",
            404,
        ),
        (
            "GET",
            "mail.example.org",
            "/.well-known/acme-challenge/old",
            404,
        ),
        (
            "GET",
            "imap.example.org",
            "/.well-known/acme-challenge/abc",
            404,
        ),
        ("GET", "mail.example.org", "/api/session", 404),
        (
            "POST",
            "mail.example.org",
            "/.well-known/acme-challenge/abc",
            404,
        ),
    ] {
        let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
        socket
            .write_all(format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with(&format!("HTTP/1.1 {expected}")));
        assert_eq!(response.ends_with("abc.thumbprint"), expected == 200);
    }
    task.abort();
}

#[test]
fn renews_after_two_thirds_of_the_certificate_lifetime() {
    let validity = CertificateValidity {
        not_before: 100,
        expires_at: 400,
        status: rmail_tls::ValidityStatus::Current,
    };
    assert_eq!(until_renewal(&validity, 100).as_secs(), 200);
    assert_eq!(until_renewal(&validity, 299).as_secs(), 1);
    assert!(until_renewal(&validity, 300).is_zero());
    assert!(until_renewal(&validity, 500).is_zero());
}

fn assert_served_identity(active: &Certificate, host: &'static str, prior: &rcgen::Certificate) {
    // Perform a verified handshake through the active certificate resolver.
    let mut roots = rustls::RootCertStore::empty();
    roots.add(prior.der().clone()).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(
        active.server_config().crypto_provider().clone(),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let mut client =
        rustls::ClientConnection::new(std::sync::Arc::new(config), host.try_into().unwrap())
            .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = listener.local_addr().unwrap();
    std::thread::scope(|scope| {
        let connection = scope.spawn(|| {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            active.accept(socket).unwrap()
        });
        let mut socket = std::net::TcpStream::connect(endpoint).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client.complete_io(&mut socket).unwrap();
        assert_eq!(client.peer_certificates().unwrap()[0], *prior.der());
        connection.join().unwrap();
    });
}

#[tokio::test]
#[ignore = "run with tests/acme_pebble.py and a local Pebble CA"]
async fn pebble_issues_restarts_and_renews() {
    let data = tempfile::tempdir().unwrap();
    for sub in ["keys", "certificates", "temporary"] {
        fs::create_dir(data.path().join(sub)).unwrap();
    }
    let host = "mail.rmail.test";
    let manager = || {
        let mut manager = Manager::new(
            data.path(),
            host,
            &[
                "imap.rmail.test".into(),
                "MAIL.RMAIL.TEST".into(),
                "smtp.rmail.test".into(),
            ],
            match std::env::var_os("RMAIL_TEST_DNS_HOOK") {
                Some(path) => Validation::Dns(path.into()),
                None => {
                    Validation::Http(std::env::var("RMAIL_TEST_HTTP01").unwrap().parse().unwrap())
                }
            },
            true,
        )
        .unwrap();
        manager.directory = std::env::var("RMAIL_TEST_ACME_DIRECTORY").unwrap();
        manager.root = Some(std::env::var_os("RMAIL_TEST_ACME_ROOT").unwrap().into());
        manager
    };
    if std::env::var_os("RMAIL_TEST_DNS_HOOK").is_none() {
        let issuer = manager();
        let Responder::Http(address) = issuer.responder else {
            unreachable!()
        };
        let mut clients = rmail_web::ClientListeners::default();
        let _enrollment = enrollment::Enrollment::open(data.path(), &mut clients).unwrap();
        clients.enroll_certificate.unwrap()(issuer.hostnames.clone(), address, true).unwrap();
        let request = enrollment::saved(data.path()).unwrap().unwrap();
        let identity = rmail_tls::LocalIdentity::load(&data.path().join("certificates"))
            .unwrap()
            .certificate;
        assert!(!identity.inspect_hostname(host).unwrap().1);
        let (status, mut visible) = watch::channel(None);
        let (stop, shutdown) = watch::channel(false);
        let live = identity.clone();
        let task = tokio::spawn(async move {
            enrollment::activate(issuer, request, &live, &status, shutdown).await
        });
        visible.changed().await.unwrap();
        let (_, mut state) = visible.borrow().clone().unwrap();
        tokio::time::timeout(
            Duration::from_secs(90),
            state.wait_for(|state| matches!(state, RenewalState::Scheduled { .. })),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(identity.inspect_hostname(host).unwrap().1);
        assert!(
            enrollment::active(data.path())
                .unwrap()
                .unwrap()
                .inspect_hostname(host)
                .unwrap()
                .1
        );
        stop.send_replace(true);
        task.await.unwrap().unwrap();
    }
    let mut single = manager();
    single.hostnames = vec![host.to_owned()];
    let first_single = single.initial().await.unwrap();
    assert_eq!(first_single.dns_names().unwrap(), vec![host]);
    let first = manager();
    let identity = first.initial().await.unwrap();
    assert!(identity.inspect_hostname(host).unwrap().1);
    assert_eq!(identity.dns_names().unwrap(), first.hostnames);
    let account = fs::read(&first.account_file).unwrap();
    let previous = fs::read(&first.identity).unwrap();
    let second = manager();
    second.initial().await.unwrap();
    assert_eq!(fs::read(&second.identity).unwrap(), previous);

    // Simulate a process running with a certificate already in its renewal window.
    let mut params = rcgen::CertificateParams::new(first.hostnames.clone()).unwrap();
    let now = std::time::SystemTime::now();
    params.not_before = (now - Duration::from_secs(7 * 86400)).into();
    params.not_after = (now + Duration::from_secs(86400)).into();
    let key = rcgen::KeyPair::generate().unwrap();
    let file = data.path().join("old.pem");
    let prior = params.self_signed(&key).unwrap();
    fs::write(&file, prior.pem() + &key.serialize_pem()).unwrap();
    let prior_identity = fs::read(&file).unwrap();
    fs::write(&first.identity, &prior_identity).unwrap();
    let active = Certificate::load(&file, &file).unwrap();
    let previous_expiry = active.validity().unwrap().expires_at;
    let (stop, receiver) = watch::channel(false);
    let (status, mut feed) = watch::channel(RenewalState::Scheduled { at: 0 });
    // Model an unavailable account credential and recover it during the retry interval.
    fs::write(&first.account_file, b"{}").unwrap();
    let worker = tokio::spawn(second.renew(active.clone(), status, receiver));
    tokio::time::timeout(
        Duration::from_secs(15),
        feed.wait_for(|s| matches!(s, RenewalState::Retry { .. })),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(fs::read(&first.identity).unwrap(), prior_identity);
    assert_served_identity(&active, host, &prior);
    fs::write(&first.account_file, &account).unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(3601)).await;
    tokio::time::resume();
    tokio::time::timeout(
        Duration::from_secs(10),
        feed.wait_for(|state| *state == RenewalState::Renewing),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::timeout(Duration::from_secs(90), async {
        while active.validity().unwrap().expires_at == previous_expiry {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    stop.send_replace(true);
    worker.await.unwrap().unwrap();
    assert!(active.inspect_hostname(host).unwrap().1);
    assert_eq!(active.dns_names().unwrap(), first.hostnames);
    let renewed = fs::read(&first.identity).unwrap();
    assert_ne!(renewed, previous);
    assert_ne!(renewed, prior_identity);
    let mut denied = manager();
    denied.hostnames.push("blocked-domain.example".into());
    let due = Certificate::load(&file, &file).unwrap();
    let (shutdown, cancellation) = watch::channel(false);
    let (status, mut feed) = watch::channel(RenewalState::Renewing);
    let failed = tokio::spawn(denied.renew(due, status, cancellation));
    let retry = *tokio::time::timeout(
        Duration::from_secs(15),
        feed.wait_for(|s| matches!(s, RenewalState::Retry { .. })),
    )
    .await
    .unwrap()
    .unwrap();
    let RenewalState::Retry { at } = retry else {
        unreachable!()
    };
    assert!((3590..=3600).contains(&(at - now_seconds())));
    shutdown.send_replace(true);
    failed.await.unwrap().unwrap();
    assert_eq!(fs::read(&first.identity).unwrap(), renewed);
    assert_eq!(fs::read(&first.account_file).unwrap(), account);
    // The loopback runner starts the real binary with the issued identity.
    if let Some(store) = std::env::var_os("RMAIL_TEST_ISSUED_STORE") {
        let certificates = Path::new(&store).join("certificates");
        fs::create_dir_all(&certificates).unwrap();
        fs::copy(&first.identity, certificates.join("acme-staging.pem")).unwrap();
    }
    let reduced = single.initial().await.unwrap();
    assert_eq!(reduced.dns_names().unwrap(), vec![host]);
    assert_eq!(fs::read(&first.account_file).unwrap(), account);
}

#[test]
fn managed_identity_requires_consent_and_an_explicit_dns_name() {
    use clap::Parser;
    let args = [
        "mailserver",
        "run",
        "--acme-http-listen",
        "127.0.0.1:8080",
        "--imaps-listen",
        "127.0.0.1:1993",
    ];
    assert!(crate::Cli::try_parse_from(args).is_err());
    let parse = |extra: &[&str]| {
        crate::Cli::try_parse_from(args.iter().copied().chain(extra.iter().copied()))
    };
    assert!(parse(&["--acme-agree-tos", "--acme-staging"]).is_ok());
    assert!(parse(&["--acme-agree-tos", "--local-tls"]).is_err());
    let addr = "127.0.0.1:8080".parse().unwrap();
    for host in ["localhost", "127.0.0.1", "::1", "*.example.org"] {
        assert!(Manager::new(Path::new("."), host, &[], Validation::Http(addr), true).is_err());
    }
}
