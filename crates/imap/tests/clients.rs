use rmail_core::MailCore;
use rmail_storage::LocalStore;
use std::{fs, process::Command};
use tokio::{net::TcpListener, sync::watch};

#[tokio::test]
async fn python_mail_clients_exchange_messages() {
    run_client(Client::Python).await;
}

#[tokio::test]
#[ignore = "requires a Thunderbird executable"]
async fn thunderbird_submits_and_syncs_over_tls() {
    run_client(Client::ThunderbirdImplicit).await;
}

#[tokio::test]
#[ignore = "requires a Thunderbird executable"]
async fn thunderbird_submits_and_syncs_over_starttls() {
    run_client(Client::ThunderbirdStartTls).await;
}

#[derive(Clone, Copy)]
enum Client {
    Python,
    ThunderbirdImplicit,
    ThunderbirdStartTls,
}

async fn run_client(client: Client) {
    // Each isolated server uses the process-wide password verification budget.
    static CLIENT_RUN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _run = CLIENT_RUN.lock().await;
    let dir = tempfile::tempdir().unwrap();
    use rcgen::{
        BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    };
    let ca_key = KeyPair::generate().unwrap();
    let mut ca = CertificateParams::default();
    ca.distinguished_name
        .push(DnType::CommonName, "Blueberry Mail test CA");
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca.key_usages.push(KeyUsagePurpose::KeyCertSign);
    let trust = dir.path().join("ca.pem");
    fs::write(&trust, ca.self_signed(&ca_key).unwrap().pem()).unwrap();
    let leaf_key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(vec!["localhost".into()])
        .unwrap()
        .signed_by(&leaf_key, &Issuer::new(ca, ca_key))
        .unwrap();
    let chain = dir.path().join("cert.pem");
    let key = dir.path().join("key.pem");
    fs::write(&chain, leaf.pem()).unwrap();
    fs::write(&key, leaf_key.serialize_pem()).unwrap();
    let certificate = rmail_tls::Certificate::load(&chain, &key).unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    let password = "test-password";
    core.bootstrap("root", password).unwrap();
    let admin = core.login("root", password).unwrap();
    let domain = core.create_domain(&admin, "example.org", 0).unwrap();
    core.create_account(&admin, domain, "one", password, 64 * 1024 * 1024)
        .unwrap();
    if !matches!(client, Client::Python) {
        let owner = core.login("one@example.org", password).unwrap();
        let account = core.own_account(&owner).unwrap();
        let folder = "받은 자료 & 기록";
        core.create_folder(&owner, account, folder).unwrap();
        core.set_subscription(&owner, folder, true).unwrap();
    }
    let other_domain = core.create_domain(&admin, "example.net", 0).unwrap();
    core.create_account(&admin, other_domain, "one", password, 0)
        .unwrap();
    if matches!(client, Client::Python) {
        let shared = core.create_domain(&admin, "shared.test", 4096).unwrap();
        core.create_account(&admin, shared, "reader", password, 3072)
            .unwrap();
        core.create_account(&admin, shared, "writer", password, 0)
            .unwrap();
    }
    let (stop, closing) = watch::channel(false);
    let mut tasks = Vec::new();
    let mut ports = Vec::new();
    for mode in 0..3 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        ports.push(listener.local_addr().unwrap().port().to_string());
        let mut signal = closing.clone();
        let shutdown = async move {
            let _ = signal.changed().await;
        };
        tasks.push(if mode == 0 {
            tokio::spawn(rmail_smtp::serve(
                listener,
                core.clone(),
                "localhost".into(),
                match client {
                    Client::Python => rmail_smtp::ListenerMode::Inbound(None),
                    _ => rmail_smtp::ListenerMode::Submission {
                        certificate: certificate.clone(),
                        implicit_tls: matches!(client, Client::ThunderbirdImplicit),
                    },
                },
                shutdown,
            ))
        } else {
            tokio::spawn(rmail_imap::serve(
                listener,
                core.clone(),
                certificate.clone(),
                mode == 2,
                shutdown,
            ))
        });
    }
    let result = tokio::task::spawn_blocking(move || {
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut command = Command::new(python);
        let script = match client {
            Client::Python => "clients.py",
            _ => "thunderbird.py",
        };
        command
            .arg(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests")
                    .join(script),
            )
            .args(ports)
            .arg(&trust);
        if matches!(client, Client::Python) {
            command.arg(trust.parent().unwrap().join("database/mailserver.db"));
        }
        if matches!(client, Client::ThunderbirdStartTls) {
            command.arg("--starttls");
        }
        command
            .output()
            .expect("Python 3 is required for protocol tests")
    })
    .await
    .unwrap();
    stop.send_replace(true);
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
