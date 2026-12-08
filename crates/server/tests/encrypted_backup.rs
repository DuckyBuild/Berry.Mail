use rmail_core::MailCore;
use rmail_storage::LocalStore;
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mailserver"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn encrypted_backup_restores_original_mail_and_rejects_damaged_input() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = root.join("data");
    let core = MailCore::new(LocalStore::start(&data).unwrap());
    let password = "backup test passphrase";
    core.bootstrap("admin", password).unwrap();
    let admin = core.login("admin", password).unwrap();
    let domain = core.create_domain(&admin, "example.org", 0).unwrap();
    let account = core
        .create_account(&admin, domain, "recipient", password, 0)
        .unwrap();
    let user = core.login("recipient@example.org", password).unwrap();
    let inbox = core
        .mailboxes(&user, account)
        .unwrap()
        .into_iter()
        .find(|f| f.name == "Inbox")
        .unwrap()
        .id;
    let mut raw = b"Subject: private backup round trip\r\n\r\n".to_vec();
    raw.resize(180_000, b'm');
    core.receive_from(
        "sender@example.org",
        vec!["recipient@example.org".into()],
        raw.as_slice(),
    )
    .unwrap();
    let long_name = "a".repeat(105);
    fs::write(data.join("keys").join(&long_name), b"extra test key").unwrap();
    #[cfg(unix)]
    fs::write(data.join("keys/key:label"), b"native filename").unwrap();
    let keys = cli(root, &["backup-keygen", "recovery.key"]);
    assert!(keys.status.success());
    let recipient = String::from_utf8(keys.stdout).unwrap();
    let key = fs::read_to_string(root.join("recovery.key")).unwrap();
    assert!(key.contains("AGE-SECRET-KEY-"));
    assert!(!recipient.contains("SECRET"));
    assert!(
        !cli(root, &["backup-keygen", "recovery.key"])
            .status
            .success()
    );
    assert_eq!(key, fs::read_to_string(root.join("recovery.key")).unwrap());
    let create = [
        "--data-dir",
        "data",
        "backup",
        "copy.tar.age",
        "--recipient",
        recipient.trim(),
    ];
    let saved = cli(root, &create);
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stderr)
    );
    let bytes = fs::read(root.join("copy.tar.age")).unwrap();
    assert!(bytes.starts_with(b"age-encryption.org/v1\n"));
    assert!(!bytes.windows(128).any(|w| w == &raw[100..228]));
    assert!(!cli(root, &create).status.success());
    assert_eq!(bytes, fs::read(root.join("copy.tar.age")).unwrap());
    let verify = cli(
        root,
        &[
            "verify-backup",
            "copy.tar.age",
            "--identity",
            "recovery.key",
        ],
    );
    assert!(
        verify.status.success(),
        "{}",
        String::from_utf8_lossy(&verify.stderr)
    );
    assert!(cli(root, &["backup-keygen", "wrong.key"]).status.success());
    for (name, content, identity) in [
        ("wrong.age", bytes.clone(), "wrong.key"),
        (
            "short.age",
            bytes[..bytes.len() - 1].to_vec(),
            "recovery.key",
        ),
        (
            "changed.age",
            {
                let mut damaged = bytes.clone();
                let i = damaged.len() / 2;
                damaged[i] ^= 1;
                damaged
            },
            "recovery.key",
        ),
    ] {
        fs::write(root.join(name), content).unwrap();
        assert!(
            !cli(
                root,
                &[
                    "--data-dir",
                    "rejected",
                    "restore",
                    name,
                    "--identity",
                    identity
                ]
            )
            .status
            .success()
        );
        assert!(!root.join("rejected").exists());
    }
    let restore = [
        "--data-dir",
        "recovered",
        "restore",
        "copy.tar.age",
        "--identity",
        "recovery.key",
    ];
    assert!(cli(root, &restore).status.success());
    assert!(!cli(root, &restore).status.success());
    assert_eq!(
        fs::read(root.join("recovered/keys").join(long_name)).unwrap(),
        b"extra test key"
    );
    #[cfg(unix)]
    assert_eq!(
        fs::read(root.join("recovered/keys/key:label")).unwrap(),
        b"native filename"
    );
    let restored = MailCore::new(LocalStore::start(&root.join("recovered")).unwrap());
    assert!(restored.entries(&user, inbox, 0, 1).is_err());
    let new_user = restored.login("recipient@example.org", password).unwrap();
    let uid = restored.entries(&new_user, inbox, 0, 1).unwrap()[0].uid;
    let mut actual = Vec::new();
    restored
        .open(&new_user, inbox, uid)
        .unwrap()
        .read_to_end(&mut actual)
        .unwrap();
    assert_eq!(actual, raw);
}

