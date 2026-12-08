use rcgen::generate_simple_self_signed;
use rmail_core::MailCore;
use rmail_storage::LocalStore;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned, pki_types::ServerName};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot};

fn reply(input: &mut impl BufRead) -> String {
    let mut reply = String::new();
    loop {
        let offset = reply.len();
        assert!(input.read_line(&mut reply).unwrap() > 0);
        if reply.as_bytes()[offset + 3] != b'-' {
            return reply;
        }
    }
}
#[tokio::test]
async fn starttls_resets_greeting_and_validates_server_identity() {
    let dir = tempfile::tempdir().unwrap();
    let identity = generate_simple_self_signed(vec!["mail.example.org".into()]).unwrap();
    let chain = dir.path().join("chain.pem");
    let key = dir.path().join("key.pem");
    fs::write(&chain, identity.cert.pem()).unwrap();
    fs::write(&key, identity.signing_key.serialize_pem()).unwrap();
    let certificate = rmail_tls::Certificate::load(&chain, &key).unwrap();
    let mut trust = RootCertStore::empty();
    trust.add(identity.cert.der().clone()).unwrap();
    let config = Arc::new(
        ClientConfig::builder()
            .with_root_certificates(trust)
            .with_no_client_auth(),
    );
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(rmail_smtp::serve(
        listener,
        core,
        "mail.example.org".into(),
        rmail_smtp::ListenerMode::Inbound(Some(certificate)),
        async {
            let _ = stopped.await;
        },
    ));
    tokio::task::spawn_blocking(move || {
        let socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut plain = BufReader::new(socket);
        assert!(reply(&mut plain).starts_with("220"));
        plain
            .get_mut()
            .write_all(b"EHLO client.example\r\n")
            .unwrap();
        let greeting = reply(&mut plain);
        assert!(greeting.contains("250-STARTTLS") && greeting.contains("250-PIPELINING\r\n"));
        plain.get_mut().write_all(b"STARTTLS\r\n").unwrap();
        assert!(reply(&mut plain).starts_with("220"));
        let client =
            ClientConnection::new(config, ServerName::try_from("mail.example.org").unwrap())
                .unwrap();
        let mut secure = BufReader::new(StreamOwned::new(client, plain.into_inner()));
        secure.get_mut().write_all(b"MAIL FROM:<>\r\n").unwrap();
        assert!(reply(&mut secure).starts_with("503"));
        secure
            .get_mut()
            .write_all(b"EHLO client.example\r\n")
            .unwrap();
        let greeting = reply(&mut secure);
        assert!(greeting.starts_with("250") && !greeting.contains("STARTTLS"));
        assert!(greeting.contains("250-PIPELINING\r\n"));
        secure
            .get_mut()
            .write_all(b"MAIL FROM:<>\r\nRSET\r\nNO")
            .unwrap();
        assert!(reply(&mut secure).starts_with("250 Sender"));
        assert!(reply(&mut secure).starts_with("250 Reset"));
        secure.get_mut().write_all(b"OP\r\n").unwrap();
        assert!(reply(&mut secure).starts_with("250 OK"));
        secure.get_mut().write_all(b"QUIT\r\n").unwrap();
        assert!(reply(&mut secure).starts_with("221"));
        assert!(secure.fill_buf().unwrap().is_empty());
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
}
