use rmail_core::MailCore;
use rmail_storage::LocalStore;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    time::Duration,
};
use tokio::{net::TcpListener, sync::oneshot};

struct Client(BufReader<TcpStream>);
impl Client {
    fn expect(&mut self, code: &str) {
        loop {
            let mut response = String::new();
            self.0.read_line(&mut response).unwrap();
            assert!(
                response.starts_with(code),
                "Expected {code}, received {response:?}"
            );
            if response.as_bytes()[3] != b'-' {
                break;
            }
        }
    }
    fn group(&mut self, commands: &str, replies: &[&str]) {
        self.0.get_mut().write_all(commands.as_bytes()).unwrap();
        for code in replies {
            self.expect(code);
        }
    }
    fn send(&mut self, line: &str, code: &str) {
        write!(self.0.get_mut(), "{line}\r\n").unwrap();
        self.expect(code);
    }
}
#[tokio::test]
async fn deliver_over_tcp_then_reopen_mailboxes() {
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let password = "test-password";
    core.bootstrap("root", password).unwrap();
    let root = core.login("root", password).unwrap();
    let domain = core.create_domain(&root, "example.org", 0).unwrap();
    let mut owners = Vec::new();
    for (local, quota) in [("one", 0), ("two", 0), ("tiny", 10), ("boundary", 0)] {
        let account = core
            .create_account(&root, domain, local, password, quota)
            .unwrap();
        let user = core
            .login(&format!("{local}@example.org"), password)
            .unwrap();
        if local == "one" {
            core.create_alias(&root, domain, "alias", account).unwrap();
        }
        let mailbox = core.mailboxes(&user, account).unwrap()[0].id;
        owners.push((user, mailbox));
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(rmail_smtp::serve(
        listener,
        core,
        "mail.example.org".into(),
        rmail_smtp::ListenerMode::Inbound(None),
        async {
            let _ = stopped.await;
        },
    ));
    let messages = dir.path().join("messages");
    tokio::task::spawn_blocking(move || {
        let socket = TcpStream::connect(addr).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut c = Client(BufReader::new(socket));
        c.expect("220");
        c.send("MAIL FROM:<>", "503");
        c.0.get_mut().write_all(b"EHLO client.example\r\n").unwrap();
        let mut size = None;
        loop {
            let mut line = String::new();
            c.0.read_line(&mut line).unwrap();
            assert!(line.starts_with("250"));
            if let Some(value) = line[4..].trim_end().strip_prefix("SIZE ") {
                size = Some(value.parse::<u64>().unwrap());
            }
            if line.as_bytes()[3] == b' ' { break; }
        }
        let limit = size.expect("EHLO must advertise SIZE");
        c.send("HELP", "214 Commands: EHLO HELO MAIL RCPT DATA RSET NOOP VRFY HELP QUIT");
        c.send("HELP mail", "214 MAIL FROM:<reverse-path> [SIZE=octets]");
        c.send("HELP AUTH", "504");
        c.send("HELP BDAT", "504");
        c.send("AUTH PLAIN", "538");
        c.send("UNKNOWN", "500");
        c.send("MAIL FROM:<> X-OPTION", "555");
        c.send("MAIL FROM:<> AUTH=<>", "555");
        c.send("MAIL FROM:<> SIZE=abc", "501");
        c.send("MAIL FROM:<> SIZE=99999999", "552");
        assert_eq!(limit, rmail_system::MESSAGE_LIMIT - 2048);
        c.send(&format!("MAIL FROM:<> SIZE={limit}"), "250");
        c.send("RSET", "250");
        c.send(&format!("MAIL FROM:<> SIZE={}", limit + 1), "552");
        // SIZE measures the original message. Every full body line here carries
        // an extra dot on the wire to exercise transparency at both boundaries.
        let header = b"Subject: size boundary\r\n\r\n";
        let full_line = format!("..{}\r\n", "x".repeat(997));
        let chunk = full_line.repeat(64);
        for (bytes, reply) in [(limit + 1, "552 5.3.4"), (limit, "250")] {
            c.group("MAIL FROM:<>\r\nRCPT TO:<boundary@example.org>\r\nDATA\r\n", &["250", "250", "354"]);
            c.0.get_mut().write_all(header).unwrap();
            let body_bytes = bytes as usize - header.len();
            let full_lines = body_bytes / 1000;
            for _ in 0..full_lines / 64 {
                c.0.get_mut().write_all(chunk.as_bytes()).unwrap();
            }
            c.0.get_mut().write_all(&chunk.as_bytes()[..full_lines % 64 * full_line.len()]).unwrap();
            let tail_bytes = body_bytes % 1000;
            assert!(tail_bytes >= 2);
            c.0.get_mut().write_all("x".repeat(tail_bytes - 2).as_bytes()).unwrap();
            c.group("\r\n.\r\nNOOP\r\n", &[reply, "250"]);
        }
        c.send("MAIL FROM:<> SIZE=1 SIZE=2", "555");
        for size in ["18446744073709551615", "99999999999999999999"] {
            c.send(&format!("MAIL FROM:<> SIZE={size}"), "552");
        }
        c.send("MAIL FROM:<> SIZE=000000000000000000001", "501");
        c.send("MAIL FROM:<> size=00000000000000000001", "250");
        c.send("RSET", "250");
        let padded = format!("MAIL FROM:<>{} SIZE=00000000000000000001", " ".repeat(498));
        assert_eq!(padded.len() + 2, 538);
        c.send(&format!("{padded} "), "500");
        c.send(&padded, "250");
        c.send("RSET", "250");
        c.send("HELO client.example", "250");
        c.send(&padded, "500");
        c.send("MAIL FROM:<> SIZE=1", "555");
        c.send("EHLO client.example", "250");
        c.send("MAIL FROM:<>", "250");
        c.send(r#"RCPT TO:<"a>b"@example.org> UNEXPECTED=<>"#, "555");
        c.send("HELP DATA", "214 DATA");
        c.send(r#"RCPT TO:<"one"@example.org>"#, "250");
        c.send(r#"RCPT TO:<"last,first"@example.org>"#, "550");
        c.send(r#"RCPT TO:<"last,first"@external.test>"#, "550");
        c.send("RCPT TO:<one@example.org> X-OPTION", "555");
        c.send("RCPT TO:<one@example.org>", "250");
        c.send("DATA", "354");
        let hop = "rEcEiVeD: from upstream.example\r\n";
        c.send(&format!("{}\r\nlooped message\r\n.", hop.repeat(101)), "554 5.4.6");
        // Resetting a pipelined envelope must discard both the sender and all recipients.
        for reset in ["RSET", "HELO client.example", "EHLO client.example"] {
            let pipeline = format!(
                "MAIL FROM:<discarded@example.net>\r\nRCPT TO:<tiny@example.org>\r\n{reset}\r\n\
                 RCPT TO:<one@example.org>\r\nMAIL FROM:<>\r\nDATA\r\nRSET\r\n"
            );
            c.group(&pipeline, &["250", "250", "250", "503", "250", "503", "250"]);
        }
        // Fail publication after DATA for both recipients, then retry the identical envelope and body.
        let envelope = "MAIL FROM:<>\r\nRCPT TO:<one@example.org>\r\nRCPT TO:<two@example.org>\r\nDATA\r\n";
        let retry_body = "Subject: Retry after storage recovery\r\n\r\nStored once.\r\n.\r\n";
        let offline = messages.with_file_name("offline-messages");
        std::fs::rename(&messages, &offline).unwrap();
        c.group(envelope, &["250", "250", "250", "354"]);
        c.group(retry_body, &["451 4.3.0"]);
        std::fs::rename(offline, &messages).unwrap();
        c.group(envelope, &["250", "250", "250", "354"]);
        c.group(retry_body, &["250"]);
        // Every reply corresponds to the command at the same position, even
        // when one recipient fails and another address is a duplicate alias.
        c.group(concat!(
            "MAIL FROM:<\"reply\\\"><desk\"@example.net> SIZE=8192\r\nRCPT TO:<external@example.net>\r\n",
            "RCPT TO:<one@example.org>\r\nRCPT TO:<ONE@example.org>\r\n",
            "RCPT TO:<alias@example.org>\r\nRCPT TO:<two@example.org>\r\nDATA\r\n"
        ), &["250", "550", "250", "250", "250", "250", "354"]);
        let next_transaction = format!(concat!(
            "{}X-Comment: folded\r\n Received: continuation\r\nSubject: Hello\r\n",
            "\r\nReceived: body text\r\n..dot-prefixed line\r\n.\r\n",
            "MAIL FROM:<>\r\nRCPT TO:<one@example.org>\r\nRCPT TO:<tiny@example.org>\r\nDATA\r\n"
        ), hop.repeat(100));
        c.group(&next_transaction, &["250", "250", "250", "250", "354"]);
        c.group(concat!("Subject: Cannot fit\r\n\r\nmessage\r\n.\r\n",
            "MAIL FROM:<>\r\nRCPT TO:<missing@example.org>\r\nDATA\r\n"),
            &["452", "250", "550", "503"]);
        c.group("RSET\r\nMAIL FROM:<>\r\nRCPT TO:<one@example.org>\r\nDATA\r\n",
            &["250","250","250","354"]);
        c.0.get_mut()
            .write_all(b"Subject: Interrupted\r\n\r\nPartial final line")
            .unwrap();
        c.0.get_mut().shutdown(std::net::Shutdown::Write).unwrap();
        c.expect("451 4.4.2");
        assert_eq!(c.0.read_line(&mut String::new()).unwrap(), 0);
    })
    .await
    .unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    for (index, (user, mailbox)) in owners.into_iter().enumerate() {
        let entries = core.entries(&user, mailbox, 0, 10).unwrap();
        if index == 3 {
            assert_eq!(entries.len(), 1);
            let mut raw = BufReader::new(core.open(&user, mailbox, entries[0].uid).unwrap());
            let mut line = String::new();
            loop {
                line.clear();
                assert_ne!(raw.read_line(&mut line).unwrap(), 0);
                if line == "Subject: size boundary\r\n" {
                    break;
                }
            }
            let remaining = std::io::copy(&mut raw, &mut std::io::sink()).unwrap();
            assert_eq!(
                remaining + line.len() as u64,
                rmail_system::MESSAGE_LIMIT - 2048
            );
            continue;
        }
        if index == 2 {
            assert!(entries.is_empty());
            continue;
        }
        assert_eq!(entries.len(), 2);
        let mut retried = String::new();
        core.open(&user, mailbox, entries[0].uid)
            .unwrap()
            .read_to_string(&mut retried)
            .unwrap();
        assert!(retried.ends_with("Subject: Retry after storage recovery\r\n\r\nStored once.\r\n"));
        let mut raw = String::new();
        core.open(&user, mailbox, entries[1].uid)
            .unwrap()
            .read_to_string(&mut raw)
            .unwrap();
        assert!(raw.starts_with(
            "Return-Path: <\"reply\\\"><desk\"@example.net>\r\nReceived: from client.example"
        ));
        assert!(
            raw.ends_with("Subject: Hello\r\n\r\nReceived: body text\r\n.dot-prefixed line\r\n")
        );
    }
    assert_eq!(
        std::fs::read_dir(dir.path().join("messages"))
            .unwrap()
            .count(),
        3
    );
}

#[tokio::test]
async fn exhausted_forwarding_budget_defers_the_entire_smtp_transaction() {
    use rmail_core::{DeliveryOutcome, QuotaTarget};
    let dir = tempfile::tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    core.bootstrap("root", "test-password").unwrap();
    let admin = core.login("root", "test-password").unwrap();
    let domain = core.create_domain(&admin, "example.org", 0).unwrap();
    let account = core
        .create_account(&admin, domain, "one", "test-password", 0)
        .unwrap();
    let user = core.login("one@example.org", "test-password").unwrap();
    let inbox = core.mailboxes(&user, account).unwrap()[0].id;
    let target = "destination@remote.test";
    core.request_destination(&user, target).unwrap();
    let verify = core.claim_delivery().unwrap().unwrap();
    let mut confirmation = String::new();
    core.delivery_body(&verify)
        .unwrap()
        .read_to_string(&mut confirmation)
        .unwrap();
    let code = confirmation
        .lines()
        .find(|line| line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap();
    core.finish_delivery(verify, DeliveryOutcome::Delivered(250))
        .unwrap();
    core.confirm_destination(&user, code.to_owned()).unwrap();
    core.set_forward_route(&user, Some(target.into())).unwrap();
    // The verification message used today's first delivery.
    core.set_quota(&admin, QuotaTarget::Account(account), None, Some(1))
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(rmail_smtp::serve(
        listener,
        core.clone(),
        "mail.example.org".into(),
        rmail_smtp::ListenerMode::Inbound(None),
        async {
            let _ = stopped.await;
        },
    ));
    tokio::task::spawn_blocking(move || {
        let socket = TcpStream::connect(addr).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
        let mut client = Client(BufReader::new(socket));
        client.expect("220");
        client.send("EHLO client.example", "250");
        let transaction = "MAIL FROM:<writer@outside.invalid>\r\nRCPT TO:<one@example.org>\r\nDATA\r\nSubject: Retry forwarding\r\n\r\nMessage body\r\n.\r\n";
        client.group(transaction, &["250", "250", "354", "452"]);
        assert_eq!(core.mailbox_status(&user, inbox).unwrap().messages, 0);
        assert!(core.claim_delivery().unwrap().is_none());
        core.set_quota(&admin, QuotaTarget::Account(account), None, Some(2)).unwrap();
        client.group(transaction, &["250", "250", "354", "250"]);
        assert_eq!(core.mailbox_status(&user, inbox).unwrap().messages, 1);
        let job = core.claim_delivery().unwrap().unwrap();
        assert_eq!(job.recipient, target);
        assert_eq!(job.original_sender.as_deref(), Some("writer@outside.invalid"));
        assert!(core.claim_delivery().unwrap().is_none());
        client.send("QUIT", "221");
    }).await.unwrap();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
}