#[test]
fn scoped_cli_restores_only_selected_mail_credentials_and_signing_identity() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = root.join("data");
    let core = MailCore::new(LocalStore::start(&data).unwrap());
    core.bootstrap("original-operator", "fixture-pass").unwrap();
    let admin = core.login("original-operator", "fixture-pass").unwrap();
    let domain = core.create_domain(&admin, "selected.test", 0).unwrap();
    let other = core.create_domain(&admin, "outside.test", 0).unwrap();
    for id in [domain, other] {
        core.set_dns_settings(
            &admin,
            id,
            rmail_core::DnsSettings {
                hostname: "mail.selected.test".into(),
                ipv4: None,
                ipv6: None,
                ipv6_confirmed: false,
            },
        )
        .unwrap();
    }
    let alice = core
        .create_account(&admin, domain, "alice", "fixture-pass", 0)
        .unwrap();
    core.create_account(&admin, domain, "neighbor", "fixture-pass", 0)
        .unwrap();
    core.create_account(&admin, other, "outsider", "fixture-pass", 0)
        .unwrap();
    core.create_alias(&admin, domain, "team", alice).unwrap();
    let owner = core.login("alice@selected.test", "fixture-pass").unwrap();
    let draft = core
        .save_draft(
            &owner,
            None,
            rmail_core::DraftContent {
                from: "team@selected.test".into(),
                markdown: "saved body".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let draft = core
        .attach_file(
            &owner,
            draft.id,
            draft.revision,
            "sample.bin".into(),
            vec![4, 3, 2, 1],
        )
        .unwrap();
    for (login, recipient) in [
        ("alice@selected.test", "allowed@example.net"),
        ("outsider@outside.test", "excluded@example.net"),
    ] {
        let session = core.login(login, "fixture-pass").unwrap();
        core.submit(
            &session,
            login,
            vec![recipient.into()],
            format!("From: {login}\r\nTo: {recipient}\r\nSubject: queue fixture\r\n\r\nqueued\r\n")
                .as_bytes(),
        )
        .unwrap();
    }

    let inbox = core
        .mailboxes(&owner, alice)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Inbox")
        .unwrap()
        .id;
    for (local, content) in [
        ("team@selected.test", "included mail"),
        ("neighbor@selected.test", "sibling secret"),
        ("outsider@outside.test", "unrelated secret"),
    ] {
        let bytes = format!("Subject: scoped fixture\r\n\r\n{content}\r\n");
        core.receive_from("sender@example.org", vec![local.into()], bytes.as_bytes())
            .unwrap();
    }
    let uid = core.entries(&owner, inbox, 0, 1).unwrap()[0].uid;
    core.set_flags(&owner, inbox, uid, 1).unwrap();
    fs::write(data.join("keys/global-secret"), b"server only").unwrap();
    fs::write(data.join("certificates/global-cert"), b"server only").unwrap();
    for (option, selector, name, domain_scope) in [
        ("--account", "Alice@SELECTED.test", "account", false),
        ("--domain", "selected.test", "domain", true),
    ] {
        let saved = cli(root, &["backup", name, option, selector]);
        assert!(
            saved.status.success(),
            "{}",
            String::from_utf8_lossy(&saved.stderr)
        );
        let snapshot = root.join(name);
        assert_eq!(
            fs::read_dir(snapshot.join("messages")).unwrap().count(),
            if domain_scope { 3 } else { 2 }
        );
        assert_eq!(
            fs::read_dir(snapshot.join("keys")).unwrap().count(),
            usize::from(domain_scope)
        );
        assert_eq!(
            fs::read_dir(snapshot.join("certificates")).unwrap().count(),
            0
        );
        let db = fs::read(snapshot.join("database/mailserver.db")).unwrap();
        for word in ["original-operator", "outsider", "unrelated secret"]
            .into_iter()
            .chain((!domain_scope).then_some("sibling secret"))
        {
            assert!(!db.windows(word.len()).any(|w| w == word.as_bytes()));
        }
        let target = format!("restored-{name}");
        let restored = cli(root, &["--data-dir", &target, "restore", name]);
        assert!(
            restored.status.success(),
            "{}",
            String::from_utf8_lossy(&restored.stderr)
        );
        let recovered = MailCore::new(LocalStore::start(&root.join(target)).unwrap());
        assert!(recovered.setup_required().unwrap());
        recovered
            .bootstrap("fresh-operator", "new-fixture-password")
            .unwrap();
        assert!(!recovered.setup_required().unwrap());
        assert!(recovered.bootstrap("again", "test").is_err());
        assert!(
            recovered
                .login("original-operator", "fixture-pass")
                .is_err()
        );
        assert!(
            recovered
                .login("outsider@outside.test", "fixture-pass")
                .is_err()
        );
        assert_eq!(
            recovered
                .login("neighbor@selected.test", "fixture-pass")
                .is_ok(),
            domain_scope
        );
        let alice = recovered
            .login("alice@selected.test", "fixture-pass")
            .unwrap();
        assert!(!recovered.is_server_admin(&alice).unwrap());
        let saved = recovered.draft(&alice, draft.id).unwrap();
        assert_eq!(saved.content.markdown, "saved body");
        assert_eq!(saved.attachments[0].name, "sample.bin");
        assert_eq!(saved.attachments[0].bytes, 4);
        let operator = recovered
            .login("fresh-operator", "new-fixture-password")
            .unwrap();
        let queue = recovered.queue_entries(&operator, 0, 20).unwrap();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].recipient, "allowed@example.net");
        assert!(recovered.entries(&owner, inbox, 0, 1).is_err());
        let entry = &recovered.entries(&alice, inbox, 0, 1).unwrap()[0];
        assert_eq!((entry.uid, entry.flags), (uid, 1));
        let mut original = String::new();
        recovered
            .open(&alice, inbox, uid)
            .unwrap()
            .read_to_string(&mut original)
            .unwrap();
        assert!(original.contains("included mail"));
        assert!(
            recovered
                .check_local_recipient("team@selected.test")
                .is_ok()
        );
    }
    let keys = cli(root, &["backup-keygen", "scoped.key"]);
    let recipient = String::from_utf8(keys.stdout).unwrap();
    let encrypted = cli(
        root,
        &[
            "backup",
            "account.age",
            "--account",
            "alice@selected.test",
            "--recipient",
            recipient.trim(),
        ],
    );
    assert!(
        encrypted.status.success(),
        "{}",
        String::from_utf8_lossy(&encrypted.stderr)
    );
    assert!(
        cli(
            root,
            &["verify-backup", "account.age", "--identity", "scoped.key"]
        )
        .status
        .success()
    );
    for args in [
        vec!["--account", "team@selected.test"],
        vec!["--domain", "missing.test"],
        vec![
            "--domain",
            "selected.test",
            "--account",
            "alice@selected.test",
        ],
    ] {
        assert!(
            !cli(root, &[vec!["backup", "missing"], args].concat())
                .status
                .success()
        );
        assert!(!root.join("missing").exists());
    }
}
