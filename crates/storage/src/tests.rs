use super::*;
use rmail_core::{Id, MailCore, SessionToken};
use std::process::Command;
use tempfile::{TempDir, tempdir};

const PASSWORD: &str = "foundation test passphrase";
const MESSAGE:&[u8]=b"Subject: =?UTF-8?B?7JWI64WV?=\r\nMIME-Version: 1.0\r\nContent-Type: application/octet-stream\r\nContent-Transfer-Encoding: binary\r\n\r\n\x00\xff\xfe\r\n";
struct Fixture {
    core: MailCore<LocalStore>,
    user: SessionToken,
    admin: SessionToken,
    mailbox: Id,
    domain: Id,
    account: Id,
    dir: TempDir,
}
fn setup(account_quota: i64, domain_quota: i64) -> Fixture {
    let dir = tempdir().unwrap();
    let core = MailCore::new(LocalStore::start(dir.path()).unwrap());
    core.bootstrap("root", PASSWORD).unwrap();
    let admin = core.login("root", PASSWORD).unwrap();
    let domain = core
        .create_domain(&admin, "example.com", domain_quota)
        .unwrap();
    let account = core
        .create_account(&admin, domain, "admin", PASSWORD, account_quota)
        .unwrap();
    let user = core.login("admin@example.com", PASSWORD).unwrap();
    let folders = core.mailboxes(&user, account).unwrap();
    assert_eq!(folders.len(), 6);
    let mailbox = folders[0].id;
    Fixture {
        core,
        user,
        admin,
        mailbox,
        domain,
        account,
        dir,
    }
}

#[test]
fn domain_favicon_cache_is_scoped_and_persistent() {
    let f = setup(0, 0);
    let (name, image) = f.core.domain_favicon(&f.admin, f.domain).unwrap();
    assert!(image.is_none());
    assert!(f.core.domain_favicon(&f.user, f.domain).is_err());
    let bytes = vec![0, 0, 1, 0];
    f.core
        .cache_domain_favicon(&f.admin, f.domain, name, bytes.clone())
        .unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(
        core.domain_favicon(&f.admin, f.domain).unwrap().1,
        Some(bytes)
    );
}

#[test]
fn batch_flags_rollback_on_storage_failure_and_skip_expunged_uids() {
    use rmail_core::FlagChange;
    let f = setup(0, 0);
    let first = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let second = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    assert_eq!(second, 2);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_flag BEFORE UPDATE OF flags ON entries WHEN OLD.uid=2 BEGIN SELECT RAISE(ABORT,'test flag failure'); END;").unwrap();
    let apply = |session, change| {
        f.core
            .change_flags_batch(session, f.mailbox, vec![first, 99, second], change)
    };
    assert!(apply(&f.user, FlagChange::Add(1)).is_err());
    let entries = f.core.entries(&f.user, f.mailbox, 0, 10).unwrap();
    assert!(entries.iter().all(|e| e.flags == 0));
    db.execute_batch("DROP TRIGGER fail_flag").unwrap();
    assert!(matches!(
        apply(&f.admin, FlagChange::Add(1)),
        Err(Error::Denied)
    ));
    assert!(matches!(
        apply(&f.user, FlagChange::Replace(32)),
        Err(Error::Invalid)
    ));
    f.core
        .change_flags(&f.user, f.mailbox, second, FlagChange::Add(4))
        .unwrap();
    assert_eq!(
        apply(&f.user, FlagChange::Add(1)).unwrap(),
        [Some(1), None, Some(5)]
    );
    assert_eq!(
        apply(&f.user, FlagChange::Remove(1)).unwrap(),
        [Some(0), None, Some(4)]
    );
    assert_eq!(
        apply(&f.user, FlagChange::Replace(2)).unwrap(),
        [Some(2), None, Some(2)]
    );
}

#[test]
fn full_database_rejects_delivery_and_allows_retry_after_space_returns() {
    let f = setup(0, 0);
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let core = MailCore::new(store.clone());
    store
        .dispatch(|db| {
            let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0)).db()?;
            db.pragma_update(None, "max_page_count", pages).db()
        })
        .unwrap();
    let mut raw = String::from("Subject: capacity test\r\nContent-Type: text/plain\r\n\r\n");
    for i in 0..8192 {
        use std::fmt::Write;
        writeln!(raw, "searchable{i:04x}").unwrap();
    }
    let deliver = || {
        core.receive_from(
            "sender@example.net",
            vec!["admin@example.com".into()],
            raw.as_bytes(),
        )
    };
    assert!(matches!(deliver(), Err(Error::StorageFull)));
    let status = core.mailbox_status(&f.user, f.mailbox).unwrap();
    assert_eq!((status.messages, status.uid_next), (0, 1));
    assert_eq!(
        fs::read_dir(f.dir.path().join("messages")).unwrap().count(),
        0
    );
    store
        .dispatch(|db| db.pragma_update(None, "max_page_count", 1_000_000).db())
        .unwrap();
    deliver().unwrap();
    assert_eq!(core.mailbox_status(&f.user, f.mailbox).unwrap().messages, 1);
}

#[test]
fn restart_preserves_content_identity_flags_and_sessions() {
    let f = setup(0, 0);
    assert!(LocalStore::start(f.dir.path()).is_err());
    assert!(matches!(
        f.core.bootstrap("another", PASSWORD),
        Err(Error::Conflict)
    ));
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    f.core.set_flags(&f.user, f.mailbox, uid, 3).unwrap();
    let validity = f.core.mailboxes(&f.user, f.account).unwrap()[0].uid_validity;
    drop(f.core);
    for _ in 0..2 {
        let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
        let mut raw = Vec::new();
        core.open(&f.user, f.mailbox, uid)
            .unwrap()
            .read_to_end(&mut raw)
            .unwrap();
        assert_eq!(raw, MESSAGE);
        let entries = core.entries(&f.user, f.mailbox, 0, 10).unwrap();
        assert_eq!(
            (entries.len(), entries[0].uid, entries[0].flags),
            (1, uid, 3)
        );
        let boxes = core.mailboxes(&f.user, f.account).unwrap();
        assert_eq!((boxes.len(), boxes[0].uid_validity), (6, validity));
    }
    assert_eq!(doctor(f.dir.path()).unwrap().damaged_originals, 0);
}

#[test]
fn principals_and_management_are_scoped_and_revocable() {
    let f = setup(0, 0);
    let other = f.core.create_domain(&f.admin, "example.net", 0).unwrap();
    let account = f
        .core
        .create_account(&f.admin, other, "admin", PASSWORD, 0)
        .unwrap();
    let outsider = f.core.login("admin@example.net", PASSWORD).unwrap();
    f.core
        .grant_domain_admin(&f.admin, f.domain, f.account)
        .unwrap();
    let colleague = f
        .core
        .create_account(&f.user, f.domain, "colleague", PASSWORD, 0)
        .unwrap();
    assert!(matches!(
        f.core.mailboxes(&f.user, colleague),
        Err(Error::Denied)
    ));
    assert!(matches!(
        f.core.set_account_active(&f.user, account, false),
        Err(Error::Denied)
    ));
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    for session in [&outsider, &f.admin] {
        assert!(matches!(
            f.core.open(session, f.mailbox, uid),
            Err(Error::Denied)
        ));
        assert!(matches!(
            f.core.set_flags(session, f.mailbox, uid, 1),
            Err(Error::Denied)
        ));
        assert!(matches!(
            f.core.append(session, f.mailbox, MESSAGE),
            Err(Error::Denied)
        ));
    }
    f.core
        .set_account_active(&f.admin, f.account, false)
        .unwrap();
    f.core
        .set_account_active(&f.admin, f.account, true)
        .unwrap();
    assert!(matches!(
        f.core.open(&f.user, f.mailbox, uid),
        Err(Error::Authentication)
    ));
    f.core.set_domain_active(&f.admin, other, false).unwrap();
    assert!(matches!(
        f.core.login("admin@example.net", PASSWORD),
        Err(Error::Authentication)
    ));
    f.core.set_domain_active(&f.admin, other, true).unwrap();
    assert!(matches!(
        f.core.mailboxes(&outsider, account),
        Err(Error::Authentication)
    ));
    let session = f.core.login("admin@example.net", PASSWORD).unwrap();
    f.core.logout(&session).unwrap();
    assert!(matches!(
        f.core.mailboxes(&session, account),
        Err(Error::Authentication)
    ));
}

#[test]
fn shared_quota_matches_committed_multi_recipient_delivery() {
    let bytes = MESSAGE.len() as u64;
    let f = setup(0, bytes as i64 * 3);
    f.core
        .create_account(&f.admin, f.domain, "second", PASSWORD, 0)
        .unwrap();
    let deliver = || {
        f.core.deliver_local(
            vec!["admin@example.com".into(), "second@example.com".into()],
            MESSAGE,
        )
    };
    deliver().unwrap();
    let usage = f.core.mailbox_quota(&f.user).unwrap();
    assert_eq!((usage.used, usage.limit), (bytes, Some(2 * bytes)));
    assert!(matches!(deliver(), Err(Error::Quota)));
    let unchanged = f.core.mailbox_quota(&f.user).unwrap();
    assert_eq!((unchanged.used, unchanged.limit), (usage.used, usage.limit));
    assert_eq!(
        f.core.mailbox_status(&f.user, f.mailbox).unwrap().messages,
        1
    );
}

#[test]
fn domain_deletion_preserves_shared_mail_and_rotates_recreated_identity() {
    use std::io::Read;
    let f = setup(0, 0);
    let name = "retired.example";
    let domain = f.core.create_domain(&f.admin, name, 0).unwrap();
    let settings = rmail_core::DnsSettings {
        hostname: "mx.example.com".into(),
        ipv4: None,
        ipv6: None,
        ipv6_confirmed: false,
    };
    let original_key = f
        .core
        .set_dns_settings(&f.admin, domain, settings.clone())
        .unwrap()
        .records
        .pop()
        .unwrap()
        .value;
    f.core
        .create_account(&f.admin, domain, "first", PASSWORD, 0)
        .unwrap();
    f.core
        .create_account(&f.admin, domain, "second", PASSWORD, 0)
        .unwrap();
    f.core
        .deliver_local(
            vec!["admin@example.com".into(), "second@retired.example".into()],
            MESSAGE,
        )
        .unwrap();
    f.core
        .grant_domain_admin(&f.admin, domain, f.account)
        .unwrap();
    assert!(matches!(
        f.core.delete_domain(&f.user, domain, name),
        Err(Error::Denied)
    ));
    assert!(matches!(
        f.core.delete_domain(&f.admin, domain, "example.com"),
        Err(Error::DeletionConfirmation)
    ));
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_second BEFORE DELETE ON accounts WHEN OLD.local='second'
        BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
    )
    .unwrap();
    assert!(f.core.delete_domain(&f.admin, domain, name).is_err());
    assert!(f.core.login("first@retired.example", PASSWORD).is_ok());
    db.execute_batch("DROP TRIGGER fail_second").unwrap();
    f.core.delete_domain(&f.admin, domain, name).unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert!(core.login("second@retired.example", PASSWORD).is_err());
    let mut body = Vec::new();
    core.open(&f.user, f.mailbox, 1)
        .unwrap()
        .read_to_end(&mut body)
        .unwrap();
    assert_eq!(body, MESSAGE);
    let replacement = core.create_domain(&f.admin, name, 0).unwrap();
    assert!(replacement > domain);
    let new_key = core
        .set_dns_settings(&f.admin, replacement, settings)
        .unwrap()
        .records
        .pop()
        .unwrap()
        .value;
    assert_ne!(new_key, original_key);
}

#[test]
fn account_deletion_keeps_shared_original_and_rolls_back_on_failure() {
    use std::io::Read;
    let f = setup(0, 0);
    let second = f
        .core
        .create_account(&f.admin, f.domain, "second", PASSWORD, 0)
        .unwrap();
    let address = "second@example.com";
    let user = f.core.login(address, PASSWORD).unwrap();
    let shared = b"Subject: shared receipt\r\n\r\nOrder confirmation\r\n";
    let private = b"Subject: private invoice\r\n\r\nMailbox copy only\r\n";
    f.core
        .deliver_local(vec![address.into()], &private[..])
        .unwrap();
    f.core
        .deliver_local(
            vec!["admin@example.com".into(), address.into()],
            &shared[..],
        )
        .unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_account_delete BEFORE DELETE ON accounts
        BEGIN SELECT RAISE(ABORT,'test account deletion failure'); END;",
    )
    .unwrap();
    assert!(f.core.delete_account(&f.admin, second, address).is_err());
    assert_eq!(
        f.core.mailbox_quota(&user).unwrap().used,
        (shared.len() + private.len()) as u64
    );
    db.execute_batch("DROP TRIGGER fail_account_delete")
        .unwrap();
    f.core.delete_account(&f.admin, second, address).unwrap();
    drop(db);
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert!(matches!(
        core.mailboxes(&user, second),
        Err(Error::Authentication)
    ));
    let mut surviving = Vec::new();
    core.open(&f.user, f.mailbox, 1)
        .unwrap()
        .read_to_end(&mut surviving)
        .unwrap();
    assert_eq!(surviving, shared);
    let hits = core
        .search_messages(&f.user, f.mailbox, 0, 10, "receipt")
        .unwrap();
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].entry.uid, 1);
    assert_eq!(
        core.mailbox_quota(&f.user).unwrap().used,
        shared.len() as u64
    );
    assert_eq!(
        core.quota_usage(&f.admin, rmail_core::QuotaTarget::Domain(f.domain))
            .unwrap()
            .used,
        shared.len() as i64
    );
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let docs: Vec<String> = db
        .prepare("SELECT content FROM search_documents")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(docs.len(), 1);
    assert!(docs[0].contains("receipt"));
    assert!(!docs[0].contains("invoice"));
}

#[test]
fn concurrent_account_and_domain_quota_checks_rollback() {
    for (account, domain) in [(12, 0), (0, 12)] {
        let f = setup(account, domain);
        let mut outcomes = thread::scope(|scope| {
            let tasks: Vec<_> = (0..8)
                .map(|_| scope.spawn(|| f.core.append(&f.user, f.mailbox, &b"test"[..])))
                .collect();
            tasks
                .into_iter()
                .filter_map(|task| match task.join().unwrap() {
                    Ok(uid) => Some(uid),
                    Err(Error::Quota) => None,
                    e => panic!("{e:?}"),
                })
                .collect::<Vec<_>>()
        });
        outcomes.sort_unstable();
        assert_eq!(outcomes, vec![1, 2, 3]);
        drop(f.core);
        let report = doctor(f.dir.path()).unwrap();
        assert_eq!((report.temporary_files, report.orphan_files), (0, 0));
    }
}
#[test]
fn crash_worker() {
    let Some(root) = std::env::var_os("RMAIL_TEST_DIRECTORY") else {
        return;
    };
    let point = std::env::var("RMAIL_TEST_CRASH_POINT").unwrap();
    assert!(matches!(
        point.as_str(),
        "writing" | "published" | "committed"
    ));
    let core = MailCore::new(LocalStore::start(Path::new(&root)).unwrap());
    let user = core.login("admin@example.com", PASSWORD).unwrap();
    let mailbox = std::env::var("RMAIL_TEST_MAILBOX")
        .unwrap()
        .parse()
        .unwrap();
    core.append(&user, mailbox, MESSAGE).unwrap();
    panic!("Crash point was not reached");
}
#[test]
fn abrupt_exit_recovery() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    drop(f.core);
    for (point, temporary, orphan, count) in [
        ("writing", 1, 0, 1),
        ("published", 0, 1, 1),
        ("committed", 0, 0, 2),
    ] {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::crash_worker"])
            .env("RMAIL_TEST_CRASH_POINT", point)
            .env("RMAIL_TEST_DIRECTORY", f.dir.path())
            .env("RMAIL_TEST_MAILBOX", f.mailbox.to_string())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(87));
        let before = doctor(f.dir.path()).unwrap();
        assert_eq!(
            (before.temporary_files, before.orphan_files),
            (temporary, orphan)
        );
        let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
        let entries = core.entries(&f.user, f.mailbox, 0, 10).unwrap();
        assert_eq!(entries.len(), count);
        for entry in entries {
            let mut raw = Vec::new();
            core.open(&f.user, f.mailbox, entry.uid)
                .unwrap()
                .read_to_end(&mut raw)
                .unwrap();
            assert_eq!(raw, MESSAGE);
        }
        drop(core);
        let after = doctor(f.dir.path()).unwrap();
        assert_eq!(
            (
                after.temporary_files,
                after.orphan_files,
                after.damaged_originals
            ),
            (0, 0, 0)
        );
    }
}

#[test]
fn sqlite_full_and_stream_errors_never_acknowledge() {
    let f = setup(0, 0);
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    store.dispatch(|db|{
        db.execute_batch("CREATE TRIGGER fill BEFORE INSERT ON entries BEGIN INSERT INTO settings VALUES ('fill',zeroblob(2097152)); END; PRAGMA max_page_count=1;").db()
    }).unwrap();
    let core = MailCore::new(store);
    assert!(matches!(
        core.append(&f.user, f.mailbox, MESSAGE),
        Err(Error::StorageFull)
    ));
    assert!(core.entries(&f.user, f.mailbox, 0, 5).unwrap().is_empty());
    struct Failed;
    impl Read for Failed {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("stream interrupted"))
        }
    }
    assert!(matches!(
        core.append(&f.user, f.mailbox, Failed),
        Err(Error::Storage)
    ));
    drop(core);
    let health = doctor(f.dir.path()).unwrap();
    assert_eq!((health.temporary_files, health.orphan_files), (0, 0));
}
#[test]
fn missing_original_preserved_for_diagnosis() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    drop(f.core);
    let file = fs::read_dir(f.dir.path().join("messages"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(file).unwrap();
    assert_eq!(doctor(f.dir.path()).unwrap().damaged_originals, 1);
    assert!(LocalStore::start(f.dir.path()).is_err());
    assert_eq!(doctor(f.dir.path()).unwrap().damaged_originals, 1);
}
#[test]
fn streams_large_messages_with_bounded_reads() {
    struct Source {
        left: u64,
        largest: usize,
    }
    impl Read for Source {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.largest = self.largest.max(b.len());
            let n = self.left.min(b.len() as u64) as usize;
            b[..n].fill(42);
            self.left -= n as u64;
            Ok(n)
        }
    }
    let f = setup(0, 0);
    let mut source = Source {
        left: MESSAGE_LIMIT,
        largest: 0,
    };
    f.core.append(&f.user, f.mailbox, &mut source).unwrap();
    assert!(source.largest <= 32768);
    source.left = MESSAGE_LIMIT + 1;
    assert!(matches!(
        f.core.append(&f.user, f.mailbox, &mut source),
        Err(Error::Size)
    ));
    assert_eq!(f.core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(), 1);
}

#[test]
fn recovery_preserves_messages_if_metadata_is_lost() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    drop(f.core);
    let database = f.dir.path().join("database/mailserver.db");
    fs::rename(&database, database.with_extension("saved")).unwrap();
    assert!(LocalStore::start(f.dir.path()).is_err());
    let originals = fs::read_dir(f.dir.path().join("messages"))
        .unwrap()
        .collect::<io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(originals.len(), 1);
    assert_eq!(fs::read(originals[0].path()).unwrap(), MESSAGE);
}

#[test]
fn startup_checks_uid_counters_before_removing_unreferenced_originals() {
    let f = setup(0, 0);
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    drop(f.core);
    let loose = f
        .dir
        .path()
        .join("messages")
        .join(Uuid::new_v4().to_string());
    fs::write(&loose, MESSAGE).unwrap();
    let database = f.dir.path().join("database/mailserver.db");
    let db = Connection::open(&database).unwrap();
    db.execute(
        "UPDATE mailboxes SET next_uid=? WHERE id=?",
        rusqlite::params![uid, f.mailbox],
    )
    .unwrap();
    drop(db);

    let error = LocalStore::start(f.dir.path()).err().unwrap();
    assert!(error.to_string().contains("Invalid UID counters"));
    assert_eq!(fs::read(&loose).unwrap(), MESSAGE);

    let db = Connection::open(database).unwrap();
    db.execute(
        "UPDATE mailboxes SET next_uid=? WHERE id=?",
        rusqlite::params![uid + 1, f.mailbox],
    )
    .unwrap();
    drop(db);
    let _store = LocalStore::start(f.dir.path()).unwrap();
    assert!(!loose.exists());
}

#[test]
fn session_revoked_during_stream_cannot_publish() {
    let f = setup(0, 0);
    struct RevokingReader<'a> {
        fixture: &'a Fixture,
        message: &'a [u8],
    }
    impl Read for RevokingReader<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.fixture.core.logout(&self.fixture.user).unwrap();
            self.message.read(buffer)
        }
    }
    let stream = RevokingReader {
        fixture: &f,
        message: MESSAGE,
    };
    assert!(matches!(
        f.core.append(&f.user, f.mailbox, stream),
        Err(Error::Authentication)
    ));
    drop(f.core);
    let report = doctor(f.dir.path()).unwrap();
    assert_eq!((report.orphan_files, report.temporary_files), (0, 0));
}

#[test]
fn unsupported_schema_is_rejected_before_changing_database_journal_mode() {
    let dir = tempdir().unwrap();
    let database = dir.path().join("database");
    fs::create_dir(&database).unwrap();
    let path = database.join("mailserver.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=DELETE; CREATE TABLE future_metadata(value TEXT);")
        .unwrap();
    db.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(db);
    let original = fs::read(&path).unwrap();
    let error = LocalStore::start(dir.path()).err().unwrap();
    assert_eq!(error.to_string(), "Unsupported database schema");
    assert_eq!(fs::read(&path).unwrap(), original);
    assert!(!database.join("mailserver.db-wal").exists());
}

#[test]
fn future_snapshot_is_rejected_without_publishing_a_restore() {
    let f = setup(0, 0);
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let recovered = work.path().join("recovered");
    backup(f.dir.path(), &snapshot).unwrap();
    let path = snapshot.join("database/mailserver.db");
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(db);
    let original = fs::read(&path).unwrap();
    for error in [
        verify_backup(&snapshot).unwrap_err(),
        restore(&snapshot, &recovered).unwrap_err(),
    ] {
        assert_eq!(error.to_string(), "Unsupported snapshot schema");
    }
    assert!(!recovered.exists());
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn migrate_existing_primary_addresses_and_preserve_mail() {
    let dir = tempdir().unwrap();
    let old = DataDirectory::acquire(dir.path(), true).unwrap();
    let db = Connection::open(old.path.join("database/mailserver.db")).unwrap();
    db.execute_batch(include_str!("../../../migrations/0001_foundation.sql"))
        .unwrap();
    let records = Db(&db, &old.path);
    db.execute(
        "INSERT INTO domains(name,quota) VALUES(?,0)",
        ["example.org"],
    )
    .unwrap();
    let domain = db.last_insert_rowid();
    let verifier = rmail_auth::hash_password(PASSWORD).unwrap();
    let account = records.account(domain, "owner", &verifier, 0).unwrap();
    let inbox = records.mailboxes(account).unwrap()[0].id;
    let original = Uuid::new_v4().to_string();
    fs::write(old.path.join("messages").join(&original), MESSAGE).unwrap();
    db.execute(
        "INSERT INTO originals VALUES(?,?)",
        rusqlite::params![original, MESSAGE.len() as i64],
    )
    .unwrap();
    db.execute(
        "INSERT INTO entries(mailbox,uid,original,flags) VALUES(?,1,?,5)",
        rusqlite::params![inbox, original],
    )
    .unwrap();
    db.execute(
        "UPDATE accounts SET used=? WHERE id=?",
        rusqlite::params![MESSAGE.len() as i64, account],
    )
    .unwrap();
    db.execute(
        "UPDATE domains SET used=? WHERE id=?",
        rusqlite::params![MESSAGE.len() as i64, domain],
    )
    .unwrap();
    db.execute("UPDATE mailboxes SET next_uid=2 WHERE id=?", [inbox])
        .unwrap();
    let mtime = fs::metadata(old.path.join("messages").join(&original))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    drop(db);
    drop(old);
    let store = LocalStore::start(dir.path()).unwrap();
    store
        .transaction(move |records| {
            assert!(records.subscriptions(account)?.is_empty());
            assert_eq!(
                records.local_inbox("owner@example.org", rmail_core::InboxLookup::Recipient)?,
                inbox
            );
            assert_eq!(records.original(inbox, 1)?, original);
            assert_eq!(records.mailbox_status(inbox)?.uid_next, 2);
            let imported = records.entries(inbox, 0, 2)?[0];
            assert_eq!(
                (imported.internal_date, imported.internal_offset_minutes),
                (mtime, 0)
            );
            assert!(matches!(
                records.alias(domain, "owner", account),
                Err(Error::Conflict)
            ));
            records.alias(domain, "sales", account)?;
            assert_eq!(
                records.local_inbox("sales@example.org", rmail_core::InboxLookup::Recipient)?,
                inbox
            );
            Ok(())
        })
        .unwrap();
    let core = MailCore::new(store);
    let session = core.login("owner@example.org", PASSWORD).unwrap();
    assert_eq!(
        core.mailboxes(&session, account).unwrap()[0].uid_validity,
        inbox as u32
    );
    assert_eq!(core.entries(&session, inbox, 0, 10).unwrap()[0].flags, 5);
    let mut bytes = Vec::new();
    core.open(&session, inbox, 1)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, MESSAGE);
    assert_eq!(core.append(&session, inbox, MESSAGE).unwrap(), 2);
}

#[test]
fn submission_authority_queue_recovery_and_retry_fencing() {
    use rmail_core::DeliveryOutcome;
    let f = setup(0, 0);
    let external = vec!["Other@remote.test".into()];
    let header = b"From: admin@example.com\r\n\r\nbody\r\n";
    for header in [
        &b"From: outsider@remote.test\r\n\r\nbody\r\n"[..],
        &b"From: admin@example.com\r\nSender: outsider@remote.test\r\n\r\nbody\r\n"[..],
    ] {
        assert!(matches!(
            f.core
                .submit(&f.user, "admin@example.com", external.clone(), header),
            Err(Error::Denied)
        ));
    }
    assert!(f.core.claim_delivery().unwrap().is_none());
    assert!(matches!(
        f.core.submit(
            &f.user,
            "admin@example.com",
            vec!["abc@elsewhere.test".into(), "missing@example.com".into()],
            &header[..]
        ),
        Err(Error::Missing)
    ));
    assert!(f.core.claim_delivery().unwrap().is_none());
    f.core
        .submit(&f.user, "admin@example.com", external, &header[..])
        .unwrap();
    let queued = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert!(queued.created > 0 && queued.last_attempt_at.is_none());
    let previous = f.core.claim_delivery().unwrap().unwrap();
    let first = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert!(first.last_attempt_at.unwrap() >= queued.created);
    assert!(f.core.claim_delivery().unwrap().is_none());
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let core = MailCore::new(store.clone());
    let job = core.claim_delivery().unwrap().unwrap();
    let resumed = core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(resumed.created, queued.created);
    assert!(resumed.last_attempt_at >= first.last_attempt_at);
    assert_eq!(job.attempt, previous.attempt + 1);
    assert_eq!(job.recipient, "Other@remote.test");
    assert!(matches!(
        core.finish_delivery(previous, DeliveryOutcome::Delivered(250)),
        Err(Error::Missing)
    ));
    core.finish_delivery(
        job,
        DeliveryOutcome::TemporaryWithStatus {
            code: 452,
            subject: 2,
            detail: 2,
        },
    )
    .unwrap();
    drop(core);
    drop(store);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("DROP TABLE queue_temporary_reply; PRAGMA user_version=55;")
        .unwrap();
    drop(db);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let core = MailCore::new(store.clone());
    let pending = core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(pending.failure_status.as_deref(), Some("4.2.2"));
    assert_eq!(pending.last_temporary_status.as_deref(), Some("4.2.2"));
    assert!(core.claim_delivery().unwrap().is_none());
    store
        .dispatch(|db| {
            let (code, delay): (i64, i64) = db
                .query_row(
                    "SELECT last_code,due-unixepoch() FROM delivery_queue WHERE state='pending'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .db()?;
            assert_eq!(code, 452);
            assert!((3598..=3600).contains(&delay));
            Ok(())
        })
        .unwrap();
    core.retry_delivery(&f.admin, pending.id).unwrap();
    let scheduled = core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(scheduled.last_code, Some(452));
    assert_eq!(scheduled.failure_status.as_deref(), Some("4.2.2"));
    let retry = core.claim_delivery().unwrap().unwrap();
    core.finish_delivery(retry, DeliveryOutcome::Delivered(250))
        .unwrap();
    let delivered = core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert!(delivered.failure_status.is_none() && delivered.last_temporary_status.is_none());
    assert!(core.claim_delivery().unwrap().is_none());
}

#[test]
fn recovery_marks_expired_recipients_before_the_first_queue_read() {
    let mut f = setup(0, 0);
    let mut jobs = Vec::new();
    for local in ["interrupted", "resume", "accepted", "waiting"] {
        f.core
            .submit(
                &f.user,
                "admin@example.com",
                vec![format!("{local}@remote.test")],
                &b"From: admin@example.com\r\n\r\nbody\r\n"[..],
            )
            .unwrap();
        if local != "waiting" {
            jobs.push(f.core.claim_delivery().unwrap().unwrap());
        }
    }
    f.core
        .finish_delivery(
            jobs.pop().unwrap(),
            rmail_core::DeliveryOutcome::Delivered(250),
        )
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "UPDATE delivery_queue SET expires=0 WHERE recipient<>'resume@remote.test'",
        [],
    )
    .unwrap();
    drop(db);
    f.core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let rows = f.core.queue_entries(&f.admin, 0, 10).unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| (row.state.as_str(), row.attempts))
            .collect::<Vec<_>>(),
        [
            ("failed", 1),
            ("pending", 1),
            ("delivered", 1),
            ("failed", 0)
        ]
    );
    for row in [&rows[0], &rows[3]] {
        assert_eq!(row.failure_status.as_deref(), Some("5.4.7"));
        assert_eq!(
            row.failure_notice,
            Some(rmail_core::FailureNoticeStatus::Pending)
        );
    }
    assert!(rows[0].last_attempt_at.is_some() && rows[3].last_attempt_at.is_none());
    assert_eq!(rows[2].last_code, Some(250));
    let resumed = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!((resumed.id, resumed.attempt), (jobs[1].id, 2));
    assert!(f.core.claim_delivery().unwrap().is_none());
}

#[test]
fn upgrading_queue_keeps_unknown_attempt_times_until_next_claim() {
    let mut f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(job, rmail_core::DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_app_password_schema(&db);
    db.execute_batch(
        "DROP INDEX delivery_pending_expiry; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=39;",
    )
    .unwrap();
    drop(db);
    f.core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let expiry_plan: String = db
        .query_row(
            "EXPLAIN QUERY PLAN UPDATE delivery_queue SET state='failed',failure_status='5.4.7'
         WHERE state='pending' AND expires<=unixepoch()",
            [],
            |row| row.get(3),
        )
        .unwrap();
    assert!(
        expiry_plan.contains("delivery_pending_expiry"),
        "{expiry_plan}"
    );
    let prior = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(prior.attempts, 1);
    assert!(prior.last_attempt_at.is_none());
    f.core.retry_delivery(&f.admin, prior.id).unwrap();
    assert!(
        f.core.queue_entries(&f.admin, 0, 1).unwrap()[0]
            .last_attempt_at
            .is_none()
    );
    f.core.claim_delivery().unwrap().unwrap();
    let current = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(current.created, prior.created);
    assert_eq!(current.attempts, 2);
    assert!(current.last_attempt_at.unwrap() >= prior.created);
}

#[test]
fn queue_controls_require_admin_and_cannot_cancel_inflight_work() {
    use rmail_core::DeliveryOutcome;
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["a@remote.test".into(), "b@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    assert!(matches!(
        f.core.queue_entries(&f.user, 0, 10),
        Err(Error::Denied)
    ));
    let jobs = f.core.queue_entries(&f.admin, 0, 10).unwrap();
    assert_eq!(jobs.len(), 2);
    assert!(matches!(
        f.core.cancel_delivery(&f.user, jobs[0].id),
        Err(Error::Denied)
    ));
    f.core.cancel_delivery(&f.admin, jobs[0].id).unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!(job.id, jobs[1].id);
    assert!(f.core.cancel_delivery(&f.admin, job.id).is_err());
    f.core
        .finish_delivery(job, DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    assert!(f.core.claim_delivery().unwrap().is_none());
    f.core.retry_delivery(&f.admin, jobs[1].id).unwrap();
    assert_eq!(f.core.claim_delivery().unwrap().unwrap().attempt, 2);
}

#[test]
fn imap_transfers_preserve_internal_date_and_release_shared_storage() {
    use rmail_core::{FlagChange, InternalDate, Transfer, UidMapping};
    let mut f = setup(8, 8);
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    f.core = MailCore::new(store.clone());
    let alternate = f
        .core
        .create_folder(&f.user, f.account, "Projects/한글")
        .unwrap();
    let uid = f
        .core
        .append_with_internal_date(
            &f.user,
            f.mailbox,
            &b"test"[..],
            2,
            Some(InternalDate {
                timestamp: 947000000,
                offset_minutes: -210,
            }),
        )
        .unwrap();
    let copy = f
        .core
        .transfer(
            &f.user,
            f.mailbox,
            alternate,
            vec![uid, uid, 555],
            Transfer::Copy,
        )
        .unwrap();
    assert_eq!(
        copy,
        [UidMapping {
            source: uid,
            destination: 1
        }]
    );
    assert!(matches!(
        f.core
            .transfer(&f.user, f.mailbox, alternate, vec![uid], Transfer::Copy),
        Err(Error::Quota)
    ));
    let moved = f
        .core
        .transfer(&f.user, f.mailbox, alternate, vec![uid], Transfer::Move)
        .unwrap();
    assert_eq!(
        moved,
        [UidMapping {
            source: uid,
            destination: 2
        }]
    );
    assert_eq!(
        f.core.mailbox_status(&f.user, f.mailbox).unwrap().messages,
        0
    );
    drop(f.core);
    drop(store);
    let store = LocalStore::start(f.dir.path()).unwrap();
    f.core = MailCore::new(store.clone());
    let entries = f.core.entries(&f.user, alternate, 0, 10).unwrap();
    assert_eq!(entries.len(), 2);
    for entry in entries {
        assert_eq!(
            (
                entry.flags,
                entry.internal_date,
                entry.internal_offset_minutes
            ),
            (2, 947000000, -210)
        );
    }
    assert!(matches!(
        f.core.expunge(&f.admin, alternate),
        Err(Error::Denied)
    ));
    assert_eq!(
        f.core
            .change_flags(&f.user, alternate, 1, FlagChange::Add(9))
            .unwrap(),
        11
    );
    assert_eq!(f.core.mailbox_status(&f.user, alternate).unwrap().unseen, 1);
    assert_eq!(f.core.expunge(&f.user, alternate).unwrap(), [1]);
    assert_eq!(
        f.core.mailbox_status(&f.user, alternate).unwrap().uid_next,
        3
    );
    let mut bytes = Vec::new();
    f.core
        .open(&f.user, alternate, 2)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(bytes, b"test");
    let snapshot_guard = backup::originals_lock(f.dir.path()).unwrap();
    snapshot_guard.lock_shared().unwrap();
    f.core.delete_folder(&f.user, alternate).unwrap();
    let root = f.dir.path().to_owned();
    store
        .dispatch(move |db| {
            let mut cursor = 0;
            mailboxes::reclaim_files(db, &root, &mut cursor).unwrap();
            assert_ne!(fs::read_dir(root.join("messages")).unwrap().count(), 0);
            drop(snapshot_guard);
            mailboxes::reclaim_files(db, &root, &mut cursor).unwrap();
            assert_eq!(fs::read_dir(root.join("messages")).unwrap().count(), 0);
            assert_eq!(
                db.query_row("SELECT used FROM accounts LIMIT 1", [], |r| r
                    .get::<_, i64>(0))
                    .db()?,
                0
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_blocked_original_does_not_hold_up_other_file_cleanup() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let store = LocalStore::start(root).unwrap();
    let root = root.to_owned();
    store
        .dispatch(move |db| {
            let mut cursor = 0;
            let mut blocked = Vec::new();
            let mut removable = Vec::new();
            for i in 0..66 {
                let id = Uuid::from_u128(i + 1).to_string();
                let path = root.join("messages").join(&id);
                db.execute("INSERT INTO file_gc(id) VALUES(?)", [&id])
                    .unwrap();
                if i == 1 || i >= 64 {
                    fs::write(&path, b"obsolete").unwrap();
                    removable.push(path);
                } else {
                    // A directory gives remove_file a reproducible per-path error.
                    fs::create_dir(&path).unwrap();
                    blocked.push(path);
                }
            }
            assert!(mailboxes::reclaim_files(db, &root, &mut cursor).is_err());
            assert!(!removable[0].exists());
            assert!(removable[1].exists());
            mailboxes::reclaim_files(db, &root, &mut cursor).unwrap();
            assert!(removable.iter().all(|p| !p.exists()));
            for path in blocked {
                fs::remove_dir(path).unwrap();
            }
            mailboxes::reclaim_files(db, &root, &mut cursor).unwrap();
            assert_eq!(
                db.query_row("SELECT count(*) FROM file_gc", [], |r| r.get::<_, u32>(0))
                    .unwrap(),
                0
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn competing_named_folder_changes_can_only_consume_the_source_once() {
    let f = setup(0, 0);
    let folder = f
        .core
        .create_folder(&f.user, f.account, "Original")
        .unwrap();
    f.core.append(&f.user, folder, MESSAGE).unwrap();
    let start = std::sync::Barrier::new(2);
    let (renamed, deleted) = std::thread::scope(|scope| {
        let rename = scope.spawn(|| {
            start.wait();
            f.core.rename_named_folder(&f.user, "Original", "Filed")
        });
        start.wait();
        let deleted = f.core.delete_named_folder(&f.user, "Original");
        (rename.join().unwrap(), deleted)
    });
    match (renamed, deleted) {
        (Ok(()), Err(Error::Missing)) => {
            assert_eq!(f.core.mailbox_status(&f.user, folder).unwrap().messages, 1);
        }
        (Err(Error::Missing), Ok(id)) => assert_eq!(id, folder),
        result => panic!("Unexpected concurrent folder results: {result:?}"),
    }
}

#[test]
fn rename_subtree_and_inbox_obey_mailbox_identity_rules() {
    let f = setup(0, 0);
    let parent = f
        .core
        .create_folder(&f.user, f.account, "Project/Stage")
        .unwrap();
    let child = f
        .core
        .create_folder(&f.user, f.account, "Project/Stage/Stage")
        .unwrap();
    assert!(f.core.rename_folder(&f.user, parent, "Sent").is_err());
    // The proposed parent fits the byte limit but its existing child would exceed it.
    let long = "界".repeat(341);
    assert!(matches!(
        f.core
            .rename_custom_folder(&f.user, parent, "Project/Stage", &long),
        Err(Error::Invalid)
    ));
    f.core.rename_folder(&f.user, parent, "Project").unwrap();
    let boxes = f.core.mailboxes(&f.user, f.account).unwrap();
    assert!(boxes.iter().any(|m| m.id == parent && m.name == "Project"));
    assert!(
        boxes
            .iter()
            .any(|m| m.id == child && m.name == "Project/Stage")
    );
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    f.core
        .rename_folder(&f.user, f.mailbox, "Saved inbox")
        .unwrap();
    let status = f.core.mailbox_status(&f.user, f.mailbox).unwrap();
    assert_eq!((status.messages, status.uid_next), (0, i64::from(uid) + 1));
    assert!(matches!(
        f.core.delete_folder(&f.user, f.mailbox),
        Err(Error::Denied)
    ));
    let saved = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Saved inbox")
        .unwrap();
    assert_ne!(saved.uid_validity, status.uid_validity);
    assert_eq!(
        f.core.entries(&f.user, saved.id, 0, 10).unwrap()[0].uid,
        uid
    );
}

#[test]
fn expunging_a_local_recipient_preserves_outbound_delivery() {
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec![
                "admin@example.com".into(),
                "recipient@external.example".into(),
            ],
            &b"From: admin@example.com\r\nSubject: shared\r\n\r\nbody\r\n"[..],
        )
        .unwrap();
    f.core.set_flags(&f.user, f.mailbox, 1, 8).unwrap();
    assert_eq!(f.core.expunge(&f.user, f.mailbox).unwrap(), [1]);
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let job = core.claim_delivery().unwrap().unwrap();
    let mut wire = String::new();
    core.delivery_body(&job)
        .unwrap()
        .read_to_string(&mut wire)
        .unwrap();
    assert!(wire.ends_with("\r\nbody\r\n"));
}

#[test]
fn exhausted_mailbox_retains_last_message_after_recent_claim() {
    let f = setup(0, 0);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "UPDATE mailboxes SET next_uid=? WHERE id=?",
        rusqlite::params![u32::MAX, f.mailbox],
    )
    .unwrap();
    assert_eq!(
        f.core.append(&f.user, f.mailbox, MESSAGE).unwrap(),
        u32::MAX
    );
    assert!(f.core.append(&f.user, f.mailbox, MESSAGE).is_err());
    for expected_recent in [1, 0] {
        let (status, entries) = f.core.selection_snapshot(&f.user, f.mailbox, true).unwrap();
        assert_eq!(status.recent, expected_recent);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].uid, u32::MAX);
    }
    let mut content = Vec::new();
    f.core
        .open(&f.user, f.mailbox, u32::MAX)
        .unwrap()
        .read_to_end(&mut content)
        .unwrap();
    assert_eq!(content, MESSAGE);
}

#[test]
fn recent_claim_survives_restart_and_is_exclusive() {
    let f = setup(0, 0);
    let first = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let (status, _) = f
        .core
        .selection_snapshot(&f.user, f.mailbox, false)
        .unwrap();
    assert_eq!(
        (status.first_recent_uid, status.recent),
        (i64::from(first), 1)
    );
    std::thread::scope(|scope| {
        let claim = || {
            f.core
                .selection_snapshot(&f.user, f.mailbox, true)
                .unwrap()
                .0
                .recent
        };
        let a = scope.spawn(claim);
        let b = scope.spawn(claim);
        let mut counts = [a.join().unwrap(), b.join().unwrap()];
        counts.sort();
        assert_eq!(counts, [0, 1]);
    });
    let next = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    drop(f.core);
    let reopened = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let status = reopened.mailbox_status(&f.user, f.mailbox).unwrap();
    assert_eq!(
        (status.first_recent_uid, status.recent),
        (i64::from(next), 1)
    );
    drop(reopened);

    // Recreate the previous schema with existing delivery metadata.
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_sending_limit_columns(&db);
    remove_app_password_schema(&db);
    db.execute_batch("DROP TABLE login_history; DROP TABLE catch_all; DROP TABLE ui_preferences; ALTER TABLE mailboxes DROP COLUMN first_recent_uid; ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=5;")
        .unwrap();
    drop(db);
    let migrated = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let status = migrated.mailbox_status(&f.user, f.mailbox).unwrap();
    assert_eq!((status.messages, status.recent), (2, 0));
    migrated.append(&f.user, f.mailbox, MESSAGE).unwrap();
    assert_eq!(
        migrated.mailbox_status(&f.user, f.mailbox).unwrap().recent,
        1
    );
}

#[test]
fn catch_all_only_routes_unregistered_recipients_to_an_active_local_target() {
    let f = setup(0, 0);
    let unregistered = "unregistered@example.com";
    assert!(matches!(
        f.core.check_local_recipient(unregistered),
        Err(Error::Missing)
    ));
    let other = f
        .core
        .create_account(&f.admin, f.domain, "other", PASSWORD, 0)
        .unwrap();
    f.core
        .create_alias(&f.admin, f.domain, "team", other)
        .unwrap();
    f.core
        .set_catch_all(&f.admin, f.domain, Some(f.account))
        .unwrap();
    assert!(matches!(
        f.core.check_local_recipient("@example.com"),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        f.core.deliver_local(vec!["@example.com".into()], MESSAGE),
        Err(Error::Invalid)
    ));
    f.core
        .deliver_local(
            vec![unregistered.into(), "another@example.com".into()],
            MESSAGE,
        )
        .unwrap();
    assert_eq!(f.core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(), 1);
    assert!(matches!(
        f.core.check_sender(&f.user, unregistered),
        Err(Error::Denied)
    ));
    f.core.check_sender(&f.user, "admin@example.com").unwrap();
    f.core
        .deliver_local(vec!["team@example.com".into()], MESSAGE)
        .unwrap();
    let login = f.core.login("other@example.com", PASSWORD).unwrap();
    let inbox = f.core.mailboxes(&login, other).unwrap()[0].id;
    assert_eq!(f.core.entries(&login, inbox, 0, 10).unwrap().len(), 1);
    f.core.set_account_active(&f.admin, other, false).unwrap();
    for address in ["other@example.com", "team@example.com", "admin@other.test"] {
        assert!(matches!(
            f.core.check_local_recipient(address),
            Err(Error::Missing)
        ));
    }
    f.core
        .set_account_active(&f.admin, f.account, false)
        .unwrap();
    assert!(matches!(
        f.core.check_local_recipient(unregistered),
        Err(Error::Missing)
    ));
}

#[test]
fn disabling_domain_after_recipient_check_blocks_delivery_and_remote_fallback() {
    let f = setup(0, 0);
    let target = f.core.create_domain(&f.admin, "example.net", 0).unwrap();
    let account = f
        .core
        .create_account(&f.admin, target, "bob", PASSWORD, 0)
        .unwrap();
    f.core
        .create_alias(&f.admin, target, "team", account)
        .unwrap();
    f.core
        .set_catch_all(&f.admin, target, Some(account))
        .unwrap();
    let addresses = ["bob@example.net", "team@example.net", "unknown@example.net"];
    for address in addresses {
        f.core.check_local_recipient(address).unwrap();
    }
    f.core.set_domain_active(&f.admin, target, false).unwrap();
    for address in addresses {
        assert!(matches!(
            f.core.check_local_recipient(address),
            Err(Error::Missing)
        ));
        assert!(matches!(
            f.core
                .deliver_local(vec!["admin@example.com".into(), address.into()], MESSAGE),
            Err(Error::Missing)
        ));
        assert!(matches!(
            f.core.submit(
                &f.user,
                "admin@example.com",
                vec!["external@remote.test".into(), address.into()],
                b"From: admin@example.com\r\nSubject: Routing check\r\n\r\nTest\r\n".as_slice()
            ),
            Err(Error::Missing)
        ));
    }
    assert!(f.core.claim_delivery().unwrap().is_none());
    assert!(
        f.core
            .entries(&f.user, f.mailbox, 0, 10)
            .unwrap()
            .is_empty()
    );
    f.core.set_domain_active(&f.admin, target, true).unwrap();
    for address in addresses {
        f.core.deliver_local(vec![address.into()], MESSAGE).unwrap();
    }
    let bob = f.core.login("bob@example.net", PASSWORD).unwrap();
    let inbox = f.core.mailboxes(&bob, account).unwrap()[0].id;
    assert_eq!(f.core.mailbox_status(&bob, inbox).unwrap().messages, 3);
}

#[test]
fn upgrading_schema_seven_preserves_explicit_routing_and_preferences() {
    let f = setup(0, 0);
    f.core
        .create_alias(&f.admin, f.domain, "help", f.account)
        .unwrap();
    f.core.set_preferred_locale(&f.user, Some("ja")).unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_sending_limit_columns(&db);
    remove_app_password_schema(&db);
    db.execute_batch("DROP TABLE login_history; DROP TABLE catch_all; ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=7;")
        .unwrap();
    drop(db);

    let migrated = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(migrated.catch_all(&f.admin, f.domain).unwrap(), None);
    assert_eq!(
        migrated.preferred_locale(&f.user).unwrap().as_deref(),
        Some("ja")
    );
    migrated
        .deliver_local(vec!["help@example.com".into()], MESSAGE)
        .unwrap();
    migrated.check_sender(&f.user, "help@example.com").unwrap();
    assert_eq!(
        migrated.entries(&f.user, f.mailbox, 0, 10).unwrap().len(),
        1
    );
    assert!(matches!(
        migrated.check_local_recipient("other@example.com"),
        Err(Error::Missing)
    ));
}

#[test]
fn password_rotation_fences_outstanding_verifications_and_revokes_sessions() {
    let f = setup(0, 0);
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let core = MailCore::new(store.clone());
    let concurrent = core.login("admin@example.com", PASSWORD).unwrap();
    let username = "admin@example.com";
    let (principal, old_verifier) = store
        .transaction(move |db| db.credential(username))
        .unwrap();
    core.change_password(&f.user, PASSWORD, "updated passphrase")
        .unwrap();
    for session in [&concurrent, &f.user] {
        assert!(matches!(
            core.own_account(session),
            Err(Error::Authentication)
        ));
    }
    let stale = SessionToken::generate();
    let digest = stale.digest();
    assert!(matches!(
        store.transaction(move |db| db.issue(
            principal,
            &old_verifier,
            &digest,
            rmail_core::SessionSource::Web,
            None
        )),
        Err(Error::Authentication)
    ));
    assert!(matches!(
        core.own_account(&stale),
        Err(Error::Authentication)
    ));
    assert!(core.is_server_admin(&f.admin).unwrap());
    core.login(username, "updated passphrase").unwrap();
}

#[test]
fn migration_keeps_live_legacy_sessions_and_discards_expired_credentials() {
    let f = setup(0, 0);
    drop(f.core);
    let expired = SessionToken::generate();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_sending_limit_columns(&db);
    remove_app_password_schema(&db);
    db.execute_batch("DROP TABLE login_history; ALTER TABLE sessions RENAME TO newer_sessions;
        CREATE TABLE sessions(digest BLOB PRIMARY KEY, principal INTEGER NOT NULL REFERENCES principals, expires INTEGER NOT NULL);
        INSERT INTO sessions SELECT digest,principal,expires FROM newer_sessions;
        DROP TABLE newer_sessions;
        CREATE INDEX sessions_principal ON sessions(principal);
        ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=8;").unwrap();
    db.execute(
        "INSERT INTO sessions SELECT ?1,principal,unixepoch()-1 FROM sessions WHERE digest=?2",
        rusqlite::params![expired.digest(), f.user.digest()],
    )
    .unwrap();
    drop(db);
    let migrated = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let old = migrated.active_sessions(&f.user, 0, 10).unwrap().items;
    assert_eq!(old.len(), 1);
    assert!(old[0].current && old[0].created.is_none() && old[0].source == "unknown");
    assert!(matches!(
        migrated.own_account(&expired),
        Err(Error::Authentication)
    ));
    let next = migrated.login("admin@example.com", PASSWORD).unwrap();
    migrated.revoke_session(&next, old[0].id).unwrap();
    assert!(matches!(
        migrated.own_account(&f.user),
        Err(Error::Authentication)
    ));
    let remaining = migrated.active_sessions(&next, 0, 10).unwrap().items;
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].current && remaining[0].id > old[0].id);
}

#[test]
fn login_history_retains_only_the_latest_hundred_per_principal() {
    let f = setup(0, 0);
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let core = MailCore::new(store.clone());
    let digest = f.user.digest();
    store
        .transaction(move |db| {
            let principal = db.principal(&digest)?;
            for _ in 0..105 {
                db.record_login(principal, rmail_core::SessionSource::Imap, false, None)?;
            }
            Ok(())
        })
        .unwrap();
    let events = core.login_history(&f.user, 0, 200).unwrap();
    assert_eq!(events.items.len(), 100);
    assert!(events.next.is_none());
    assert!(
        events
            .items
            .iter()
            .all(|e| e.source == "imap" && !e.success)
    );
    assert!(events.items.windows(2).all(|w| w[0].id > w[1].id));
    let other = core.login_history(&f.admin, 0, 100).unwrap();
    assert_eq!(other.items.len(), 1);
    assert!(other.items[0].success);
}

#[test]
fn issuing_sessions_reclaims_expired_rows_in_bounded_batches() {
    let f = setup(0, 0);
    let path = f.dir.path().join("database/mailserver.db");
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let db = Connection::open(path).unwrap();
    db.execute_batch("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<35)
        INSERT INTO sessions(digest,principal,expires,source)
        SELECT randomblob(32), (SELECT id FROM principals WHERE login='root'), unixepoch()-1,'unknown' FROM n;").unwrap();
    let core = MailCore::new(store);
    assert_eq!(
        core.active_sessions(&f.admin, 0, 200).unwrap().items.len(),
        1
    );
    for remaining in [3, 0] {
        core.login("root", PASSWORD).unwrap();
        let expired: i64 = db
            .query_row(
                "SELECT count(*) FROM sessions WHERE expires<=unixepoch()",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(expired, remaining);
    }
}

fn remove_tables_after_schema_18(db: &Connection) {
    db.execute_batch(
        "ALTER TABLE delivery_queue DROP COLUMN failure_status; DROP TABLE draft_attachments; DROP TABLE message_search; DROP TABLE search_documents;",
    )
    .unwrap();
}

fn remove_sending_limit_columns(db: &Connection) {
    remove_tables_after_schema_18(db);
    db.execute_batch("DROP TABLE sender_rules; DROP TABLE account_signatures; DROP TABLE web_drafts; DROP TABLE domain_dns")
        .unwrap();
    for table in ["domains", "accounts"] {
        for column in ["daily_limit", "send_day", "sent"] {
            db.execute_batch(&format!("ALTER TABLE {table} DROP COLUMN {column}"))
                .unwrap();
        }
    }
}

#[test]
fn domain_sending_budget_is_shared_atomic_and_resets_on_a_new_utc_day() {
    use rmail_core::QuotaTarget;
    let f = setup(0, 0);
    let other = f
        .core
        .create_account(&f.admin, f.domain, "second", PASSWORD, 0)
        .unwrap();
    let other_user = f.core.login("second@example.com", PASSWORD).unwrap();
    f.core
        .set_quota(&f.admin, QuotaTarget::Domain(f.domain), None, Some(1))
        .unwrap();
    let send = |session: &SessionToken, sender: &str| {
        f.core.submit(
            session,
            sender,
            vec!["elsewhere@remote.test".into()],
            format!("From: {sender}\r\n\r\nBody\r\n").as_bytes(),
        )
    };
    std::thread::scope(|scope| {
        let a = scope.spawn(|| send(&f.user, "admin@example.com"));
        let b = scope.spawn(|| send(&other_user, "second@example.com"));
        let results = [a.join().unwrap(), b.join().unwrap()];
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Err(Error::SendingLimit)))
                .count(),
            1
        );
    });
    let accounts = f
        .core
        .domain_accounts(&f.admin, f.domain, 0, 10)
        .unwrap()
        .items;
    assert_eq!(accounts.iter().map(|a| a.sent_today).sum::<i64>(), 1);
    assert_eq!(f.core.queue_entries(&f.admin, 0, 10).unwrap().len(), 1);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "UPDATE accounts SET send_day=send_day-1; UPDATE domains SET send_day=send_day-1;",
    )
    .unwrap();
    assert_eq!(
        f.core.managed_domains(&f.admin, 0, 10).unwrap().items[0].sent_today,
        0
    );
    f.core
        .set_quota(&f.admin, QuotaTarget::Account(other), None, Some(1))
        .unwrap();
    send(&other_user, "second@example.com").unwrap();
    assert_eq!(f.core.queue_entries(&f.admin, 0, 10).unwrap().len(), 2);
}

#[test]
fn failed_local_submission_preserves_budget_and_success_charges_unique_recipients() {
    use rmail_core::QuotaTarget;
    let f = setup(0, 0);
    let address = "admin@example.com";
    let message = b"From: admin@example.com\r\n\r\nBody\r\n";
    f.core
        .set_quota(&f.admin, QuotaTarget::Account(f.account), Some(1), Some(2))
        .unwrap();
    let submit = || {
        f.core.submit(
            &f.user,
            address,
            vec![address.into(), address.into(), "remote@example.net".into()],
            &message[..],
        )
    };
    assert!(matches!(submit(), Err(Error::Quota)));
    let usage = || {
        f.core
            .domain_accounts(&f.admin, f.domain, 0, 1)
            .unwrap()
            .items
            .pop()
            .unwrap()
    };
    assert_eq!(usage().sent_today, 0);
    assert!(f.core.queue_entries(&f.admin, 0, 1).unwrap().is_empty());
    f.core
        .set_quota(&f.admin, QuotaTarget::Account(f.account), Some(0), None)
        .unwrap();
    submit().unwrap();
    assert_eq!(usage().sent_today, 2);
    assert_eq!(usage().daily_limit, 2);
    assert_eq!(f.core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(), 1);
    assert_eq!(f.core.queue_entries(&f.admin, 0, 10).unwrap().len(), 1);
    assert!(matches!(submit(), Err(Error::SendingLimit)));
    assert_eq!(f.core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(), 1);
}

#[test]
fn maintenance_storage_lock_is_distinct_from_running_status() {
    use rmail_system::{RunningServer, ServerStatus, server_status};
    let f = setup(0, 0);
    assert!(doctor(f.dir.path()).is_err());
    assert!(matches!(
        server_status(f.dir.path()).unwrap(),
        ServerStatus::Stopped
    ));
    let running = RunningServer::mark(f.dir.path()).unwrap();
    assert!(matches!(
        server_status(f.dir.path()).unwrap(),
        ServerStatus::Running
    ));
    drop(running);
    assert!(matches!(
        server_status(f.dir.path()).unwrap(),
        ServerStatus::Stopped
    ));
}

#[test]
fn scheduled_dns_retries_persist_and_stale_workers_cannot_publish() {
    use rmail_core::{DnsSettings, VerificationStatus};
    let f = setup(0, 0);
    let config = DnsSettings {
        hostname: "mail.example.com".into(),
        ipv4: None,
        ipv6: None,
        ipv6_confirmed: false,
    };
    f.core.set_dns_settings(&f.admin, f.domain, config).unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let due = || {
        db.execute(
            "UPDATE dns_schedule SET due_at=0 WHERE domain=?",
            [f.domain],
        )
        .unwrap()
    };
    assert!(f.core.next_dns_check().unwrap().is_none());
    due();
    let (stale, records) = f.core.next_dns_check().unwrap().unwrap();
    assert!(f.core.next_dns_check().unwrap().is_none());
    let good = vec![VerificationStatus::Verified.into(); records.len()];
    let bad = vec![VerificationStatus::Unreachable.into(); records.len()];
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert!(core.next_dns_check().unwrap().is_none());
    for seconds in [60, 120, 240, 480, 960, 1920, 3600, 3600] {
        due();
        let (lease, expected) = core.next_dns_check().unwrap().unwrap();
        core.finish_dns_check(lease, expected, bad.clone()).unwrap();
        let interval: i64 = db
            .query_row(
                "SELECT due_at-checked_at FROM dns_schedule JOIN dns_verification USING(domain)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!((seconds - 1..=seconds + 1).contains(&interval));
    }
    core.finish_dns_check(stale, records.clone(), good.clone())
        .unwrap();
    assert_eq!(
        core.dns_plan(&f.admin, f.domain)
            .unwrap()
            .verification
            .unwrap()
            .results,
        bad
    );
    due();
    let (lease, expected) = core.next_dns_check().unwrap().unwrap();
    core.save_dns_verification(&f.admin, f.domain, records, good.clone())
        .unwrap();
    core.finish_dns_check(lease, expected, bad).unwrap();
    assert_eq!(
        core.dns_plan(&f.admin, f.domain)
            .unwrap()
            .verification
            .unwrap()
            .results,
        good
    );
    let interval: i64 = db.query_row("SELECT due_at-checked_at FROM dns_schedule JOIN dns_verification USING(domain) WHERE failures=0", [], |row|row.get(0)).unwrap();
    assert!((21599..=21601).contains(&interval));
    core.set_domain_active(&f.admin, f.domain, false).unwrap();
    due();
    assert!(core.next_dns_check().unwrap().is_none());
}

#[test]
fn simultaneous_dns_claims_isolate_domains_and_their_retry_windows() {
    use rmail_core::{DnsSettings, VerificationStatus};
    let f = setup(0, 0);
    let other = f.core.create_domain(&f.admin, "example.net", 0).unwrap();
    for domain in [f.domain, other] {
        f.core
            .set_dns_settings(
                &f.admin,
                domain,
                DnsSettings {
                    hostname: "mail.example.com".into(),
                    ipv4: None,
                    ipv6: None,
                    ipv6_confirmed: false,
                },
            )
            .unwrap();
    }
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("UPDATE dns_schedule SET due_at=0", []).unwrap();
    let start = std::sync::Barrier::new(2);
    let claim = || {
        start.wait();
        f.core.next_dns_check().unwrap().unwrap()
    };
    let (first, second) = std::thread::scope(|threads| {
        let first = threads.spawn(claim);
        let second = claim();
        (first.join().unwrap(), second)
    });
    assert_ne!(first.0.domain, second.0.domain);
    assert!(f.core.next_dns_check().unwrap().is_none());
    for ((lease, records), status) in [
        (second, VerificationStatus::Verified),
        (first, VerificationStatus::Unreachable),
    ] {
        let domain = lease.domain;
        let count = records.len();
        f.core
            .finish_dns_check(lease, records, vec![status.into(); count])
            .unwrap();
        let (failures, interval): (i64,i64) = db.query_row(
            "SELECT failures,due_at-checked_at FROM dns_schedule JOIN dns_verification USING(domain) WHERE domain=?",
            [domain], |row| Ok((row.get(0)?, row.get(1)?))).unwrap();
        let (expected_failures, delay) = if status == VerificationStatus::Verified {
            (0, 21600)
        } else {
            (1, 60)
        };
        assert_eq!(failures, expected_failures);
        assert!((delay - 1..=delay + 1).contains(&interval));
    }
}

#[test]
fn dns_verification_survives_restart_and_expires_when_expected_records_change() {
    use rmail_core::{DnsSettings, RecordCheck, RecordConflict, VerificationStatus};
    let f = setup(0, 0);
    let config = DnsSettings {
        hostname: "mail.example.com".into(),
        ipv4: Some("8.8.8.8".parse().unwrap()),
        ipv6: None,
        ipv6_confirmed: false,
    };
    let plan = f
        .core
        .set_dns_settings(&f.admin, f.domain, config.clone())
        .unwrap();
    assert!(plan.verification.is_none());
    let results: Vec<RecordCheck> = vec![
        RecordConflict::AdditionalAddress.into(),
        VerificationStatus::Verified.into(),
        VerificationStatus::Unreachable.into(),
    ];
    assert!(matches!(
        f.core
            .save_dns_verification(&f.user, f.domain, plan.records.clone(), results.clone()),
        Err(Error::Denied)
    ));
    let time = f
        .core
        .save_dns_verification(&f.admin, f.domain, plan.records.clone(), results.clone())
        .unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let stored = core
        .dns_plan(&f.admin, f.domain)
        .unwrap()
        .verification
        .unwrap();
    assert_eq!(stored.checked_at, time);
    assert_eq!(stored.results, results);
    let other = core.create_domain(&f.admin, "example.net", 0).unwrap();
    assert!(
        core.set_dns_settings(&f.admin, other, config.clone())
            .unwrap()
            .verification
            .is_none()
    );
    assert!(
        core.set_dns_settings(&f.admin, f.domain, config.clone())
            .unwrap()
            .verification
            .is_some()
    );
    let changed = DnsSettings {
        hostname: "mx.example.net".into(),
        ..config.clone()
    };
    assert!(
        core.set_dns_settings(&f.admin, f.domain, changed)
            .unwrap()
            .verification
            .is_none()
    );
    assert!(matches!(
        core.save_dns_verification(&f.admin, f.domain, plan.records, results),
        Err(Error::Conflict)
    ));
    assert!(
        core.set_dns_settings(&f.admin, f.domain, config)
            .unwrap()
            .verification
            .is_none()
    );
}

#[test]
fn domain_dns_survives_restart_and_exports_only_local_records() {
    use rmail_core::DnsSettings;
    let f = setup(0, 0);
    let mut s = DnsSettings {
        hostname: "Mx.Example.COM.".into(),
        ipv4: Some("8.8.8.8".parse().unwrap()),
        ipv6: Some("2606:4700::1".parse().unwrap()),
        ipv6_confirmed: false,
    };
    assert!(
        f.core
            .dns_plan(&f.admin, f.domain)
            .unwrap()
            .records
            .is_empty()
    );
    assert!(matches!(
        f.core.set_dns_settings(&f.user, f.domain, s.clone()),
        Err(Error::Denied)
    ));
    let plan = f
        .core
        .set_dns_settings(&f.admin, f.domain, s.clone())
        .unwrap();
    let key = &plan.records[2];
    let txt = format!(
        "{} IN TXT \"{}\"\n",
        key.relative_name.as_ref().unwrap(),
        key.value
    );
    let first_key = key.value.clone();
    assert_eq!(
        plan.zone_file().unwrap(),
        "$ORIGIN example.com.\n$TTL 3600\nmx IN A 8.8.8.8\n@ IN MX 10 mx.example.com.\n".to_owned()
            + &txt
    );
    let other = f.core.create_domain(&f.admin, "example.net", 0).unwrap();
    assert!(plan.active);
    f.core.set_domain_active(&f.admin, other, false).unwrap();
    s.ipv6_confirmed = true;
    let other_plan = f.core.set_dns_settings(&f.admin, other, s.clone()).unwrap();
    assert!(!other_plan.active);
    let expected_key = &other_plan.records[3];
    assert_ne!(expected_key.value, first_key);
    for address in ["127.0.0.1", "100.64.0.2", "192.0.2.1", "224.1.2.3"] {
        s.ipv4 = Some(address.parse().unwrap());
        assert!(matches!(
            f.core.set_dns_settings(&f.admin, other, s.clone()),
            Err(Error::InvalidPublicIpv4)
        ));
    }
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let domains = core.managed_domains(&f.admin, 0, 10).unwrap().items;
    assert_eq!(domains.len(), 2);
    assert!(
        domains
            .iter()
            .all(|d| d.mail_hostname.as_deref() == Some("mx.example.com"))
    );
    let plan = core.dns_plan(&f.admin, other).unwrap();
    assert!(!plan.active);
    core.set_domain_active(&f.admin, other, true).unwrap();
    assert!(core.dns_plan(&f.admin, other).unwrap().active);
    assert_eq!(plan.records.len(), 4);
    assert_eq!(plan.records[3].value, expected_key.value);
    assert_eq!(plan.records[1].kind, "AAAA");
    assert!(plan.records[1].relative_name.is_none());
    assert_eq!(
        plan.zone_file().unwrap(),
        format!(
            "$ORIGIN example.net.\n$TTL 3600\n; Publish in host zone: mx.example.com. IN A 8.8.8.8\n; Publish in host zone: mx.example.com. IN AAAA 2606:4700::1\n@ IN MX 10 mx.example.com.\n{} IN TXT \"{}\"\n",
            expected_key.relative_name.as_ref().unwrap(),
            expected_key.value
        )
    );
}

#[test]
fn legacy_private_ipv4_is_editable_and_excluded_from_dns_publication() {
    let f = setup(0, 0);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("INSERT INTO domain_dns(domain,hostname,ipv4,ipv6,ipv6_confirmed) VALUES(?, 'mx.example.com','192.168.1.10','2606:4700::1',1)", [f.domain]).unwrap();
    let plan = f.core.dns_plan(&f.admin, f.domain).unwrap();
    let mut config = plan.settings.clone().unwrap();
    assert_eq!(config.ipv4.unwrap().to_string(), "192.168.1.10");
    assert_eq!(config.published_addresses().count(), 1);
    let zone = plan.zone_file().unwrap();
    assert!(!zone.contains("192.168.1.10"));
    assert!(zone.contains("mx IN AAAA 2606:4700::1"));
    config.ipv4 = Some("8.8.8.8".parse().unwrap());
    let corrected = f.core.set_dns_settings(&f.admin, f.domain, config).unwrap();
    assert!(corrected.zone_file().unwrap().contains("mx IN A 8.8.8.8"));
}

#[test]
fn legacy_6bone_setting_remains_editable_without_publishing_an_address_record() {
    let f = setup(0, 0);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("INSERT INTO domain_dns(domain,hostname,ipv6,ipv6_confirmed) VALUES(?, 'mail.example.com','3ffe::1',1)", [f.domain]).unwrap();
    let plan = f.core.dns_plan(&f.admin, f.domain).unwrap();
    let mut config = plan.settings.clone().unwrap();
    assert_eq!(config.ipv6.unwrap().to_string(), "3ffe::1");
    assert!(!config.ipv6_confirmed);
    assert!(!plan.zone_file().unwrap().contains("AAAA"));
    config.ipv6 = Some("2606:4700::1".parse().unwrap());
    config.ipv6_confirmed = true;
    let plan = f.core.set_dns_settings(&f.admin, f.domain, config).unwrap();
    assert!(
        plan.zone_file()
            .unwrap()
            .contains("mail IN AAAA 2606:4700::1")
    );
}

#[test]
fn doctor_identifies_each_domain_with_a_swapped_dkim_key() {
    let f = setup(0, 0);
    let second = f.core.create_domain(&f.admin, "example.net", 0).unwrap();
    for domain in [f.domain, second] {
        f.core
            .set_dns_settings(
                &f.admin,
                domain,
                rmail_core::DnsSettings {
                    hostname: "mail.example.com".into(),
                    ipv4: None,
                    ipv6: None,
                    ipv6_confirmed: false,
                },
            )
            .unwrap();
    }
    drop(f.core);
    assert!(
        doctor(f.dir.path())
            .unwrap()
            .invalid_dkim_domains
            .is_empty()
    );
    let mut paths = fs::read_dir(f.dir.path().join("keys"))
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let first = paths.next().unwrap();
    let second = paths.next().unwrap();
    assert!(paths.next().is_none());
    let temporary = f.dir.path().join("swap");
    fs::rename(&first, &temporary).unwrap();
    fs::rename(&second, &first).unwrap();
    fs::rename(temporary, second).unwrap();
    assert_eq!(
        doctor(f.dir.path()).unwrap().invalid_dkim_domains,
        ["example.com", "example.net"]
    );
}

#[test]
fn dkim_public_record_matches_private_identity_and_detects_lost_keys() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};
    let f = setup(0, 0);
    let settings = rmail_core::DnsSettings {
        hostname: "mx.example.com".into(),
        ipv4: None,
        ipv6: None,
        ipv6_confirmed: false,
    };
    let plan = f
        .core
        .set_dns_settings(&f.admin, f.domain, settings.clone())
        .unwrap();
    let text = &plan.records.last().unwrap().value;
    let public = STANDARD
        .decode(text.strip_prefix("v=DKIM1; k=ed25519; p=").unwrap())
        .unwrap();
    let mut files = fs::read_dir(f.dir.path().join("keys")).unwrap();
    let path = files.next().unwrap().unwrap().path();
    assert!(files.next().is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
    }
    let key = Ed25519KeyPair::from_pkcs8(&fs::read(&path).unwrap()).unwrap();
    let input = b"key consistency test";
    UnparsedPublicKey::new(&ED25519, public)
        .verify(input, key.sign(input).as_ref())
        .unwrap();
    fs::remove_file(&path).unwrap();
    assert!(matches!(
        f.core.set_dns_settings(&f.admin, f.domain, settings),
        Err(Error::Integrity)
    ));
    assert!(!path.exists());
    assert!(matches!(
        f.core.dns_plan(&f.admin, f.domain),
        Err(Error::Integrity)
    ));
}

#[test]
fn webmail_lists_newest_first_and_keeps_oversized_headers_accessible() {
    let f = setup(0, 0);
    let first = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let huge = vec![b'x'; 256 * 1024 + 1];
    let second = f.core.append(&f.user, f.mailbox, huge.as_slice()).unwrap();
    let page = f.core.message_list(&f.user, f.mailbox, 0, 1).unwrap();
    assert_eq!(page.next, Some(second));
    assert_eq!(page.items[0].entry.uid, second);
    assert!(page.items[0].subject.is_none());
    let last = f.core.message_list(&f.user, f.mailbox, second, 1).unwrap();
    assert_eq!(last.next, None);
    assert_eq!(last.items[0].entry.uid, first);
    assert_eq!(last.items[0].subject.as_deref(), Some("안녕"));
}

#[test]
fn webmail_preview_decodes_mime_text_and_bounds_original_size() {
    let f = setup(0, 0);
    let mime = b"Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n7JWI64WV";
    let uid = f.core.append(&f.user, f.mailbox, mime.as_slice()).unwrap();
    assert_eq!(
        f.core
            .message_text(&f.user, f.mailbox, uid)
            .unwrap()
            .as_deref(),
        Some("안녕")
    );
    assert!(matches!(
        f.core.message_text(&f.admin, f.mailbox, uid),
        Err(Error::Denied)
    ));
    let original = vec![b'x'; 1024 * 1024 + 1];
    let large = f
        .core
        .append(&f.user, f.mailbox, original.as_slice())
        .unwrap();
    assert!(
        f.core
            .message_text(&f.user, f.mailbox, large)
            .unwrap()
            .is_none()
    );
}

#[test]
fn draft_quota_delta_rolls_back_and_discard_releases_bytes() {
    use rmail_core::DraftContent;
    let content = |text: &str| DraftContent {
        from: String::new(),
        plain_text: true,
        references: vec![],
        to: String::new(),
        cc: String::new(),
        bcc: String::new(),
        subject: String::new(),
        markdown: text.into(),
    };
    for (account_limit, domain_limit) in [(10, 0), (0, 10)] {
        let f = setup(account_limit, domain_limit);
        let draft = f.core.save_draft(&f.user, None, content("편지")).unwrap();
        let key = Some((draft.id, draft.revision));
        assert!(matches!(
            f.core.save_draft(&f.user, key, content("01234567890")),
            Err(Error::Quota)
        ));
        assert_eq!(
            f.core.draft(&f.user, draft.id).unwrap().content.markdown,
            "편지"
        );
        let mut d = f.core.save_draft(&f.user, key, content("x")).unwrap();
        assert_eq!(f.core.server_statistics(&f.admin).unwrap().mailbox_bytes, 1);
        d = f
            .core
            .save_draft(&f.user, Some((d.id, d.revision)), content("0123456789"))
            .unwrap();
        assert_eq!(
            f.core.server_statistics(&f.admin).unwrap().mailbox_bytes,
            10
        );
        f.core.discard_draft(&f.user, d.id, d.revision).unwrap();
        assert_eq!(f.core.server_statistics(&f.admin).unwrap().mailbox_bytes, 0);
    }
}

#[test]
fn draft_submission_rolls_back_failed_routes_and_enqueues_once() {
    use rmail_core::DraftContent;
    let f = setup(0, 0);
    let content = |to: &str| DraftContent {
        from: String::new(),
        plain_text: false,
        references: vec![],
        to: to.into(),
        cc: String::new(),
        bcc: String::new(),
        subject: "Report".into(),
        markdown: "**Hello**".into(),
    };
    let draft = f
        .core
        .save_draft(&f.user, None, content("absent@example.com"))
        .unwrap();
    let sent = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Sent")
        .unwrap()
        .id;
    assert!(matches!(
        f.core.send_draft(&f.user, draft.id, 1),
        Err(Error::Missing)
    ));
    assert_eq!(f.core.draft(&f.user, draft.id).unwrap().revision, 1);
    assert_eq!(f.core.mailbox_status(&f.user, sent).unwrap().messages, 0);
    let changed = f
        .core
        .save_draft(&f.user, Some((draft.id, 1)), content("outside@example.net"))
        .unwrap();
    f.core
        .send_draft(&f.user, changed.id, changed.revision)
        .unwrap();
    assert!(matches!(
        f.core.send_draft(&f.user, changed.id, changed.revision),
        Err(Error::Missing)
    ));
    assert_eq!(f.core.mailbox_status(&f.user, sent).unwrap().messages, 1);
    let queue = f.core.queue_entries(&f.admin, 0, 10).unwrap();
    assert_eq!(queue.len(), 1);
    assert_eq!(queue[0].recipient, "outside@example.net");
}

#[test]
fn webmail_size_failure_notice_identifies_only_the_rejected_recipient() {
    use rmail_core::{DeliveryOutcome, DraftContent};
    let f = setup(0, 0);
    let draft = f
        .core
        .save_draft(
            &f.user,
            None,
            DraftContent {
                to: "first@remote.test, second@remote.test".into(),
                subject: "Photos".into(),
                markdown: "Attached.".into(),
                ..Default::default()
            },
        )
        .unwrap();
    f.core
        .send_draft(&f.user, draft.id, draft.revision)
        .unwrap();
    for _ in 0..2 {
        let job = f.core.claim_delivery().unwrap().unwrap();
        let outcome = if job.recipient == "first@remote.test" {
            DeliveryOutcome::PermanentWithStatus {
                code: Some(552),
                subject: 3,
                detail: 4,
            }
        } else {
            DeliveryOutcome::Delivered(250)
        };
        f.core.finish_delivery(job, outcome).unwrap();
    }
    f.core.report_delivery_failure("mail.example.com").unwrap();
    f.core.report_delivery_failure("mail.example.com").unwrap();
    let entries = f.core.entries(&f.user, f.mailbox, 0, 5).unwrap();
    assert_eq!(entries.len(), 1);
    let mut report = String::new();
    f.core
        .open(&f.user, f.mailbox, entries[0].uid)
        .unwrap()
        .read_to_string(&mut report)
        .unwrap();
    assert!(report.contains("The message is too large for the destination mail system."));
    assert!(report.contains("Final-Recipient: rfc822; first@remote.test\r\nAction: failed\r\nStatus: 5.3.4\r\nDiagnostic-Code: smtp; 552"));
    assert!(!report.contains("second@remote.test"));
}

#[test]
fn webmail_preserves_quoted_recipients_from_reply_through_delivery() {
    let f = setup(0, 0);
    let original = b"From: Author <\"last,first\"@outside.test>\r\nCc: Team <\"team,west\"@outside.test>\r\nSubject: Quoted\r\n\r\nHello";
    let uid = f
        .core
        .append(&f.user, f.mailbox, original.as_slice())
        .unwrap();
    let mut draft = f.core.reply(&f.user, f.mailbox, uid, true).unwrap();
    assert_eq!(draft.content.to, r#""last,first"@outside.test"#);
    assert_eq!(draft.content.cc, r#""team,west"@outside.test"#);
    draft.content.to.push_str(", admin@example.com");
    draft.content.bcc = r#""hidden\",west"@outside.test"#.into();
    let draft = f
        .core
        .save_draft(&f.user, Some((draft.id, draft.revision)), draft.content)
        .unwrap();
    f.core
        .send_draft(&f.user, draft.id, draft.revision)
        .unwrap();
    let mut recipients: Vec<_> = f
        .core
        .queue_entries(&f.admin, 0, 10)
        .unwrap()
        .into_iter()
        .map(|entry| entry.recipient)
        .collect();
    recipients.sort();
    assert_eq!(
        recipients,
        [
            r#""hidden\",west"@outside.test"#,
            r#""last,first"@outside.test"#,
            r#""team,west"@outside.test"#
        ]
    );
    let entries = f.core.entries(&f.user, f.mailbox, 0, 10).unwrap();
    assert_eq!(entries.len(), 2);
    let mut message = String::new();
    f.core
        .open(&f.user, f.mailbox, entries.last().unwrap().uid)
        .unwrap()
        .read_to_string(&mut message)
        .unwrap();
    assert!(message.contains(r#""last,first"@outside.test"#));
    assert!(message.contains(r#""team,west"@outside.test"#));
    assert!(!message.contains("hidden"));
}

#[test]
fn full_database_check_detects_missing_index_entries() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("index-test.db");
    let db = Connection::open(&path).unwrap();
    // Construct an inconsistent index in an isolated fixture: its stored entries
    // cover positive values, while its schema now selects negative values.
    db.execute_batch("CREATE TABLE sample (v INTEGER);
        INSERT INTO sample VALUES (1),(-1);
        CREATE INDEX sample_values ON sample(v) WHERE v>0;
        PRAGMA writable_schema=ON;
        UPDATE sqlite_schema SET sql='CREATE INDEX sample_values ON sample(v) WHERE v<0' WHERE name='sample_values';
        PRAGMA writable_schema=OFF;").unwrap();
    drop(db);
    let db = Connection::open(&path).unwrap();
    validate_database(&db, DatabaseCheck::Quick).unwrap();
    assert!(validate_database(&db, DatabaseCheck::Full).is_err());
}

#[test]
fn backup_reports_the_tables_in_a_broken_reference() {
    let f = setup(0, 0);
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let destination = work.path().join("restore");
    backup(f.dir.path(), &snapshot).unwrap();
    drop(f.core);
    for directory in [f.dir.path(), &snapshot] {
        let db = Connection::open(directory.join("database/mailserver.db")).unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        db.execute(
            "UPDATE entries SET original='missing-original' WHERE mailbox=? AND uid=?",
            rusqlite::params![f.mailbox, uid],
        )
        .unwrap();
    }
    for error in [
        doctor(f.dir.path()).unwrap_err(),
        backup(f.dir.path(), &destination).unwrap_err(),
        verify_backup(&snapshot).unwrap_err(),
        restore(&snapshot, &destination).unwrap_err(),
    ] {
        assert_eq!(
            error.to_string(),
            "Missing reference from entries to originals"
        );
        assert!(matches!(
            backup::operation_error(error.as_ref(), Error::Storage),
            Error::Integrity
        ));
    }
    assert!(!destination.exists());
}

#[test]
fn backup_restore_and_doctor_reject_inconsistent_mailbox_uid_counters() {
    let f = setup(0, 0);
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    drop(f.core);
    // Assigning u32::MAX leaves the allocator one past the final usable UID.
    Connection::open(f.dir.path().join("database/mailserver.db"))
        .unwrap()
        .execute(
            "UPDATE mailboxes SET next_uid=4294967296 WHERE id=?",
            [f.mailbox],
        )
        .unwrap();
    doctor(f.dir.path()).unwrap();
    let uid = i64::from(uid);
    for (next, recent) in [
        (uid, 1),
        (uid + 1, uid + 2),
        (uid + 1, 0),
        (4_294_967_297, 1),
    ] {
        for root in [f.dir.path(), &snapshot] {
            let db = Connection::open(root.join("database/mailserver.db")).unwrap();
            db.execute(
                "UPDATE mailboxes SET next_uid=?,first_recent_uid=? WHERE id=?",
                rusqlite::params![next, recent, f.mailbox],
            )
            .unwrap();
        }
        for error in [
            doctor(f.dir.path()).unwrap_err(),
            backup(f.dir.path(), &restored).unwrap_err(),
            verify_backup(&snapshot).unwrap_err(),
            restore(&snapshot, &restored).unwrap_err(),
        ] {
            assert!(
                error
                    .to_string()
                    .contains(&format!("Invalid UID counters for mailbox {}", f.mailbox)),
                "{error}"
            );
        }
        assert!(!restored.exists());
    }
}

#[test]
fn invalid_queue_metadata_cannot_be_started_backed_up_or_restored() {
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["remote@example.net".into()],
            b"From: admin@example.com\r\n\r\nbody\r\n".as_slice(),
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let dest = work.path().join("destination");
    // A snapshot taken during an actual attempt must be recoverable.
    backup(f.dir.path(), &snapshot).unwrap();
    verify_backup(&snapshot).unwrap();
    let recovered_dir = work.path().join("recovered");
    restore(&snapshot, &recovered_dir).unwrap();
    let recovered = MailCore::new(LocalStore::start(&recovered_dir).unwrap());
    let resumed = recovered.claim_delivery().unwrap().unwrap();
    assert_eq!(resumed.id, job.id);
    assert_eq!(resumed.attempt, job.attempt + 1);
    assert_eq!(resumed.recipient, job.recipient);
    drop(recovered);
    drop(f.core);
    for change in [
        "attempts=-1",
        "attempts=4294967296",
        "attempts=0",
        "due='invalid'",
        "last_code=65536",
        "reported=2",
        "report_due=1",
        "last_attempt_at=0.5",
    ] {
        for root in [f.dir.path(), &snapshot] {
            let db = Connection::open(root.join("database/mailserver.db")).unwrap();
            db.execute(
                "UPDATE delivery_queue SET attempts=1,due=0,last_code=NULL,reported=0,
                report_due=0,last_attempt_at=NULL WHERE id=?",
                [job.id],
            )
            .unwrap();
            db.execute(
                &format!("UPDATE delivery_queue SET {change} WHERE id=?"),
                [job.id],
            )
            .unwrap();
        }
        let errors = [
            doctor(f.dir.path()).unwrap_err(),
            LocalStore::start(f.dir.path()).err().unwrap(),
            backup(f.dir.path(), &dest).unwrap_err(),
            verify_backup(&snapshot).unwrap_err(),
            restore(&snapshot, &dest).unwrap_err(),
        ];
        for err in errors {
            assert_eq!(
                err.to_string(),
                format!("Invalid delivery metadata for queue job {}", job.id),
                "{change}"
            );
        }
        assert!(!dest.exists());
    }
}

#[test]
fn backup_checks_message_uid_and_flag_representation() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let destination = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    drop(f.core);

    for (uid, flags) in [(1.5, 0.0), (1.0, 32.0), (1.0, 1.5)] {
        for directory in [f.dir.path(), &snapshot] {
            Connection::open(directory.join("database/mailserver.db"))
                .unwrap()
                .execute(
                    "UPDATE entries SET uid=?1, flags=?2 WHERE mailbox=?3",
                    rusqlite::params![uid, flags, f.mailbox],
                )
                .unwrap();
        }
        for error in [
            doctor(f.dir.path()).unwrap_err(),
            backup(f.dir.path(), &destination).unwrap_err(),
            verify_backup(&snapshot).unwrap_err(),
            restore(&snapshot, &destination).unwrap_err(),
        ] {
            assert!(
                error.to_string().contains(&format!(
                    "Invalid message UID or flags in mailbox {}",
                    f.mailbox
                )),
                "{error}"
            );
        }
        assert!(!destination.exists());
    }
}

#[test]
fn backup_checks_draft_quota_against_the_saved_content() {
    let f = setup(0, 0);
    let draft = f
        .core
        .save_draft(
            &f.user,
            None,
            rmail_core::DraftContent {
                from: "admin@example.com".into(),
                to: "one@example.org".into(),
                cc: "two@example.org".into(),
                bcc: "three@example.org".into(),
                subject: "임시 편지".into(),
                markdown: "편지\0📬".into(),
                references: vec!["one@example.net".into(), "two@example.net".into()],
                ..Default::default()
            },
        )
        .unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let destination = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    verify_backup(&snapshot).unwrap();
    drop(f.core);
    for root in [f.dir.path(), &snapshot] {
        let db = Connection::open(root.join("database/mailserver.db")).unwrap();
        db.execute(
            "UPDATE web_drafts SET markdown='changed content' WHERE id=?",
            [draft.id],
        )
        .unwrap();
    }
    for error in [
        doctor(f.dir.path()).unwrap_err(),
        backup(f.dir.path(), &destination).unwrap_err(),
        verify_backup(&snapshot).unwrap_err(),
        restore(&snapshot, &destination).unwrap_err(),
    ] {
        assert_eq!(
            error.to_string(),
            format!("Incorrect storage usage for draft {}", draft.id)
        );
    }
    assert!(!destination.exists());
}

#[test]
fn storage_usage_checks_include_each_copy_and_draft_attachment() {
    let f = setup(0, 0);
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    f.core
        .transfer(
            &f.user,
            f.mailbox,
            f.mailbox,
            vec![uid],
            rmail_core::Transfer::Copy,
        )
        .unwrap();
    let draft = f
        .core
        .save_draft(
            &f.user,
            None,
            rmail_core::DraftContent {
                markdown: "편지".into(),
                ..Default::default()
            },
        )
        .unwrap();
    f.core
        .attach_file(
            &f.user,
            draft.id,
            draft.revision,
            "file.bin".into(),
            vec![0; 37],
        )
        .unwrap();
    let work = tempdir().unwrap();
    let valid = work.path().join("valid");
    backup(f.dir.path(), &valid).unwrap();
    verify_backup(&valid).unwrap();
    drop(f.core);
    let adjust = |root: &Path, table: &str, id: i64, delta: i64| {
        Connection::open(root.join("database/mailserver.db"))
            .unwrap()
            .execute(
                &format!("UPDATE {table} SET used=used+? WHERE id=?"),
                [delta, id],
            )
            .unwrap();
    };
    for (table, entity, id) in [
        ("accounts", "account", f.account),
        ("domains", "domain", f.domain),
    ] {
        for root in [f.dir.path(), &valid] {
            adjust(root, table, id, 1);
        }
        let rejected = work.path().join("rejected");
        for error in [
            doctor(f.dir.path()).unwrap_err(),
            backup(f.dir.path(), &rejected).unwrap_err(),
            verify_backup(&valid).unwrap_err(),
            restore(&valid, &rejected).unwrap_err(),
        ] {
            assert!(
                error
                    .to_string()
                    .contains(&format!("Incorrect storage usage for {entity} {id}")),
                "{error}"
            );
        }
        assert!(!rejected.exists());
        for root in [f.dir.path(), &valid] {
            adjust(root, table, id, -1);
        }
    }
    doctor(f.dir.path()).unwrap();
}

#[test]
fn damaged_snapshot_names_the_original_and_never_publishes_a_partial_restore() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let destination = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    let entry = fs::read_dir(snapshot.join("messages"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let path = entry.path();
    let relative = format!("messages/{}", entry.file_name().to_str().unwrap());
    let original = fs::read(&path).unwrap();
    for missing in [false, true] {
        if missing {
            fs::remove_file(&path).unwrap();
        } else {
            fs::write(&path, &original[..original.len() - 1]).unwrap();
        }
        for error in [
            verify_backup(&snapshot).unwrap_err(),
            restore(&snapshot, &destination).unwrap_err(),
        ] {
            assert!(matches!(
                backup::operation_error(error.as_ref(), Error::Storage),
                Error::Integrity
            ));
            let diagnostic = error.to_string();
            assert!(diagnostic.contains(&relative), "{diagnostic}");
            if !missing {
                assert!(diagnostic.contains(&format!(
                    "has {} bytes, expected {}",
                    original.len() - 1,
                    original.len()
                )));
            }
        }
        assert!(!destination.exists());
        assert_eq!(fs::read_dir(work.path()).unwrap().count(), 1);
    }
    fs::write(&path, original).unwrap();
    verify_backup(&snapshot).unwrap();
    restore(&snapshot, &destination).unwrap();
}

#[test]
fn snapshot_reports_all_affected_dkim_domains_and_preserves_the_destination() {
    let f = setup(0, 0);
    let other = f.core.create_domain(&f.admin, "example.net", 0).unwrap();
    for domain in [f.domain, other] {
        f.core
            .set_dns_settings(
                &f.admin,
                domain,
                rmail_core::DnsSettings {
                    hostname: "mail.example.com".into(),
                    ipv4: None,
                    ipv6: None,
                    ipv6_confirmed: false,
                },
            )
            .unwrap();
    }
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    let mut keys = fs::read_dir(snapshot.join("keys"))
        .unwrap()
        .map(|entry| entry.unwrap().path());
    let missing = keys.next().unwrap();
    let corrupt = keys.next().unwrap();
    let original = fs::read(&corrupt).unwrap();
    let held = work.path().join("held-key");
    fs::rename(&missing, &held).unwrap();
    fs::write(&corrupt, b"invalid test key").unwrap();
    for error in [
        verify_backup(&snapshot).unwrap_err(),
        restore(&snapshot, &restored).unwrap_err(),
    ] {
        let message = error.to_string();
        assert!(
            message.contains("DKIM")
                && message.contains("example.com")
                && message.contains("example.net"),
            "{message}"
        );
        assert!(!message.contains("invalid test key"));
    }
    assert!(!restored.exists());
    assert_eq!(fs::read_dir(work.path()).unwrap().count(), 2);
    fs::rename(held, missing).unwrap();
    fs::write(corrupt, original).unwrap();
    verify_backup(&snapshot).unwrap();
    restore(&snapshot, &restored).unwrap();
}

#[test]
fn snapshot_capacity_failures_keep_their_reason_during_verification() {
    for kind in [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded] {
        assert!(matches!(
            backup::operation_error(&io::Error::from(kind), Error::Integrity),
            Error::StorageFull
        ));
    }
    let sqlite_full =
        rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL), None);
    assert!(matches!(
        backup::operation_error(&sqlite_full, Error::Storage),
        Error::StorageFull
    ));
    assert!(matches!(
        backup::operation_error(&Error::Integrity, Error::Integrity),
        Error::Integrity
    ));
}

#[test]
fn dashboard_backup_requires_a_committed_audit_record() {
    let f = setup(0, 0);
    let id = Uuid::new_v4().to_string();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER unavailable_audit BEFORE INSERT ON admin_events
         BEGIN SELECT RAISE(ABORT, 'test audit write failure'); END;",
    )
    .unwrap();
    assert!(matches!(
        f.core.create_server_backup(&f.admin, &id),
        Err(Error::Storage)
    ));
    assert!(
        !f.dir
            .path()
            .join("backups")
            .join(format!("manual-{id}"))
            .exists()
    );
    assert!(matches!(
        f.core.record_encrypted_backup(&f.admin, None),
        Err(Error::Storage)
    ));
    db.execute_batch("DROP TRIGGER unavailable_audit").unwrap();
    f.core.create_server_backup(&f.admin, &id).unwrap();
    let log = f
        .core
        .audit_events(&f.admin, 0, 5, rmail_core::AuditFilter::default())
        .unwrap();
    assert_eq!(log.items[0].action, "backup_requested");
    assert_eq!(log.items[0].actor, "root");
    assert_eq!(log.items[0].subject, format!("manual-{id}"));
}

#[test]
fn server_backup_verification_accepts_only_visible_direct_children() {
    let f = setup(0, 0);
    for name in [
        "",
        ".",
        "..",
        ".staged",
        "backup/",
        "../outside",
        "outer/inner",
    ] {
        assert!(
            matches!(
                f.core.verify_server_backup(&f.admin, name),
                Err(Error::Invalid)
            ),
            "{name}"
        );
    }
    let directory = f.dir.path().join("backups");
    fs::write(directory.join("notes"), "operator notes").unwrap();
    assert!(matches!(
        f.core.verify_server_backup(&f.admin, "notes"),
        Err(Error::Missing)
    ));
    #[cfg(unix)]
    {
        let external = tempdir().unwrap();
        let sealed = external.path().join("valid");
        backup(f.dir.path(), &sealed).unwrap();
        std::os::unix::fs::symlink(sealed, directory.join("external")).unwrap();
        assert!(matches!(
            f.core.verify_server_backup(&f.admin, "external"),
            Err(Error::Missing)
        ));
    }
}

#[test]
fn queued_message_is_verified_before_smtp_delivery_and_recovers_after_repair() {
    let f = setup(0, 0);
    let message =
        b"From: admin@example.com\r\nSubject: queued integrity\r\n\r\noriginal content\r\n";
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into()],
            &message[..],
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    let path = f.dir.path().join("messages").join(&job.original);
    let original = fs::read(&path).unwrap();
    let mut damaged = original.clone();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(matches!(
        f.core.prepare_delivery(&job),
        Err(Error::Integrity)
    ));
    let id = job.id;
    f.core
        .finish_delivery(job, rmail_core::DeliveryOutcome::Temporary(None))
        .unwrap();
    fs::write(path, original).unwrap();
    f.core.retry_delivery(&f.admin, id).unwrap();
    let retry = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!((retry.id, retry.attempt), (id, 2));
    let (mut file, _) = f.core.prepare_delivery(&retry).unwrap();
    let mut body = Vec::new();
    file.read_to_end(&mut body).unwrap();
    assert!(body.ends_with(message));
}

#[test]
fn doctor_checks_original_digest_without_changing_damaged_mail() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    drop(f.core);
    let path = fs::read_dir(f.dir.path().join("messages"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let mut damaged = MESSAGE.to_vec();
    damaged[0] ^= 1;
    fs::write(&path, &damaged).unwrap();
    assert_eq!(doctor(f.dir.path()).unwrap().damaged_originals, 1);
    assert_eq!(fs::read(&path).unwrap(), damaged);
    fs::write(&path, MESSAGE).unwrap();
    let report = doctor(f.dir.path()).unwrap();
    assert_eq!(
        (report.damaged_originals, report.size_only_originals),
        (0, 0)
    );

    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("UPDATE originals SET sha256=NULL", []).unwrap();
    let report = doctor(f.dir.path()).unwrap();
    assert_eq!(
        (report.damaged_originals, report.size_only_originals),
        (0, 1)
    );
    fs::write(path, []).unwrap();
    let report = doctor(f.dir.path()).unwrap();
    assert_eq!(
        (report.damaged_originals, report.size_only_originals),
        (1, 0)
    );
}

#[test]
fn backup_rejects_same_length_original_damage_before_sealing() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let path = fs::read_dir(f.dir.path().join("messages"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let mut damaged = MESSAGE.to_vec();
    damaged[0] ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(
        backup(f.dir.path(), &snapshot)
            .unwrap_err()
            .to_string()
            .contains("failed SHA-256 verification")
    );
    assert!(!snapshot.exists());
    fs::write(path, MESSAGE).unwrap();
    backup(f.dir.path(), &snapshot).unwrap();
    verify_backup(&snapshot).unwrap();
}

#[test]
fn restore_uses_sealed_bytes_for_missing_original_digests() {
    let f = setup(0, 0);
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("UPDATE originals SET sha256=NULL", []).unwrap();
    drop(db);
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    let original = fs::read_dir(snapshot.join("messages"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name();
    let mut damaged = MESSAGE.to_vec();
    damaged[0] ^= 1;
    fs::write(snapshot.join("messages").join(&original), &damaged).unwrap();
    assert!(
        restore(&snapshot, &restored)
            .unwrap_err()
            .to_string()
            .contains("checksum mismatch")
    );
    assert!(!restored.exists());
    fs::write(snapshot.join("messages").join(&original), MESSAGE).unwrap();
    restore(&snapshot, &restored).unwrap();
    verify_backup(&snapshot).unwrap();
    let health = doctor(&restored).unwrap();
    assert_eq!(
        (health.size_only_originals, health.damaged_originals),
        (0, 0)
    );
    fs::write(restored.join("messages").join(original), damaged).unwrap();
    assert_eq!(doctor(&restored).unwrap().damaged_originals, 1);
}

#[test]
fn backup_verification_checks_certificate_contents_and_seal() {
    let f = setup(0, 0);
    let folder = f.dir.path().join("certificates/nested");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("chain.pem"), b"original bytes").unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    backup(f.dir.path(), &snapshot).unwrap();
    verify_backup(&snapshot).unwrap();
    let certificate = snapshot.join("certificates/nested/chain.pem");
    fs::write(&certificate, b"modified bytes").unwrap();
    assert_eq!(
        verify_backup(&snapshot).unwrap_err().to_string(),
        "Snapshot checksum mismatch"
    );
    fs::write(&certificate, b"original bytes").unwrap();
    verify_backup(&snapshot).unwrap();
    fs::remove_file(snapshot.join("snapshot-v1.sha256")).unwrap();
    assert!(verify_backup(&snapshot).is_err());
}

#[test]
fn restore_repairs_sealed_search_gaps_and_preserves_legacy_mail() {
    for damage in [
        "DELETE FROM search_documents",
        "INSERT INTO message_search(message_search,rowid,content)
         SELECT 'delete',id,content FROM search_documents",
    ] {
        let f = setup(0, 0);
        let raw = &b"Subject: searchable receipt\r\n\r\nreceipt body\r\n"[..];
        let uid = f.core.append(&f.user, f.mailbox, raw).unwrap();
        drop(f.core);
        let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
        db.execute_batch(damage).unwrap();
        db.execute_batch("DROP INDEX delivery_recipient_page; DROP INDEX delivery_state_page; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=45;")
            .unwrap();
        drop(db);
        let work = tempdir().unwrap();
        let snapshot = work.path().join("snapshot");
        let restored = work.path().join("restored");
        backup(f.dir.path(), &snapshot).unwrap();
        restore(&snapshot, &restored).unwrap();
        verify_backup(&snapshot).unwrap();
        let core = MailCore::new(LocalStore::start(&restored).unwrap());
        let user = core.login("admin@example.com", PASSWORD).unwrap();
        let rows = core
            .search_messages(&user, f.mailbox, 0, 10, "receipt")
            .unwrap();
        assert_eq!(rows.items.len(), 1);
        assert_eq!(rows.items[0].entry.uid, uid);
        let mut body = Vec::new();
        core.open(&user, f.mailbox, uid)
            .unwrap()
            .read_to_end(&mut body)
            .unwrap();
        assert_eq!(body, raw);
    }
}

#[test]
fn restore_before_sender_rules_migrates_and_preserves_mail() {
    let f = setup(0, 0);
    let uid = f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    let draft = f
        .core
        .save_draft(
            &f.user,
            None,
            rmail_core::DraftContent {
                markdown: "이전 서버의 초안".into(),
                references: vec!["parent@example.net".into(), "child@example.net".into()],
                ..Default::default()
            },
        )
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_tables_after_schema_18(&db);
    remove_app_password_schema(&db);
    db.execute_batch("DROP TABLE draft_senders; DROP TABLE sender_rules; ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=17;")
        .unwrap();
    drop(db);
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    verify_backup(&snapshot).unwrap();
    restore(&snapshot, &restored).unwrap();
    assert_eq!(doctor(&restored).unwrap().schema, SCHEMA_VERSION);
    let core = MailCore::new(LocalStore::start(&restored).unwrap());
    let user = core.login("admin@example.com", PASSWORD).unwrap();
    let recovered = core.draft(&user, draft.id).unwrap();
    assert_eq!(recovered.content.markdown, draft.content.markdown);
    assert_eq!(recovered.content.references, draft.content.references);
    let mut raw = Vec::new();
    core.open(&user, f.mailbox, uid)
        .unwrap()
        .read_to_end(&mut raw)
        .unwrap();
    assert_eq!(raw, MESSAGE);
}

#[test]
fn inbound_spam_delivery_obeys_quota_and_rolls_back_all_recipients() {
    let f = setup(0, 0);
    let domain = f.core.create_domain(&f.admin, "other.example", 1).unwrap();
    let account = f
        .core
        .create_account(&f.admin, domain, "other", PASSWORD, 0)
        .unwrap();
    let other = f.core.login("other@other.example", PASSWORD).unwrap();
    let spam = f
        .core
        .mailboxes(&other, account)
        .unwrap()
        .into_iter()
        .find(|folder| folder.name == "Spam")
        .unwrap();
    f.core.delete_folder(&other, spam.id).unwrap();
    f.core
        .update_sender_rule(&f.admin, domain, "sender.example", Some(true))
        .unwrap();
    let result = f.core.receive_from(
        "a@sender.example",
        vec!["admin@example.com".into(), "other@other.example".into()],
        MESSAGE,
    );
    assert!(matches!(result, Err(Error::Quota)));
    assert_eq!(
        f.core.mailbox_status(&f.user, f.mailbox).unwrap().messages,
        0
    );
    assert!(
        f.core
            .mailboxes(&other, account)
            .unwrap()
            .iter()
            .all(|folder| folder.name != "Spam")
    );
    assert_eq!(
        fs::read_dir(f.dir.path().join("messages")).unwrap().count(),
        0
    );
}

#[test]
fn address_filters_survive_migration_and_rebuild() {
    let f = setup(0, 0);
    let raw = "From: Sender <Sender@example.test>\r\nTo: Primary <one@example.test>\r\nCc: 한글 <two@example.test>\r\nBcc: Hidden <three@example.test>\r\nSubject: Search\r\n\r\nother@example.test";
    let uid = f.core.append(&f.user, f.mailbox, raw.as_bytes()).unwrap();
    let check = |core: &MailCore<LocalStore>| {
        for (sender, recipient, expected) in [
            ("SENDER", "ONE@", true),
            ("", "한", true),
            ("SENDER", "한", true),
            ("sender\" OR recipient: *", "", false),
            ("", "hidden", true),
            ("one@", "", false),
            ("", "sender@", false),
            ("", "other@", false),
        ] {
            let results = core
                .filtered_messages(
                    &f.user,
                    f.mailbox,
                    0,
                    10,
                    rmail_core::MessageSearch {
                        sender: sender.into(),
                        recipient: recipient.into(),
                        query: "Search".into(),
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(
                results
                    .items
                    .iter()
                    .map(|m| m.entry.uid)
                    .collect::<Vec<_>>(),
                if expected { vec![uid] } else { vec![] },
                "{sender} {recipient}"
            );
        }
    };
    check(&f.core);
    drop(f.core);
    Connection::open(f.dir.path().join("database/mailserver.db"))
        .unwrap()
        .execute_batch("DROP TABLE search_addresses; PRAGMA user_version=50;")
        .unwrap();
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    check(&core);
    drop(core);
    rebuild_search(f.dir.path()).unwrap();
    check(&MailCore::new(LocalStore::start(f.dir.path()).unwrap()));
}

#[test]
fn address_backfill_rejects_modified_original() {
    let f = setup(0, 0);
    let original = b"From: alice@example.org\r\n\r\nbody";
    f.core.append(&f.user, f.mailbox, &original[..]).unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let id: String = db
        .query_row("SELECT id FROM originals", [], |r| r.get(0))
        .unwrap();
    db.execute("DELETE FROM search_addresses", []).unwrap();
    let file = f.dir.path().join("messages").join(id);
    fs::write(&file, b"From: carol@example.org\r\n\r\nbody").unwrap();
    assert!(matches!(
        search::backfill_addresses(&db, f.dir.path()),
        Err(Error::Integrity)
    ));
    fs::write(file, original).unwrap();
    search::backfill_addresses(&db, f.dir.path()).unwrap();
}

#[test]
fn restored_index_repairs_commit_together_after_original_recovery() {
    let f = setup(0, 0);
    let damaged_source = b"From: alice@example.org\r\n\r\nbody";
    for message in [b"Subject: orchard\r\n\r\nfruit".as_slice(), damaged_source] {
        f.core.append(&f.user, f.mailbox, message).unwrap();
    }
    drop(f.core);
    let root = f.dir.path();
    let db = Connection::open(root.join("database/mailserver.db")).unwrap();
    let damaged_id: String = db
        .query_row(
            "SELECT original FROM search_addresses WHERE sender LIKE '%alice@example.org%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    db.execute(
        "DELETE FROM search_documents WHERE original != ?1",
        [&damaged_id],
    )
    .unwrap();
    db.execute(
        "DELETE FROM search_addresses WHERE original = ?1",
        [&damaged_id],
    )
    .unwrap();
    let counts = || {
        db.query_row(
        "SELECT (SELECT count(*) FROM search_documents), (SELECT count(*) FROM search_addresses)",
        [], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
    ).unwrap()
    };
    let path = root.join("messages").join(damaged_id);
    fs::write(&path, b"From: carol@example.org\r\n\r\nbody").unwrap();
    assert!(search::check_restored_index(root).is_err());
    assert_eq!(counts(), (1, 1));
    fs::write(path, damaged_source).unwrap();
    search::check_restored_index(root).unwrap();
    assert_eq!(counts(), (2, 2));
}

#[test]
fn restoring_damaged_address_index_recovers_search_results() {
    let f = setup(0, 0);
    let uid = f
        .core
        .append(
            &f.user,
            f.mailbox,
            b"From: alpha@example.org\r\nTo: beta@example.net\r\n\r\nbody".as_slice(),
        )
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "INSERT INTO address_search(address_search,rowid,sender,recipient)
        SELECT 'delete',id,sender,recipient FROM search_addresses",
        [],
    )
    .unwrap();
    drop(db);
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    restore(&snapshot, &restored).unwrap();
    let core = MailCore::new(LocalStore::start(&restored).unwrap());
    let user = core.login("admin@example.com", PASSWORD).unwrap();
    let results = core
        .filtered_messages(
            &user,
            f.mailbox,
            0,
            10,
            rmail_core::MessageSearch {
                sender: "alpha@".into(),
                recipient: "beta@".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(results.items.len(), 1);
    assert_eq!(results.items[0].entry.uid, uid);
}

#[test]
fn canonical_filename_search_survives_upgrade_and_preserves_originals() {
    let f = setup(0, 0);
    // RFC 2231 filename encodes the decomposed Hangul spelling of "한글".
    let raw = b"Subject: Cafe\xcc\x81\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename*=utf-8''%E1%84%92%E1%85%A1%E1%86%AB%E1%84%80%E1%85%B3%E1%86%AF.pdf\r\n\r\nfile bytes";
    let uid = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
    let check = |core: &MailCore<LocalStore>| {
        for term in ["한", "한글", "한글.pdf", "한글.pdf", "CAFÉ", "Cafe\u{301}"]
        {
            let rows = core
                .search_messages(&f.user, f.mailbox, 0, 10, term)
                .unwrap();
            assert_eq!(rows.items.len(), 1, "{term}");
            assert_eq!(rows.items[0].entry.uid, uid);
        }
        let mut original = Vec::new();
        core.open(&f.user, f.mailbox, uid)
            .unwrap()
            .read_to_end(&mut original)
            .unwrap();
        assert_eq!(original, raw);
    };
    check(&f.core);
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_app_password_schema(&db);
    db.execute_batch("DELETE FROM search_documents; ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=22;")
        .unwrap();
    db.execute(
        "INSERT INTO search_documents(original,content) SELECT id,? FROM originals",
        ["cafe\u{301}\n한글.pdf\n"],
    )
    .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    check(&core);
    drop(core);
    rebuild_search(f.dir.path()).unwrap();
    check(&MailCore::new(LocalStore::start(f.dir.path()).unwrap()));
}

#[test]
fn folder_search_decodes_mime_and_scopes_paginated_literal_matches() {
    let f = setup(0, 0);
    let raw = concat!(
        "From: Searcher <sender@example.com>\r\nTo: person@example.org\r\n",
        "Subject: =?UTF-8?B?7JWI64WV?=\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n",
        "--x\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n",
        "Mixed=20Case 東京!\r\n--x\r\nContent-Type: application/octet-stream\r\n",
        "Content-Disposition: attachment; filename=invoice.pdf\r\n\r\nprivatebinary\r\n--x--\r\n"
    );
    let a = f.core.append(&f.user, f.mailbox, raw.as_bytes()).unwrap();
    let b = f.core.append(&f.user, f.mailbox, raw.as_bytes()).unwrap();
    for q in [
        "안녕",
        "京",
        "MIXED CASE",
        "invoice.pdf",
        "PERSON@example",
        "Searcher",
    ] {
        let page = f.core.search_messages(&f.user, f.mailbox, 0, 1, q).unwrap();
        assert_eq!(page.next, Some(b), "{q}");
        assert_eq!(
            f.core
                .search_messages(&f.user, f.mailbox, b, 1, q)
                .unwrap()
                .items[0]
                .entry
                .uid,
            a
        );
    }
    for q in ["privatebinary", "sender OR absent", "%", "\""] {
        assert!(
            f.core
                .search_messages(&f.user, f.mailbox, 0, 10, q)
                .unwrap()
                .items
                .is_empty()
        );
    }
    assert!(
        f.core
            .search_messages(&f.admin, f.mailbox, 0, 10, "Searcher")
            .is_err()
    );
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_tables_after_schema_18(&db);
    remove_app_password_schema(&db);
    db.execute_batch(
        "ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=18;",
    )
    .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert!(rebuild_search(f.dir.path()).is_err());
    drop(core);
    rebuild_search(f.dir.path()).unwrap();
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(
        core.search_messages(&f.user, f.mailbox, 0, 10, "invoice.pdf")
            .unwrap()
            .items
            .len(),
        2
    );
}

#[test]
fn upgrade_indexes_both_received_and_downloadable_attachment_names() {
    let f = setup(0, 0);
    let raw = b"Subject: scan\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=NUL.scan.pdf\r\n\r\npayload\r\n";
    let uid = f.core.append(&f.user, f.mailbox, &raw[..]).unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "DELETE FROM search_documents;
        INSERT INTO search_documents(original,content) SELECT id,'nul.scan.pdf' FROM originals;
        PRAGMA user_version=47;",
    )
    .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    for term in ["NUL.scan.pdf", "_NUL.scan.pdf"] {
        let hits = core
            .search_messages(&f.user, f.mailbox, 0, 10, term)
            .unwrap();
        assert_eq!(hits.items.len(), 1, "{term}");
        assert_eq!(hits.items[0].entry.uid, uid);
    }
}

#[test]
fn search_rebuild_rolls_back_when_original_content_changes() {
    let f = setup(0, 0);
    let original = b"Subject: Orchard\r\n\r\nOrchard\r\n";
    let damaged = b"Subject: Cracked\r\n\r\nCracked\r\n";
    assert_eq!(original.len(), damaged.len());
    f.core.append(&f.user, f.mailbox, &original[..]).unwrap();
    drop(f.core);
    let file = fs::read_dir(f.dir.path().join("messages"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&file, damaged).unwrap();
    assert!(rebuild_search(f.dir.path()).is_err());
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(
        core.search_messages(&f.user, f.mailbox, 0, 10, "Orchard")
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(
        core.search_messages(&f.user, f.mailbox, 0, 10, "Cracked")
            .unwrap()
            .items
            .is_empty()
    );
    drop(core);
    fs::write(file, original).unwrap();
    rebuild_search(f.dir.path()).unwrap();
}

#[test]
fn date_and_flag_search_paginates_matching_folder_entries() {
    use rmail_core::MessageSearch;
    let f = setup(0, 0);
    let mut uids = vec![];
    // Match unread, starred, answered drafts that are not marked for deletion.
    for (flags, date) in [
        (22, 100),
        (22, 101),
        (23, 101),
        (18, 101),
        (22, 102),
        (20, 101),
        (6, 101),
        (30, 101),
    ] {
        uids.push(
            f.core
                .append_with_metadata(&f.user, f.mailbox, MESSAGE, flags, Some(date))
                .unwrap(),
        );
    }
    for text in ["", "안", "안녕"] {
        let search = || MessageSearch {
            query: text.into(),
            since: Some(100),
            before: Some(102),
            starred: Some(true),
            read: Some(false),
            answered: Some(true),
            draft: Some(true),
            deleted: Some(false),
            ..Default::default()
        };
        let first = f
            .core
            .filtered_messages(&f.user, f.mailbox, 0, 1, search())
            .unwrap();
        assert_eq!(first.items[0].entry.uid, uids[1]);
        assert_eq!(first.next, Some(uids[1]));
        let last = f
            .core
            .filtered_messages(&f.user, f.mailbox, uids[1], 1, search())
            .unwrap();
        assert_eq!(last.items[0].entry.uid, uids[0]);
        assert_eq!(last.next, None);
    }
}

#[test]
fn search_indexes_late_nested_mime_after_large_binary_and_upgrades_schema_nineteen() {
    let f = setup(0, 0);
    let mut raw=b"From: Alice <alice@example.test>\r\nSubject: Big binary\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=first.bin\r\n\r\n".to_vec();
    raw.extend(std::iter::repeat_n(b'A', 2 * 1024 * 1024));
    raw.extend_from_slice(b"HIDDENBINARY\r\n--outer\r\nContent-Type: multipart/mixed; boundary=inner\r\n\r\n--inner\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nAfter the caf=E9\r\n--inner\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename*=utf-8''%ED%9A%8C%EC%9D%98.pdf\r\n\r\nprivateattachment\r\n--inner--\r\n--outer--\r\n");
    let uid = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
    let check = |core: &MailCore<LocalStore>| {
        for term in [
            "Big binary",
            "alice@example",
            "first.bin",
            "회의.pdf",
            "after the café",
        ] {
            let rows = core
                .search_messages(&f.user, f.mailbox, 0, 10, term)
                .unwrap();
            assert_eq!(rows.items.len(), 1, "{term}");
            assert_eq!(rows.items[0].entry.uid, uid);
        }
        for term in ["HIDDENBINARY", "privateattachment"] {
            assert!(
                core.search_messages(&f.user, f.mailbox, 0, 10, term)
                    .unwrap()
                    .items
                    .is_empty()
            );
        }
    };
    check(&f.core);
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_app_password_schema(&db);
    db.execute_batch("ALTER TABLE delivery_queue DROP COLUMN failure_status; DROP TABLE draft_attachments; DELETE FROM search_documents; INSERT INTO search_documents(original,content) SELECT id,'big binary' FROM originals; ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=19;").unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    check(&core);
}

#[test]
fn retiring_custom_folder_moves_all_batches_atomically_and_preserves_children() {
    use rmail_core::Transfer;
    let f = setup(0, 0);
    let parent = f.core.create_folder(&f.user, f.account, "Project").unwrap();
    let child = f
        .core
        .create_folder(&f.user, f.account, "Project/Notes")
        .unwrap();
    let trash = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Trash")
        .unwrap()
        .id;
    f.core
        .append_with_metadata(&f.user, parent, MESSAGE, 5, Some(100))
        .unwrap();
    for i in 0..9 {
        let uids = (1..=(1 << i)).collect();
        f.core
            .transfer(&f.user, parent, parent, uids, Transfer::Copy)
            .unwrap();
    }
    let used = f.core.server_statistics(&f.admin).unwrap().mailbox_bytes;
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_second_batch BEFORE UPDATE OF mailbox ON entries WHEN OLD.uid=257 BEGIN SELECT RAISE(ABORT,'injected move failure'); END;").unwrap();
    assert!(
        f.core
            .retire_custom_folder(&f.user, parent, "Project")
            .is_err()
    );
    assert_eq!(
        f.core.mailbox_status(&f.user, parent).unwrap().messages,
        512
    );
    assert_eq!(f.core.mailbox_status(&f.user, trash).unwrap().uid_next, 1);
    db.execute_batch("DROP TRIGGER fail_second_batch").unwrap();
    f.core
        .retire_custom_folder(&f.user, parent, "Project")
        .unwrap();
    assert!(matches!(
        f.core.retire_custom_folder(&f.user, parent, "Project"),
        Err(Error::Missing)
    ));
    assert_eq!(f.core.mailbox_status(&f.user, trash).unwrap().messages, 512);
    assert_eq!(
        f.core.server_statistics(&f.admin).unwrap().mailbox_bytes,
        used
    );
    let entry = f
        .core
        .entries(&f.user, trash, 511, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!((entry.flags, entry.internal_date), (5, 100));
    assert!(
        f.core
            .mailboxes(&f.user, f.account)
            .unwrap()
            .iter()
            .any(|m| m.id == child && m.name == "Project/Notes")
    );
}

#[test]
fn schema_21_failed_deliveries_keep_their_reply_without_guessing_the_cause() {
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(job, rmail_core::DeliveryOutcome::Permanent(550))
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    remove_app_password_schema(&db);
    db.execute_batch(
        "ALTER TABLE delivery_queue DROP COLUMN failure_status; ALTER TABLE entries DROP COLUMN internal_offset_minutes; ALTER TABLE delivery_queue DROP COLUMN last_attempt_at; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=21;",
    )
    .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let row = core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(
        (row.state.as_str(), row.last_code, row.failure_status),
        ("failed", Some(550), None)
    );
    core.report_delivery_failure("mail.example.com").unwrap();
    assert_eq!(core.entries(&f.user, f.mailbox, 0, 1).unwrap().len(), 1);
}

#[test]
fn temporary_failures_schedule_each_backoff_and_cap_it_at_four_hours() {
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    for minutes in [30_i64, 60, 120, 240, 240] {
        let job = f.core.claim_delivery().unwrap().unwrap();
        let now: i64 = db
            .query_row("SELECT unixepoch()", [], |r| r.get(0))
            .unwrap();
        f.core
            .finish_delivery(job, rmail_core::DeliveryOutcome::Temporary(Some(451)))
            .unwrap();
        let row = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
        let after: i64 = db
            .query_row("SELECT unixepoch()", [], |r| r.get(0))
            .unwrap();
        assert!((now..=after).contains(&(row.due - minutes * 60)));
        assert!(f.core.claim_delivery().unwrap().is_none());
        f.core.retry_delivery(&f.admin, row.id).unwrap();
    }
}

#[test]
fn outbox_pages_include_only_active_deliveries() {
    let f = setup(0, 0);
    let active = |limit| {
        f.core
            .filtered_queue_page(&f.admin, 0, limit, Some("active".into()), None, None)
            .unwrap()
    };
    assert!(active(10).items.is_empty());
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["a@remote.test".into(), "b@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nnew\r\n"[..],
        )
        .unwrap();
    let sending = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!(active(1).next, Some(sending.id));
    assert_eq!(
        active(10)
            .items
            .iter()
            .map(|item| item.state.as_str())
            .collect::<Vec<_>>(),
        ["sending", "pending"]
    );
    f.core
        .finish_delivery(sending, rmail_core::DeliveryOutcome::Delivered(250))
        .unwrap();
    assert_eq!(active(10).items.len(), 1);
}

#[test]
fn queue_pages_filter_before_applying_the_cursor_and_limit() {
    use rmail_core::DeliveryOutcome;
    let f = setup(0, 0);
    let recipients = (1..=6).map(|i| format!("other{i}@remote.test")).collect();
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            recipients,
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let mut failed = Vec::new();
    for index in 0..6 {
        let job = f.core.claim_delivery().unwrap().unwrap();
        let result = if index % 2 == 0 {
            DeliveryOutcome::Delivered(250)
        } else {
            failed.push(job.id);
            DeliveryOutcome::Permanent(550)
        };
        f.core.finish_delivery(job, result).unwrap();
    }
    // Reopen the same queued deliveries through the schema 45 upgrade.
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("DROP INDEX delivery_recipient_page; DROP INDEX delivery_state_page; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=45;")
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let plan: String = db.query_row(
        "EXPLAIN QUERY PLAN SELECT recipient FROM delivery_queue WHERE id>?1 AND state=?2 ORDER BY id LIMIT 25",
        rusqlite::params![0, "failed"], |row| row.get(3)).unwrap();
    assert!(plan.contains("delivery_state_page"), "{plan}");
    let plan: String = db.query_row(
        "EXPLAIN QUERY PLAN SELECT id FROM delivery_queue WHERE id>?1 AND recipient=?2 ORDER BY id LIMIT 25",
        rusqlite::params![0, "other1@remote.test"], |row| row.get(3)).unwrap();
    assert!(plan.contains("delivery_recipient_page"), "{plan}");
    assert!(matches!(
        core.filtered_queue_page(&f.admin, 0, 2, None, Some("other".into()), None),
        Err(Error::Invalid)
    ));

    let page = |after| {
        core.filtered_queue_page(&f.admin, after, 2, Some("failed".into()), None, None)
            .unwrap()
    };
    let first = page(0);
    assert_eq!(
        first.items.iter().map(|r| r.id).collect::<Vec<_>>(),
        failed[..2]
    );
    assert_eq!(first.next, Some(failed[1]));
    let recipient = first.items[0]
        .recipient
        .replace("@remote.test", "@REMOTE.TEST");
    let matching = core
        .filtered_queue_page(
            &f.admin,
            0,
            1,
            Some("failed".into()),
            Some(recipient.clone()),
            None,
        )
        .unwrap();
    assert_eq!(matching.items[0].id, failed[0]);
    assert_eq!(matching.next, None);
    assert!(
        core.filtered_queue_page(&f.admin, failed[0], 1, None, Some(recipient.clone()), None)
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        core.filtered_queue_page(&f.user, 0, 1, None, Some(recipient.clone()), None)
            .is_err()
    );
    let last = page(first.next.unwrap());
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].id, failed[2]);
    assert_eq!(last.next, None);
    core.retry_delivery(&f.admin, failed[0]).unwrap();
    let refreshed = page(0);
    assert_eq!(
        refreshed.items.iter().map(|r| r.id).collect::<Vec<_>>(),
        failed[1..]
    );
    assert_eq!(refreshed.next, None);

    // Tab totals follow the recipient and sender-domain filter but not the state.
    let counts = core.queue_counts(&f.admin, None, None).unwrap();
    assert_eq!((counts.pending, counts.delivered, counts.failed), (1, 3, 2));
    let one = core
        .queue_counts(&f.admin, Some(recipient.clone()), Some(f.domain))
        .unwrap();
    assert_eq!((one.pending, one.failed, one.delivered), (1, 0, 0));
    let hosted = core
        .filtered_queue_page(&f.admin, 0, 10, None, None, Some(f.domain))
        .unwrap();
    assert_eq!(hosted.items.len(), 6);
    let other = core.create_domain(&f.admin, "other.test", 0).unwrap();
    assert_eq!(
        core.queue_counts(&f.admin, None, Some(other)).unwrap(),
        Default::default()
    );
    assert!(core.queue_counts(&f.user, None, None).is_err());
}

#[test]
fn manual_queue_changes_roll_back_if_the_audit_entry_cannot_be_written() {
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    let id = job.id;
    f.core
        .finish_delivery(job, rmail_core::DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    let current = || f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    let before = current();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_queue_audit BEFORE INSERT ON admin_events
        BEGIN SELECT RAISE(ABORT, 'test audit write failure'); END;",
    )
    .unwrap();
    assert!(matches!(
        f.core.retry_delivery(&f.admin, id),
        Err(Error::Storage)
    ));
    assert!(matches!(
        f.core.cancel_delivery(&f.admin, id),
        Err(Error::Storage)
    ));
    let after = current();
    assert_eq!(
        (after.state, after.due, after.expires),
        (before.state, before.due, before.expires)
    );
}

#[test]
fn changing_queue_policy_preserves_accepted_deadlines_and_existing_schedules() {
    use rmail_core::{DeliveryOutcome, QueuePolicy};
    let f = setup(0, 0);
    let submit = |recipient: &str| {
        f.core
            .submit(
                &f.user,
                "admin@example.com",
                vec![recipient.into()],
                &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
            )
            .unwrap()
    };
    let rows = || f.core.queue_entries(&f.admin, 0, 10).unwrap();
    submit("one@remote.test");
    let job = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(job, DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    let old = rows().remove(0);
    let policy = QueuePolicy {
        initial_minutes: 7,
        maximum_minutes: 10,
        lifetime_days: 2,
    };
    f.core.set_queue_policy(&f.admin, policy).unwrap();
    let retained = rows().remove(0);
    assert_eq!((retained.due, retained.expires), (old.due, old.expires));
    submit("two@remote.test");
    let job = f.core.claim_delivery().unwrap().unwrap();
    let id = job.id;
    f.core
        .finish_delivery(job, DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    let new = rows().into_iter().find(|r| r.id == id).unwrap();
    assert_eq!(new.expires - new.created, 2 * 86400);
    assert!((420..=425).contains(&(new.due - new.last_attempt_at.unwrap())));
    f.core.retry_delivery(&f.admin, old.id).unwrap();
    let reset = rows().into_iter().find(|r| r.id == old.id).unwrap();
    assert_eq!(reset.expires - reset.due, 2 * 86400);
    let job = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(job, DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    let capped = rows().into_iter().find(|r| r.id == old.id).unwrap();
    assert!((600..=605).contains(&(capped.due - capped.last_attempt_at.unwrap())));
}

#[test]
fn retry_deadline_is_reported_even_after_a_temporary_relay_authentication_failure() {
    let mut f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into(), "second@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    let id = job.id;
    let path = f.dir.path().join("database/mailserver.db");
    let db = Connection::open(&path).unwrap();
    db.execute(
        "UPDATE delivery_queue SET created=946684800,last_attempt_at=946771200,expires=unixepoch()+50 WHERE id=?",
        [id],
    )
    .unwrap();
    f.core
        .finish_delivery(job, rmail_core::DeliveryOutcome::Temporary(Some(535)))
        .unwrap();
    let row = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(row.state, "pending");
    assert_eq!(row.due, row.expires);
    assert!(row.failure_status.is_none());
    let deadline = row.expires;
    drop(f.core);
    f.core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let restored = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(
        (restored.state.as_str(), restored.due),
        ("pending", deadline)
    );
    f.core.report_delivery_failure("mail.example.com").unwrap();
    assert!(f.core.entries(&f.user, f.mailbox, 0, 1).unwrap().is_empty());
    let sibling = f.core.claim_delivery().unwrap().unwrap();
    assert_ne!(sibling.id, id);
    f.core
        .finish_delivery(sibling, rmail_core::DeliveryOutcome::Delivered(250))
        .unwrap();
    assert!(f.core.claim_delivery().unwrap().is_none());
    db.execute(
        "UPDATE delivery_queue SET expires=unixepoch() WHERE id=?",
        [id],
    )
    .unwrap();
    assert!(f.core.claim_delivery().unwrap().is_none());
    let row = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(row.state, "failed");
    assert_eq!(row.failure_status.as_deref(), Some("5.4.7"));
    f.core.report_delivery_failure("mail.example.com").unwrap();
    let uid = f.core.entries(&f.user, f.mailbox, 0, 1).unwrap()[0].uid;
    let mut notice = String::new();
    f.core
        .open(&f.user, f.mailbox, uid)
        .unwrap()
        .read_to_string(&mut notice)
        .unwrap();
    assert!(notice.contains("The delivery retry period expired.\r\nLast delivery code: 535\r\n"));
    assert!(notice.contains("Accepted for delivery: Sat, 1 Jan 2000 00:00:00 +0000\r\n"));
    assert!(
        notice.contains("Arrival-Date: Sat, 1 Jan 2000 00:00:00 +0000\r\n\r\nFinal-Recipient:")
    );
    assert!(notice.contains("Last delivery attempt: Sun, 2 Jan 2000 00:00:00 +0000\r\n"));
    assert!(notice.contains(
        "Diagnostic-Code: smtp; 535\r\nLast-Attempt-Date: Sun, 2 Jan 2000 00:00:00 +0000\r\n"
    ));
    assert!(!notice.contains("In-Reply-To:"));
    assert!(notice.contains("Status: 5.4.7\r\nDiagnostic-Code: smtp; 535\r\n"));
    f.core.retry_delivery(&f.admin, id).unwrap();
    let row = f.core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(row.state, "pending");
    assert!(row.expires > row.due && row.failure_status.is_none());
    let inflight = f.core.claim_delivery().unwrap().unwrap();
    db.execute("UPDATE delivery_queue SET expires=0 WHERE id=?", [id])
        .unwrap();
    f.core
        .finish_delivery(
            inflight,
            rmail_core::DeliveryOutcome::TemporaryWithStatus {
                code: 452,
                subject: 2,
                detail: 2,
            },
        )
        .unwrap();
    assert!(f.core.claim_delivery().unwrap().is_none());
    assert_eq!(
        f.core.queue_entries(&f.admin, 0, 1).unwrap()[0]
            .failure_status
            .as_deref(),
        Some("5.4.7")
    );
    f.core.report_delivery_failure("mail.example.com").unwrap();
    let uid = f.core.entries(&f.user, f.mailbox, uid, 1).unwrap()[0].uid;
    let mut report = String::new();
    f.core
        .open(&f.user, f.mailbox, uid)
        .unwrap()
        .read_to_string(&mut report)
        .unwrap();
    assert!(report.contains("Last delivery code: 452 4.2.2\r\n"));
    assert!(report.contains("Status: 5.4.7\r\nDiagnostic-Code: smtp; 452 4.2.2\r\n"));
}

#[test]
fn restart_keeps_the_remote_reply_when_expiring_a_waiting_delivery() {
    use rmail_core::DeliveryOutcome;
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["recipient@remote.test".into()],
            b"From: admin@example.com\r\n\r\nbody\r\n".as_slice(),
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(
            job,
            DeliveryOutcome::TemporaryWithStatus {
                code: 451,
                subject: 4,
                detail: 1,
            },
        )
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("UPDATE delivery_queue SET expires=0", [])
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let row = core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(row.state, "failed");
    assert_eq!(row.failure_status.as_deref(), Some("5.4.7"));
    assert_eq!(row.last_code, Some(451));
    assert_eq!(row.last_temporary_status.as_deref(), Some("4.4.1"));
    core.retry_delivery(&f.admin, row.id).unwrap();
    let retry = core.claim_delivery().unwrap().unwrap();
    core.finish_delivery(retry, DeliveryOutcome::Permanent(550))
        .unwrap();
    let row = core.queue_entries(&f.admin, 0, 1).unwrap().remove(0);
    assert_eq!(row.last_code, Some(550));
    assert!(row.last_temporary_status.is_none());
}

#[test]
fn expired_unattempted_delivery_notice_omits_attempt_time() {
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("UPDATE delivery_queue SET expires=0", [])
        .unwrap();
    assert!(f.core.claim_delivery().unwrap().is_none());
    f.core.report_delivery_failure("mail.example.com").unwrap();
    let uid = f.core.entries(&f.user, f.mailbox, 0, 1).unwrap()[0].uid;
    let mut report = String::new();
    f.core
        .open(&f.user, f.mailbox, uid)
        .unwrap()
        .read_to_string(&mut report)
        .unwrap();
    assert!(report.contains("Status: 5.4.7\r\n"));
    assert!(!report.contains("Last-Attempt-Date:"));
    assert!(!report.contains("Last delivery attempt:"));
}

#[test]
fn delivery_notices_explain_recipient_size_and_policy_failures() {
    let f = setup(0, 0);
    for (smtp, subject, detail, reason) in [
        (552, 2, 3, "size limit for the destination mailbox"),
        (552, 3, 4, "too large for the destination mail system"),
        (550, 7, 1, "security or authorization policy"),
    ] {
        f.core
            .submit(
                &f.user,
                "admin@example.com",
                vec!["other@remote.test".into()],
                &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
            )
            .unwrap();
        let job = f.core.claim_delivery().unwrap().unwrap();
        f.core
            .finish_delivery(
                job,
                rmail_core::DeliveryOutcome::PermanentWithStatus {
                    code: Some(smtp),
                    subject,
                    detail,
                },
            )
            .unwrap();
        f.core.report_delivery_failure("mx.example.com").unwrap();
        let entries = f.core.entries(&f.user, f.mailbox, 0, 10).unwrap();
        let uid = entries.last().unwrap().uid;
        let mut report = String::new();
        f.core
            .open(&f.user, f.mailbox, uid)
            .unwrap()
            .read_to_string(&mut report)
            .unwrap();
        assert!(report.contains(reason));
        assert!(report.contains(&format!(
            "Status: 5.{subject}.{detail}\r\nDiagnostic-Code: smtp; {smtp}\r\n"
        )));
    }
}

#[test]
fn full_database_keeps_a_failure_notice_pending_until_it_can_be_stored() {
    use rmail_core::{DeliveryOutcome, FailureNoticeStatus};

    let f = setup(0, 0);
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let core = MailCore::new(store.clone());
    core.submit(
        &f.user,
        "admin@example.com",
        vec!["other@remote.test".into()],
        &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
    )
    .unwrap();
    let job = core.claim_delivery().unwrap().unwrap();
    core.finish_delivery(job, DeliveryOutcome::Permanent(550))
        .unwrap();
    store
        .dispatch(|db| {
            db.execute_batch(
                "CREATE TEMP TRIGGER fill_notice BEFORE INSERT ON entries BEGIN
             INSERT INTO settings VALUES ('fill_notice',zeroblob(2097152));
         END;
         PRAGMA max_page_count=1;",
            )
            .db()
        })
        .unwrap();

    assert!(matches!(
        core.report_delivery_failure("mx.example.com"),
        Err(Error::StorageFull)
    ));
    let notice = || {
        core.queue_entries(&f.admin, 0, 1)
            .unwrap()
            .remove(0)
            .failure_notice
    };
    assert_eq!(notice(), Some(FailureNoticeStatus::Pending));
    assert_eq!(core.mailbox_status(&f.user, f.mailbox).unwrap().messages, 0);
    store
        .dispatch(|db| {
            db.execute_batch("DROP TRIGGER fill_notice; PRAGMA max_page_count=1000000;")
                .db()
        })
        .unwrap();
    for _ in 0..2 {
        core.report_delivery_failure("mx.example.com").unwrap();
    }
    assert_eq!(notice(), Some(FailureNoticeStatus::Delivered));
    assert_eq!(core.mailbox_status(&f.user, f.mailbox).unwrap().messages, 1);
}

#[test]
fn failed_delivery_shows_notice_deferral_and_eventual_inbox_delivery() {
    use rmail_core::{DeliveryOutcome, FailureNoticeStatus, QuotaTarget};
    let mut f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["other@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let notice = |f: &Fixture| {
        f.core
            .queue_entries(&f.admin, 0, 1)
            .unwrap()
            .remove(0)
            .failure_notice
    };
    assert_eq!(notice(&f), None);
    let job = f.core.claim_delivery().unwrap().unwrap();
    let id = job.id;
    f.core
        .finish_delivery(
            job,
            DeliveryOutcome::PermanentWithStatus {
                code: Some(552),
                subject: 2,
                detail: 2,
            },
        )
        .unwrap();
    assert_eq!(notice(&f), Some(FailureNoticeStatus::Pending));
    let target = QuotaTarget::Account(f.account);
    let used = f.core.quota_usage(&f.admin, target).unwrap().used;
    f.core
        .set_quota(&f.admin, target, Some(used + 1), None)
        .unwrap();
    f.core.report_delivery_failure("mx.example.com").unwrap();
    let due = match notice(&f) {
        Some(FailureNoticeStatus::Deferred { retry_at }) => retry_at,
        state => panic!("Unexpected notice state {state:?}"),
    };
    drop(f.core);
    f.core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(
        notice(&f),
        Some(FailureNoticeStatus::Deferred { retry_at: due })
    );
    assert!(f.core.entries(&f.user, f.mailbox, 0, 2).unwrap().is_empty());
    f.core.set_quota(&f.admin, target, Some(0), None).unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let delay: i64 = db
        .query_row(
            "SELECT report_due-unixepoch() FROM delivery_queue WHERE id=?",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert!((3500..=3600).contains(&delay));
    db.execute(
        "UPDATE delivery_queue SET report_due=unixepoch() WHERE id=?",
        [id],
    )
    .unwrap();
    f.core.report_delivery_failure("mx.example.com").unwrap();
    f.core.report_delivery_failure("mx.example.com").unwrap();
    assert_eq!(notice(&f), Some(FailureNoticeStatus::Delivered));
    let entries = f.core.entries(&f.user, f.mailbox, 0, 2).unwrap();
    assert_eq!(entries.len(), 1);
    let mut report = String::new();
    f.core
        .open(&f.user, f.mailbox, entries[0].uid)
        .unwrap()
        .read_to_string(&mut report)
        .unwrap();
    assert!(report.contains("The destination mailbox is full."));
    assert!(report.contains("Status: 5.2.2\r\nDiagnostic-Code: smtp; 552"));
    f.core.retry_delivery(&f.admin, id).unwrap();
    assert_eq!(notice(&f), None);
}

#[test]
fn failure_notice_is_fenced_by_attempt_and_stale_publication_is_harmless() {
    use rmail_core::DeliveryOutcome;
    let f = setup(0, 0);
    f.core
        .submit(
            &f.user,
            "admin@example.com",
            vec!["recipient@remote.test".into()],
            &b"From: admin@example.com\r\n\r\nhello\r\n"[..],
        )
        .unwrap();
    let first = f.core.claim_delivery().unwrap().unwrap();
    let id = first.id;
    f.core
        .finish_delivery(first, DeliveryOutcome::Permanent(550))
        .unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let records = records::Db(&db, f.dir.path());
    let stale = records.pending_notice().unwrap().unwrap();
    f.core.retry_delivery(&f.admin, id).unwrap();
    let retry = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(retry, DeliveryOutcome::Permanent(553))
        .unwrap();
    for delivered in [true, false] {
        assert!(matches!(
            records.record_notice(id, stale.attempt, delivered),
            Err(Error::Missing)
        ));
    }
    // Force a lost conditional update at the exact point between staging and commit.
    db.execute_batch("CREATE TRIGGER lost_notice BEFORE UPDATE OF reported ON delivery_queue BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    f.core.report_delivery_failure("mail.example.com").unwrap();
    assert!(
        f.core
            .entries(&f.user, f.mailbox, 0, 10)
            .unwrap()
            .is_empty()
    );
    db.execute_batch("DROP TRIGGER lost_notice").unwrap();
    f.core.report_delivery_failure("mail.example.com").unwrap();
    f.core.report_delivery_failure("mail.example.com").unwrap();
    let entries = f.core.entries(&f.user, f.mailbox, 0, 10).unwrap();
    assert_eq!(entries.len(), 1);
    let mut body = String::new();
    f.core
        .open(&f.user, f.mailbox, entries[0].uid)
        .unwrap()
        .read_to_string(&mut body)
        .unwrap();
    assert!(body.contains("Status: 5.0.0\r\n"));
    assert!(body.contains("Diagnostic-Code: smtp; 553\r\n"));
    let first_id = body
        .lines()
        .find(|line| line.starts_with("Message-ID:"))
        .unwrap();
    f.core.retry_delivery(&f.admin, id).unwrap();
    let next = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(next, DeliveryOutcome::Permanent(550))
        .unwrap();
    f.core.report_delivery_failure("mail.example.com").unwrap();
    let newer = f
        .core
        .entries(&f.user, f.mailbox, entries[0].uid, 10)
        .unwrap();
    assert_eq!(newer.len(), 1);
    let mut latest = String::new();
    f.core
        .open(&f.user, f.mailbox, newer[0].uid)
        .unwrap()
        .read_to_string(&mut latest)
        .unwrap();
    let next_id = latest
        .lines()
        .find(|line| line.starts_with("Message-ID:"))
        .unwrap();
    assert_ne!(first_id, next_id);
    assert!(latest.contains("Diagnostic-Code: smtp; 550\r\n"));
}

#[test]
fn conflicting_draft_copy_preserves_files_and_rolls_back_on_quota_failure() {
    use rmail_core::{DraftContent, QuotaTarget};
    let f = setup(0, 0);
    let draft = f.core.compose(&f.user).unwrap();
    let draft = f
        .core
        .attach_file(
            &f.user,
            draft.id,
            draft.revision,
            "bytes.bin".into(),
            vec![0, 128, 255],
        )
        .unwrap();
    let file = draft.attachments[0].id;
    let target = QuotaTarget::Account(f.account);
    let used = f.core.quota_usage(&f.admin, target).unwrap().used;
    let content = || DraftContent {
        markdown: "note".into(),
        ..Default::default()
    };
    f.core
        .set_quota(&f.admin, target, Some(used + 4), None)
        .unwrap();
    assert!(matches!(
        f.core.copy_draft(&f.user, draft.id, content(), vec![file]),
        Err(Error::Quota)
    ));
    assert_eq!(f.core.quota_usage(&f.admin, target).unwrap().used, used);
    assert_eq!(f.core.drafts(&f.user, 0, 10).unwrap().items.len(), 1);
    f.core.set_quota(&f.admin, target, Some(0), None).unwrap();
    f.core
        .create_account(&f.admin, f.domain, "another", PASSWORD, 0)
        .unwrap();
    let other = f.core.login("another@example.com", PASSWORD).unwrap();
    assert!(matches!(
        f.core.copy_draft(&other, draft.id, content(), vec![file]),
        Err(Error::Missing)
    ));
    assert!(f.core.drafts(&other, 0, 10).unwrap().items.is_empty());
    let copy = f
        .core
        .copy_draft(&f.user, draft.id, content(), vec![file])
        .unwrap();
    f.core
        .discard_draft(&f.user, draft.id, draft.revision)
        .unwrap();
    let copy_file = copy.attachments[0].id;
    let account = f.account;
    drop(f.core);
    let store = LocalStore::start(f.dir.path()).unwrap();
    let bytes = store
        .transaction(move |db| db.attachment_bytes(account, copy.id, copy.revision, copy_file))
        .unwrap();
    assert_eq!(bytes, [0, 128, 255]);
}

#[test]
fn draft_attachments_survive_restart_and_share_quota_with_mail() {
    let mut f = setup(17, 17);
    let d = f.core.compose(&f.user).unwrap();
    for name in ["../note", " \u{feff}\u{a0}"] {
        assert!(matches!(
            f.core.attach_file(&f.user, d.id, 1, name.into(), vec![1]),
            Err(Error::Invalid)
        ));
    }
    let d = f
        .core
        .attach_file(&f.user, d.id, 1, "note.dat".into(), vec![0; 16])
        .unwrap();
    let attachment = d.attachments[0].id;
    drop(f.core);
    f.core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let reopened = f.core.draft(&f.user, d.id).unwrap();
    assert_eq!(reopened.attachments[0].bytes, 16);
    assert!(matches!(
        f.core
            .attach_file(&f.user, d.id, 2, "over".into(), vec![0; 2]),
        Err(Error::Quota)
    ));
    let target = rmail_core::QuotaTarget::Account(f.account);
    assert_eq!(f.core.quota_usage(&f.admin, target).unwrap().used, 16);
    assert!(matches!(
        f.core.detach_file(&f.user, d.id, 1, attachment),
        Err(Error::Conflict)
    ));
    let d = f.core.detach_file(&f.user, d.id, 2, attachment).unwrap();
    assert!(d.attachments.is_empty());
    let d = f
        .core
        .attach_file(&f.user, d.id, d.revision, "another.dat".into(), vec![0; 17])
        .unwrap();
    f.core.discard_draft(&f.user, d.id, d.revision).unwrap();
    assert_eq!(f.core.quota_usage(&f.admin, target).unwrap().used, 0);
    assert_eq!(
        f.core
            .quota_usage(&f.admin, rmail_core::QuotaTarget::Domain(f.domain))
            .unwrap()
            .used,
        0
    );
}

#[test]
fn restored_draft_sends_multiple_plain_text_attachments_as_saved() {
    let f = setup(0, 0);
    let draft = f
        .core
        .save_draft(
            &f.user,
            None,
            rmail_core::DraftContent {
                to: "admin@example.com".into(),
                plain_text: true,
                markdown: "**literal**".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let draft = f
        .core
        .attach_file(
            &f.user,
            draft.id,
            draft.revision,
            "한글.bin".into(),
            vec![0, 128, 255],
        )
        .unwrap();
    let draft = f
        .core
        .attach_file(
            &f.user,
            draft.id,
            draft.revision,
            "empty.txt".into(),
            Vec::new(),
        )
        .unwrap();
    let other = f
        .core
        .create_account(&f.admin, f.domain, "second", PASSWORD, 0)
        .unwrap();
    let second = f.core.login("second@example.com", PASSWORD).unwrap();
    assert!(matches!(
        f.core
            .attach_file(&second, draft.id, draft.revision, "extra".into(), vec![1]),
        Err(Error::Missing)
    ));
    assert!(matches!(
        f.core
            .detach_file(&second, draft.id, draft.revision, draft.attachments[0].id),
        Err(Error::Missing)
    ));
    assert_eq!(
        f.core
            .quota_usage(&f.admin, rmail_core::QuotaTarget::Account(other))
            .unwrap()
            .used,
        0
    );
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    restore(&snapshot, &restored).unwrap();
    let core = MailCore::new(LocalStore::start(&restored).unwrap());
    let user = core.login("admin@example.com", PASSWORD).unwrap();
    core.send_draft(&user, draft.id, draft.revision).unwrap();
    let entries = core.entries(&user, f.mailbox, 0, 10).unwrap();
    assert_eq!(entries.len(), 1);
    let uid = entries[0].uid;
    assert!(
        core.message_text(&user, f.mailbox, uid)
            .unwrap()
            .unwrap()
            .contains("**literal**")
    );
    let parts = core.attachments(&user, f.mailbox, uid).unwrap();
    assert_eq!(parts.len(), 2);
    for (part, (name, expected)) in parts
        .iter()
        .zip([("한글.bin", &[0, 128, 255][..]), ("empty.txt", &[][..])])
    {
        let (filename, mut file) = core
            .download_attachment(&user, f.mailbox, uid, part.id)
            .unwrap();
        assert_eq!(filename, name);
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, expected);
    }
}

#[test]
fn identity_attachments_stream_only_the_selected_original_bytes() {
    let f = setup(0, 0);
    let body = vec![b'z'; 2 * 1024 * 1024];
    let mut raw =
        b"Subject: raw parts\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n".to_vec();
    for (encoding, name, bytes) in [
        ("7bit", "empty.txt", &[][..]),
        ("8bit", "large.bin", body.as_slice()),
        ("binary", "tail.bin", &[0, 255][..]),
    ] {
        raw.extend_from_slice(format!("--x\r\nContent-Disposition: attachment; filename={name}\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n").as_bytes());
        raw.extend_from_slice(bytes);
        raw.extend_from_slice(b"\r\n");
    }
    raw.extend_from_slice(b"--x--\r\n");
    let uid = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
    let source_len = f
        .core
        .open(&f.user, f.mailbox, uid)
        .unwrap()
        .metadata()
        .unwrap()
        .len();
    for (id, expected) in [(1, &[][..]), (2, body.as_slice()), (3, &[0, 255][..])] {
        let (_, mut reader) = f
            .core
            .attachment_reader(&f.user, f.mailbox, uid, id)
            .unwrap();
        assert_eq!(reader.get_ref().metadata().unwrap().len(), source_len);
        assert_eq!(reader.limit(), expected.len() as u64);
        let mut decoded = Vec::new();
        reader.read_to_end(&mut decoded).unwrap();
        assert_eq!(decoded.as_slice(), expected);
    }
}

#[test]
fn forward_copies_large_messages_atomically_under_draft_limits() {
    let f = setup(0, 0);
    let mut raw = b"Subject: files\r\nContent-Type: multipart/mixed; boundary=q\r\n\r\n--q\r\nContent-Type: text/plain\r\n\r\nOriginal text\r\n--q\r\nContent-Disposition: attachment; filename=a.txt\r\n\r\nsmall\r\n--q\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=b.dat\r\n\r\n".to_vec();
    let prefix_len = raw.len();
    raw.resize(prefix_len + 1024 * 1024, b'b');
    raw.extend_from_slice(b"\r\n--q--\r\n");
    let uid = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
    let target = rmail_core::QuotaTarget::Account(f.account);
    let before = f.core.quota_usage(&f.admin, target).unwrap().used;
    f.core
        .set_quota(&f.admin, target, Some(before + 1024), None)
        .unwrap();
    assert!(matches!(
        f.core.forward(&f.user, f.mailbox, uid, true),
        Err(Error::Quota)
    ));
    assert!(f.core.drafts(&f.user, 0, 10).unwrap().items.is_empty());
    assert_eq!(f.core.quota_usage(&f.admin, target).unwrap().used, before);
    f.core.set_quota(&f.admin, target, Some(0), None).unwrap();
    let draft = f.core.forward(&f.user, f.mailbox, uid, true).unwrap();
    assert!(draft.content.markdown.contains("> Original text"));
    assert_eq!(draft.attachments.len(), 2);
    assert_eq!(draft.attachments[0].name, "a.txt");
    assert_eq!(draft.attachments[1].bytes, 1024 * 1024);
    raw.truncate(prefix_len);
    raw.resize(prefix_len + rmail_core::MAX_ATTACHMENT_BYTES + 1, b'x');
    raw.extend_from_slice(b"\r\n--q--\r\n");
    let oversized = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
    assert!(matches!(
        f.core.forward(&f.user, f.mailbox, oversized, true),
        Err(Error::Size)
    ));
    assert_eq!(f.core.drafts(&f.user, 0, 10).unwrap().items.len(), 1);
}

#[test]
fn forwarding_preserves_readable_text_and_files_within_draft_limits() {
    let f = setup(0, 0);
    f.core
        .set_signature(&f.user, String::new(), "Signature".into())
        .unwrap();
    for (line, count, truncated) in [
        ("읽기 쉬운 본문", 6_000, false),
        (
            "한글!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!",
            10_000,
            true,
        ),
    ] {
        let mut raw =
            b"Subject: forward\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n".to_vec();
        raw.extend((line.to_owned() + "\r\n").repeat(count).bytes());
        raw.extend_from_slice(b"End of message");
        let uid = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
        let draft = f.core.forward_text(&f.user, f.mailbox, uid).unwrap();
        assert!(draft.content.markdown.starts_with("\n\nSignature\n"));
        assert_eq!(
            draft.content.markdown.ends_with("End of message"),
            !truncated
        );
        assert_eq!(draft.content.markdown.ends_with("> …"), truncated);
    }
    let mut raw =
        b"Content-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\n"
            .to_vec();
    for _ in 0..120_000 {
        raw.extend_from_slice(b"long line\r\n");
    }
    raw.extend_from_slice(
        b"\r\n--x\r\nContent-Disposition: attachment; filename=kept.txt\r\n\r\nkept\r\n--x--\r\n",
    );
    let uid = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
    let draft = f.core.forward(&f.user, f.mailbox, uid, true).unwrap();
    assert!(draft.content.markdown.ends_with("> …"));
    assert_eq!(draft.attachments.len(), 1);
    assert_eq!(draft.attachments[0].name, "kept.txt");
    assert_eq!(draft.attachments[0].bytes, 4);
}

#[test]
fn domain_ownership_proof_is_isolated_and_survives_restart() {
    let f = setup(0, 0);
    let other = f.core.create_domain(&f.admin, "other.example", 0).unwrap();
    let settings = rmail_core::DnsSettings {
        hostname: "mx.example.com".into(),
        ipv4: None,
        ipv6: None,
        ipv6_confirmed: false,
    };
    let plan = f
        .core
        .set_dns_settings(&f.admin, f.domain, settings)
        .unwrap();
    assert!(!plan.zone_file().unwrap().contains("_rmail-verify"));
    assert!(
        operator_ownership_challenge(f.dir.path(), "example.com")
            .unwrap()
            .is_none()
    );
    let proof = f.core.ownership_challenge(&f.admin, f.domain).unwrap();
    assert!(proof.verified_at.is_none());
    assert_eq!(proof.record.fqdn, "_rmail-verify.example.com.");
    let other_value = f
        .core
        .ownership_challenge(&f.admin, other)
        .unwrap()
        .record
        .value;
    assert_ne!(proof.record.value, other_value);
    let zone = f
        .core
        .dns_plan(&f.admin, f.domain)
        .unwrap()
        .zone_file()
        .unwrap();
    assert!(zone.contains(&proof.record.value));
    assert!(!zone.contains(&other_value));
    assert!(
        f.core
            .confirm_ownership(&f.admin, f.domain, other_value)
            .is_err()
    );
    assert!(
        f.core
            .confirm_ownership(&f.user, f.domain, proof.record.value.clone())
            .is_err()
    );
    assert!(
        f.core
            .ownership_challenge(&f.admin, f.domain)
            .unwrap()
            .verified_at
            .is_none()
    );
    let stamp = f
        .core
        .confirm_ownership(&f.admin, f.domain, proof.record.value.clone())
        .unwrap();
    drop(f.core);
    let offline = operator_ownership_challenge(f.dir.path(), "EXAMPLE.COM.")
        .unwrap()
        .unwrap();
    assert_eq!(offline.verified_at, Some(stamp));
    assert_eq!(offline.record.value, proof.record.value);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let saved = core.ownership_challenge(&f.admin, f.domain).unwrap();
    let domains = core.managed_domains(&f.admin, 0, 10).unwrap().items;
    assert_eq!(domains[0].ownership_verified_at, Some(stamp));
    assert_eq!(domains[1].ownership_verified_at, None);
    assert_eq!(saved.verified_at, Some(stamp));
    assert_eq!(saved.record.value, proof.record.value);
    assert!(
        core.ownership_challenge(&f.admin, other)
            .unwrap()
            .verified_at
            .is_none()
    );
}

#[test]
fn restore_revokes_pending_forwarding_codes_and_preserves_confirmed_routes() {
    let f = setup(0, 0);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let verified = "confirmed@recipient.test";
    db.execute(
        "INSERT INTO forward_destinations(account,verified,requested_at) VALUES(?,?,0)",
        rusqlite::params![f.account, verified],
    )
    .unwrap();
    f.core
        .set_forward_route(&f.user, Some(verified.into()))
        .unwrap();
    let pending = "replacement@recipient.test";
    f.core.request_destination(&f.user, pending).unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    let mut message = String::new();
    f.core
        .delivery_body(&job)
        .unwrap()
        .read_to_string(&mut message)
        .unwrap();
    let code = message
        .lines()
        .find(|line| line.len() == 64 && line.bytes().all(|c| c.is_ascii_hexdigit()))
        .unwrap();
    f.core
        .finish_delivery(job, rmail_core::DeliveryOutcome::Delivered(250))
        .unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let destination = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    restore(&snapshot, &destination).unwrap();
    let restored = MailCore::new(LocalStore::start(&destination).unwrap());
    assert!(restored.destination(&f.user).is_err());
    let login = restored.login("admin@example.com", PASSWORD).unwrap();
    let state = restored.destination(&login).unwrap();
    assert!(state.enabled && state.pending.is_none() && state.expires_at.is_none());
    assert_eq!(state.verified.as_deref(), Some(verified));
    assert!(matches!(
        restored.confirm_destination(&login, code.into()),
        Err(Error::Invalid)
    ));
    assert_eq!(
        f.core.destination(&f.user).unwrap().pending.as_deref(),
        Some(pending)
    );
    f.core.confirm_destination(&f.user, code.into()).unwrap();
    verify_backup(&snapshot).unwrap();
}

#[test]
fn hosted_forwarding_checks_the_account_domain_for_every_new_delivery() {
    let f = setup(0, 0);
    let target = "outside@external.test";
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "INSERT INTO forward_destinations(account,verified,requested_at) VALUES(?,?,0)",
        rusqlite::params![f.account, target],
    )
    .unwrap();
    f.core
        .set_forward_route(&f.user, Some(target.into()))
        .unwrap();
    f.core
        .create_alias(&f.admin, f.domain, "team", f.account)
        .unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap())
        .require_verified_forwarding_domain(true);
    let other = core.create_domain(&f.admin, "other.test", 0).unwrap();
    let verify = |domain| {
        let proof = core.ownership_challenge(&f.admin, domain).unwrap();
        core.confirm_ownership(&f.admin, domain, proof.record.value)
            .unwrap();
    };
    verify(other);
    let proof = core.ownership_challenge(&f.admin, f.domain).unwrap();
    assert!(proof.verified_at.is_none());
    let state = core.destination(&f.user).unwrap();
    assert!(state.domain_verification_required && !state.enabled);
    assert!(matches!(
        core.request_destination(&f.user, "new@remote.test"),
        Err(Error::ForwardingDomainUnverified)
    ));
    assert!(matches!(
        core.set_forward_route(&f.user, Some(target.into())),
        Err(Error::ForwardingDomainUnverified)
    ));
    assert!(matches!(
        core.confirm_destination(&f.user, "0".repeat(64)),
        Err(Error::ForwardingDomainUnverified)
    ));
    let recipients = || vec!["team@example.com".into()];
    let body = b"From: admin@example.com\r\nSubject: routed\r\n\r\nmessage\r\n";
    core.receive_from("sender@outside.test", recipients(), &body[..])
        .unwrap();
    core.submit(&f.user, "admin@example.com", recipients(), &body[..])
        .unwrap();
    assert!(core.claim_delivery().unwrap().is_none());
    assert_eq!(core.mailbox_status(&f.user, f.mailbox).unwrap().messages, 2);
    verify(f.domain);
    let state = core.destination(&f.user).unwrap();
    assert!(!state.domain_verification_required && state.enabled);
    core.receive_from("sender@outside.test", recipients(), &body[..])
        .unwrap();
    let job = core.claim_delivery().unwrap().unwrap();
    assert_eq!(job.recipient, target);
    core.finish_delivery(job, rmail_core::DeliveryOutcome::Delivered(250))
        .unwrap();
    assert!(core.claim_delivery().unwrap().is_none());
    core.request_destination(&f.user, "new@remote.test")
        .unwrap();
    assert_eq!(
        core.claim_delivery().unwrap().unwrap().recipient,
        "new@remote.test"
    );
}

#[test]
fn hosted_ownership_rechecks_bound_outages_reject_stale_results_and_resume() {
    use rmail_core::VerificationStatus::{Invalid, Missing, Unreachable, Verified};
    let f = setup(0, 0);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    let target = "owner@external.test";
    db.execute(
        "INSERT INTO forward_destinations(account,verified,requested_at) VALUES(?,?,0)",
        rusqlite::params![f.account, target],
    )
    .unwrap();
    f.core
        .set_forward_route(&f.user, Some(target.into()))
        .unwrap();
    let proof = f.core.ownership_challenge(&f.admin, f.domain).unwrap();
    let stamp = f
        .core
        .confirm_ownership(&f.admin, f.domain, proof.record.value)
        .unwrap();
    assert!(f.core.next_ownership_check().unwrap().is_none());
    let core = f.core.require_verified_forwarding_domain(true);
    assert!(core.next_ownership_check().unwrap().is_none());
    let report = || {
        core.dns_plan(&f.admin, f.domain)
            .unwrap()
            .forwarding_ownership
            .unwrap()
    };
    let scheduled = report();
    assert!(scheduled.permitted);
    assert!(
        matches!(scheduled.recheck, rmail_core::OwnershipRecheck::Scheduled { at } if at == stamp + 86400)
    );
    let due = || {
        db.execute(
            "UPDATE ownership_rechecks SET due_at=0 WHERE domain=?",
            [f.domain],
        )
        .unwrap();
        assert_eq!(report().recheck, rmail_core::OwnershipRecheck::Due);
        let (lease, _) = core.next_ownership_check().unwrap().unwrap();
        assert_eq!(lease.domain, f.domain);
        assert!(core.next_ownership_check().unwrap().is_none());
        assert_eq!(report().recheck, rmail_core::OwnershipRecheck::Checking);
        lease
    };
    assert_eq!(
        core.finish_ownership_check(None, due(), Unreachable)
            .unwrap(),
        Some(stamp)
    );
    assert!(core.destination(&f.user).unwrap().enabled);
    let retry = report();
    assert!(retry.permitted);
    assert!(
        matches!(retry.recheck, rmail_core::OwnershipRecheck::Scheduled { at } if at > retry.checked_at && at <= retry.checked_at + 3600)
    );
    let stale = due();
    let (manual, _) = core.begin_ownership_check(&f.admin, f.domain).unwrap();
    assert_eq!(
        core.finish_ownership_check(Some(&f.admin), manual, Missing)
            .unwrap(),
        Some(stamp)
    );
    assert!(matches!(
        core.finish_ownership_check(None, stale, Verified),
        Err(Error::Conflict)
    ));
    core.finish_ownership_check(None, due(), Unreachable)
        .unwrap();
    assert!(!core.destination(&f.user).unwrap().enabled);
    assert!(!report().permitted);
    let receive = || {
        core.receive_from(
            "person@external.test",
            vec!["admin@example.com".into()],
            &b"Subject: check\r\n\r\nhello"[..],
        )
        .unwrap()
    };
    receive();
    assert!(core.claim_delivery().unwrap().is_none());
    assert_eq!(core.mailbox_status(&f.user, f.mailbox).unwrap().messages, 1);
    core.finish_ownership_check(None, due(), Verified).unwrap();
    assert!(core.destination(&f.user).unwrap().enabled);
    receive();
    let job = core.claim_delivery().unwrap().unwrap();
    assert_eq!(job.recipient, target);
    core.finish_delivery(job, rmail_core::DeliveryOutcome::Delivered(250))
        .unwrap();
    db.execute(
        "UPDATE domain_ownership SET verified_at=unixepoch()-259200 WHERE domain=?",
        [f.domain],
    )
    .unwrap();
    core.finish_ownership_check(None, due(), Unreachable)
        .unwrap();
    assert!(
        core.destination(&f.user)
            .unwrap()
            .domain_verification_required
    );
    core.finish_ownership_check(None, due(), Verified).unwrap();
    core.finish_ownership_check(None, due(), Invalid).unwrap();
    let abandoned = due();
    let copies = tempdir().unwrap();
    let snapshot = copies.path().join("snapshot");
    let restored = copies.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    restore(&snapshot, &restored).unwrap();
    let recovered = MailCore::new(LocalStore::start(&restored).unwrap())
        .require_verified_forwarding_domain(true);
    assert!(matches!(
        recovered.finish_ownership_check(None, abandoned, Verified),
        Err(Error::Conflict)
    ));
    let (after_restore, _) = recovered.next_ownership_check().unwrap().unwrap();
    assert_eq!(after_restore.domain, f.domain);
    let login = recovered.login("admin@example.com", PASSWORD).unwrap();
    assert!(!recovered.destination(&login).unwrap().enabled);
    drop(core);
    let restarted = MailCore::new(LocalStore::start(f.dir.path()).unwrap())
        .require_verified_forwarding_domain(true);
    let status = restarted
        .dns_plan(&f.admin, f.domain)
        .unwrap()
        .forwarding_ownership
        .unwrap();
    assert_eq!(status.recheck, rmail_core::OwnershipRecheck::Due);
    assert_eq!(
        restarted.next_ownership_check().unwrap().unwrap().0.domain,
        f.domain
    );
    assert!(
        restarted
            .destination(&f.user)
            .unwrap()
            .domain_verification_required
    );
}

#[test]
fn upgrading_from_schema_60_schedules_existing_ownership_proofs() {
    let f = setup(0, 0);
    let proof = f.core.ownership_challenge(&f.admin, f.domain).unwrap();
    f.core
        .confirm_ownership(&f.admin, f.domain, proof.record.value.clone())
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("DROP TABLE ownership_rechecks; PRAGMA user_version=60;")
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap())
        .require_verified_forwarding_domain(true);
    let (lease, retained) = core.next_ownership_check().unwrap().unwrap();
    assert_eq!(lease.domain, f.domain);
    assert_eq!(retained.record.value, proof.record.value);
    assert!(
        !core
            .destination(&f.user)
            .unwrap()
            .domain_verification_required
    );
}

#[test]
fn external_destination_requires_the_current_mailed_code() {
    use std::io::Read;
    let f = setup(0, 0);
    let mailbox = "outside@example.net";
    assert!(
        f.core
            .request_destination(&f.user, "alias@example.com")
            .is_err()
    );
    f.core.request_destination(&f.user, mailbox).unwrap();
    assert!(
        f.core
            .request_destination(&f.user, "other@example.net")
            .is_err()
    );
    let pending = f.core.destination(&f.user).unwrap();
    assert_eq!(pending.pending.as_deref(), Some(mailbox));
    assert!(pending.verified.is_none());
    let job = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!(job.recipient, mailbox);
    let mut message = String::new();
    f.core
        .delivery_body(&job)
        .unwrap()
        .read_to_string(&mut message)
        .unwrap();
    let code = message
        .lines()
        .find(|l| l.len() == 64 && l.bytes().all(|c| c.is_ascii_hexdigit()))
        .unwrap();
    assert!(f.core.confirm_destination(&f.user, "0".repeat(64)).is_err());
    assert!(f.core.confirm_destination(&f.admin, code.into()).is_err());
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "UPDATE forward_destinations SET requested_at=unixepoch()-1801",
        [],
    )
    .unwrap();
    assert!(f.core.confirm_destination(&f.user, code.into()).is_err());
    assert!(f.core.destination(&f.user).unwrap().pending.is_none());
    f.core.request_destination(&f.user, mailbox).unwrap();
    assert!(f.core.confirm_destination(&f.user, code.into()).is_err());
    let next = f.core.claim_delivery().unwrap().unwrap();
    message.clear();
    f.core
        .delivery_body(&next)
        .unwrap()
        .read_to_string(&mut message)
        .unwrap();
    let code = message
        .lines()
        .find(|l| l.len() == 64 && l.bytes().all(|c| c.is_ascii_hexdigit()))
        .unwrap();
    f.core.confirm_destination(&f.user, code.into()).unwrap();
    assert!(f.core.confirm_destination(&f.user, code.into()).is_err());
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let state = core.destination(&f.user).unwrap();
    assert_eq!(state.verified.as_deref(), Some(mailbox));
    assert!(state.pending.is_none());
    assert!(!state.enabled);
    assert!(
        core.set_forward_route(&f.user, Some("elsewhere@example.net".into()))
            .is_err()
    );
    core.set_forward_route(&f.user, Some(mailbox.into()))
        .unwrap();
    // Both verification messages already counted toward today's sending limit.
    core.set_quota(
        &f.admin,
        rmail_core::QuotaTarget::Account(f.account),
        None,
        Some(2),
    )
    .unwrap();
    let receive = |sender: &str, message: &[u8]| {
        core.receive_from(sender, vec!["admin@example.com".into()], message)
    };
    assert!(matches!(
        receive(
            "writer@example.net",
            b"Return-Path: <writer@example.net>\r\n\r\nbody"
        ),
        Err(Error::SendingLimit)
    ));
    assert!(core.entries(&f.user, f.mailbox, 0, 10).unwrap().is_empty());
    receive("", b"Return-Path: <>\r\n\r\nbounce").unwrap();
    receive(
        "writer@example.net",
        b"Return-Path: <writer@example.net>\r\nAuto-Submitted: auto-replied\r\n\r\nreply",
    )
    .unwrap();
    assert_eq!(core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(), 2);
    assert!(core.destination(&f.user).unwrap().enabled);
    core.clear_destination(&f.user).unwrap();
    assert!(core.destination(&f.user).unwrap().verified.is_none());
    assert!(core.request_destination(&f.user, mailbox).is_err());
}

fn enable_verified_forwarding(f: &Fixture, remote: &str) {
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "INSERT INTO forward_destinations(account,verified,requested_at) VALUES(?,?,unixepoch())",
        rusqlite::params![f.account, remote],
    )
    .unwrap();
    f.core
        .set_forward_route(&f.user, Some(remote.into()))
        .unwrap();
}

#[test]
fn newly_hosted_destinations_cannot_be_confirmed_or_enabled() {
    let f = setup(0, 0);
    let verified = "team@former-external.test";
    let pending = "pending@another.test";
    enable_verified_forwarding(&f, verified);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "UPDATE forward_destinations SET requested_at=0 WHERE account=?",
        [f.account],
    )
    .unwrap();
    f.core.request_destination(&f.user, pending).unwrap();
    let verification = f.core.claim_delivery().unwrap().unwrap();
    let mut body = String::new();
    f.core
        .delivery_body(&verification)
        .unwrap()
        .read_to_string(&mut body)
        .unwrap();
    let code = body
        .lines()
        .find(|line| line.len() == 64 && line.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap();
    f.core.create_domain(&f.admin, "another.test", 0).unwrap();
    let state = f.core.destination(&f.user).unwrap();
    assert!(state.pending.is_none() && state.expires_at.is_none());
    assert!(state.enabled);
    assert_eq!(state.verified.as_deref(), Some(verified));
    assert!(matches!(
        f.core.confirm_destination(&f.user, code.into()),
        Err(Error::Invalid)
    ));
    let receive = || {
        f.core.receive_from(
            "writer@remote.test",
            vec!["admin@example.com".into()],
            MESSAGE,
        )
    };
    receive().unwrap();
    f.core
        .create_domain(&f.admin, "former-external.test", 0)
        .unwrap();
    let state = f.core.destination(&f.user).unwrap();
    assert!(!state.enabled && state.verified.is_none());
    assert!(matches!(
        f.core.set_forward_route(&f.user, Some(verified.into())),
        Err(Error::Invalid)
    ));
    receive().unwrap();
    let accepted = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!(accepted.recipient, verified);
    assert!(f.core.claim_delivery().unwrap().is_none());
    assert_eq!(
        f.core.mailbox_status(&f.user, f.mailbox).unwrap().messages,
        2
    );
}

#[test]
fn upgrading_revokes_local_forwarding_but_preserves_external_replacement() {
    let f = setup(0, 0);
    f.core.create_domain(&f.admin, "former.test", 0).unwrap();
    let stale = r#""team@desk"@former.test"#;
    enable_verified_forwarding(&f, stale);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute("UPDATE forward_destinations SET requested_at=0", [])
        .unwrap();
    let replacement = "new@sub.former.test";
    f.core.request_destination(&f.user, replacement).unwrap();
    drop(f.core);
    db.pragma_update(None, "user_version", 54).unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let route = core.destination(&f.user).unwrap();
    assert!(!route.enabled && route.verified.is_none());
    assert_eq!(route.pending.as_deref(), Some(replacement));
    assert!(route.expires_at.is_some());
    let job = core.claim_delivery().unwrap().unwrap();
    assert_eq!(job.recipient, replacement);
}

#[test]
fn forwarded_usage_counts_accepted_routes_once_within_domain_budget() {
    use rmail_core::{DeliveryOutcome, QuotaTarget};
    let f = setup(0, 0);
    let remote = "outside@example.net";
    enable_verified_forwarding(&f, remote);
    f.core
        .create_alias(&f.admin, f.domain, "team", f.account)
        .unwrap();
    f.core
        .set_quota(&f.admin, QuotaTarget::Domain(f.domain), None, Some(1))
        .unwrap();
    let other = f.core.create_domain(&f.admin, "other.example", 0).unwrap();
    let count = |domain| {
        f.core
            .domain_traffic(&f.admin, domain)
            .unwrap()
            .last()
            .unwrap()
            .forwarded_deliveries
    };
    let receive = || {
        f.core.receive_from(
            "writer@remote.test",
            vec!["team@example.com".into(), "admin@example.com".into()],
            MESSAGE,
        )
    };
    assert_eq!(count(f.domain), Some(0));
    receive().unwrap();
    assert!(matches!(receive(), Err(Error::SendingLimit)));
    let job = f.core.claim_delivery().unwrap().unwrap();
    let id = job.id;
    f.core
        .finish_delivery(job, DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    f.core.retry_delivery(&f.admin, id).unwrap();
    let retry = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(retry, DeliveryOutcome::Delivered(250))
        .unwrap();
    assert_eq!(count(f.domain), Some(1));
    assert_eq!(count(other), Some(0));
    assert_eq!(
        f.core.mailbox_status(&f.user, f.mailbox).unwrap().messages,
        1
    );
}

#[test]
fn restoring_an_inflight_forward_preserves_usage_without_counting_retries() {
    let f = setup(0, 0);
    let destination = "outside@remote.test";
    enable_verified_forwarding(&f, destination);
    let receive = |core: &MailCore<LocalStore>| {
        core.receive_from(
            "writer@other.test",
            vec!["admin@example.com".into()],
            MESSAGE,
        )
    };
    receive(&f.core).unwrap();
    let original = f.core.claim_delivery().unwrap().unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    verify_backup(&snapshot).unwrap();
    restore(&snapshot, &restored).unwrap();
    let recovered = MailCore::new(LocalStore::start(&restored).unwrap());
    let admin = recovered.login("root", PASSWORD).unwrap();
    let total = || {
        recovered
            .monthly_forwarding(&admin, f.domain)
            .unwrap()
            .iter()
            .map(|month| month.deliveries)
            .sum::<i64>()
    };
    assert_eq!(total(), 1);
    let retry = recovered.claim_delivery().unwrap().unwrap();
    assert_eq!(
        (retry.id, retry.attempt),
        (original.id, original.attempt + 1)
    );
    assert_eq!(retry.recipient, destination);
    recovered
        .finish_delivery(retry, rmail_core::DeliveryOutcome::Delivered(250))
        .unwrap();
    assert_eq!(total(), 1);
    receive(&recovered).unwrap();
    assert_eq!(total(), 2);
}

#[test]
fn backup_detects_unreadable_or_missing_forwarding_counts() {
    let f = setup(0, 0);
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let destination = work.path().join("restore");
    backup(f.dir.path(), &snapshot).unwrap();
    drop(f.core);
    for change in [
        "UPDATE domain_forwarded_traffic SET deliveries=0.5",
        "UPDATE domain_forwarded_traffic SET deliveries=0,utc_day='invalid'",
        "DELETE FROM domain_forwarded_traffic",
    ] {
        for root in [f.dir.path(), &snapshot] {
            Connection::open(root.join("database/mailserver.db"))
                .unwrap()
                .execute(change, [])
                .unwrap();
        }
        for err in [
            doctor(f.dir.path()).unwrap_err(),
            backup(f.dir.path(), &destination).unwrap_err(),
            verify_backup(&snapshot).unwrap_err(),
            restore(&snapshot, &destination).unwrap_err(),
        ] {
            assert_eq!(
                err.to_string(),
                format!("Invalid forwarding usage for domain {}", f.domain)
            );
        }
        assert!(!destination.exists());
    }
}

#[test]
fn monthly_forwarding_scopes_counts_and_fills_empty_calendar_months() {
    let f = setup(0, 0);
    let other = f.core.create_domain(&f.admin, "elsewhere.test", 0).unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    for (id, offset, count) in [
        (f.domain, "-3 months", 2),
        (f.domain, "-2 months", 4),
        (other, "-2 months", 17),
    ] {
        db.execute(
            "INSERT INTO domain_forwarded_traffic(domain,utc_day,deliveries)
            VALUES(?,unixepoch('now','start of month',?)/86400,?)",
            rusqlite::params![id, offset, count],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO domain_forwarded_traffic(domain,utc_day,deliveries)
        VALUES(?,unixepoch('now','start of month','-1 month','-1 day')/86400,5)",
        [f.domain],
    )
    .unwrap();
    let usage = || f.core.monthly_forwarding(&f.admin, f.domain).unwrap();
    let months = usage();
    assert!(months.windows(2).all(|pair| pair[0].month > pair[1].month));
    assert_eq!(
        months
            .iter()
            .map(|m| (m.deliveries, m.complete))
            .collect::<Vec<_>>(),
        [(0, false), (0, true), (9, true), (2, false)]
    );
    db.execute("INSERT INTO domain_forwarded_traffic(domain,utc_day) VALUES(?,unixepoch('now','start of month','-20 months')/86400)",[f.domain]).unwrap();
    let months = usage();
    assert_eq!(months.len(), 12);
    assert!(months[11].complete);
}

#[test]
fn forwarding_measurement_begins_on_upgrade_without_recounting_old_jobs() {
    let f = setup(0, 0);
    enable_verified_forwarding(&f, "external@other.test");
    f.core
        .receive_from(
            "writer@remote.test",
            vec!["admin@example.com".into()],
            MESSAGE,
        )
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch(
        "DROP TRIGGER start_forwarded_traffic;
        DROP TRIGGER count_forwarded_traffic;
        DROP TABLE domain_forwarded_traffic;
        UPDATE domain_mail_traffic SET utc_day=utc_day-1;
        PRAGMA user_version=53;",
    )
    .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let days = core.domain_traffic(&f.admin, f.domain).unwrap();
    assert_eq!(days.len(), 2);
    assert_eq!(days[0].forwarded_deliveries, None);
    assert_eq!(days[1].forwarded_deliveries, Some(0));
    let job = core.claim_delivery().unwrap().unwrap();
    core.finish_delivery(job, rmail_core::DeliveryOutcome::Delivered(250))
        .unwrap();
    core.receive_from(
        "writer@remote.test",
        vec!["admin@example.com".into()],
        MESSAGE,
    )
    .unwrap();
    assert_eq!(
        core.domain_traffic(&f.admin, f.domain).unwrap()[1].forwarded_deliveries,
        Some(1)
    );
}

#[test]
fn forwarding_uses_the_whole_auto_submitted_field() {
    let f = setup(0, 0);
    let remote = "outside@example.net";
    enable_verified_forwarding(&f, remote);
    for (sender, header, forward) in [
        (
            "author@example.net",
            "Auto-Submitted: (human (author))\r\n\tNO (manual; input); source=editor",
            true,
        ),
        (
            "author@example.net",
            "Auto-Submitted: no\r\n auto-replied",
            false,
        ),
        (
            "author@example.net",
            "Auto-Submitted: auto-replied; source=vacation",
            false,
        ),
        ("author@example.net", "X-RMail-Forwarded: yes", false),
        ("", "Auto-Submitted: no", false),
    ] {
        let message = format!("Return-Path: <{sender}>\r\n{header}\r\n\r\nbody\r\n");
        f.core
            .receive_from(sender, vec!["admin@example.com".into()], message.as_bytes())
            .unwrap();
        let queued = f.core.claim_delivery().unwrap();
        assert_eq!(
            queued.as_ref().map(|job| job.recipient.as_str()),
            forward.then_some(remote)
        );
        if let Some(job) = queued {
            f.core
                .finish_delivery(job, rmail_core::DeliveryOutcome::Delivered(250))
                .unwrap();
        }
    }
    assert_eq!(
        f.core.mailbox_status(&f.user, f.mailbox).unwrap().messages,
        5
    );
}

#[test]
fn local_submissions_follow_mailbox_rules_and_deduplicate_explicit_remote_recipients() {
    let f = setup(0, 0);
    let recipient = "admin@example.com";
    let remote = "outside@example.net";
    f.core
        .create_account(&f.admin, f.domain, "writer", PASSWORD, 0)
        .unwrap();
    let writer = f.core.login("writer@example.com", PASSWORD).unwrap();
    enable_verified_forwarding(&f, remote);
    let draft = f
        .core
        .save_draft(
            &writer,
            None,
            rmail_core::DraftContent {
                to: recipient.into(),
                subject: "Local draft".into(),
                markdown: "Webmail body".into(),
                ..Default::default()
            },
        )
        .unwrap();
    f.core
        .send_draft(&writer, draft.id, draft.revision)
        .unwrap();
    let forwarded = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!(forwarded.sender, recipient);
    assert_eq!(forwarded.recipient, remote);
    assert_eq!(
        forwarded.original_sender.as_deref(),
        Some("writer@example.com")
    );
    let send = |recipients| {
        f.core.submit(
            &writer,
            "writer@example.com",
            recipients,
            b"From: writer@example.com\r\nSubject: submission\r\n\r\nbody\r\n".as_slice(),
        )
    };
    send(vec![recipient.into(), remote.into()]).unwrap();
    let direct = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!(direct.sender, "writer@example.com");
    assert_eq!(direct.recipient, remote);
    assert_eq!(direct.original_sender, None);
    assert!(f.core.claim_delivery().unwrap().is_none());
    f.core
        .update_sender_rule(&f.user, None, "writer@example.com", Some(true))
        .unwrap();
    send(vec![recipient.into()]).unwrap();
    assert!(f.core.claim_delivery().unwrap().is_none());
    assert_eq!(
        f.core.mailbox_status(&f.user, f.mailbox).unwrap().messages,
        2
    );
    let spam = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Spam")
        .unwrap();
    assert_eq!(f.core.mailbox_status(&f.user, spam.id).unwrap().messages, 1);
}

#[test]
fn administrator_activity_is_atomic_scoped_and_durable() {
    let f = setup(0, 0);
    assert!(matches!(f.core.overview(&f.user), Err(Error::Denied)));
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_event BEFORE INSERT ON admin_events BEGIN SELECT RAISE(ABORT,'audit unavailable'); END").unwrap();
    assert!(matches!(
        f.core.set_account_active(&f.admin, f.account, false),
        Err(Error::Storage)
    ));
    assert!(f.core.mailboxes(&f.user, f.account).is_ok());
    db.execute_batch("DROP TRIGGER refuse_event").unwrap();
    f.core
        .reset_account_password(&f.admin, f.account, "replacement passphrase")
        .unwrap();
    for _ in 0..2 {
        f.core
            .set_account_active(&f.admin, f.account, false)
            .unwrap();
    }
    f.core.set_domain_active(&f.admin, f.domain, false).unwrap();
    drop(db);
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let events = core.overview(&f.admin).unwrap().recent_events;
    assert_eq!(events.len(), 5);
    assert_eq!(events[4].action, "domain_created");
    assert_eq!(events[3].action, "account_created");
    assert_eq!(events[0].action, "domain_disabled");
    assert_eq!(events[0].subject, "example.com");
    assert_eq!(events[1].action, "account_disabled");
    assert_eq!(events[1].subject, "admin@example.com");
    assert_eq!(events[2].action, "password_reset");
    assert!(events.iter().all(|e| e.actor == "root" && e.occurred > 0));
}

#[test]
fn quota_audit_tracks_actual_changes_and_rolls_back_failed_records() {
    use rmail_core::QuotaTarget;
    let f = setup(12, 24);
    f.core
        .grant_domain_admin(&f.admin, f.domain, f.account)
        .unwrap();
    let account = QuotaTarget::Account(f.account);
    let domain = QuotaTarget::Domain(f.domain);
    f.core.set_quota(&f.user, account, Some(10), None).unwrap();
    f.core.set_quota(&f.user, account, Some(10), None).unwrap();
    f.core.set_quota(&f.admin, domain, None, Some(5)).unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_limit_audit BEFORE INSERT ON admin_events BEGIN SELECT RAISE(ABORT,'audit unavailable'); END").unwrap();
    assert!(
        f.core
            .set_quota(&f.user, account, Some(20), Some(9))
            .is_err()
    );
    let limits = f.core.quota_usage(&f.user, account).unwrap();
    assert_eq!((limits.quota, limits.daily_limit), (10, 0));
    let events = f.core.overview(&f.admin).unwrap().recent_events;
    let changes: Vec<_> = events
        .iter()
        .filter(|event| event.action.ends_with("_limits_changed"))
        .map(|event| {
            (
                event.action.as_str(),
                event.actor.as_str(),
                event.subject.as_str(),
            )
        })
        .collect();
    assert_eq!(
        changes,
        [
            ("domain_limits_changed", "root", "example.com"),
            (
                "account_limits_changed",
                "admin@example.com",
                "admin@example.com"
            ),
        ]
    );
}

#[test]
fn delegated_administration_and_account_creation_are_attributed() {
    let f = setup(0, 0);
    let domain = f.core.create_domain(&f.admin, "second.example", 0).unwrap();
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("CREATE TRIGGER refuse_grant BEFORE INSERT ON admin_events BEGIN SELECT RAISE(ABORT,'audit unavailable'); END").unwrap();
    assert!(matches!(
        f.core.grant_domain_admin(&f.admin, domain, f.account),
        Err(Error::Storage)
    ));
    assert!(matches!(
        f.core.create_account(&f.user, domain, "first", PASSWORD, 0),
        Err(Error::Denied)
    ));
    db.execute_batch("DROP TRIGGER refuse_grant").unwrap();
    f.core
        .grant_domain_admin_by_address(&f.admin, domain, "admin@example.com")
        .unwrap();
    f.core
        .grant_domain_admin(&f.admin, domain, f.account)
        .unwrap();
    f.core
        .create_account(&f.user, domain, "first", PASSWORD, 0)
        .unwrap();
    for _ in 0..2 {
        f.core
            .revoke_domain_admin(&f.admin, domain, f.account)
            .unwrap();
    }
    assert!(matches!(
        f.core
            .create_account(&f.user, domain, "second", PASSWORD, 0),
        Err(Error::Denied)
    ));
    let events = f.core.overview(&f.admin).unwrap().recent_events;
    assert_eq!(events.len(), 6);
    assert_eq!(events[0].action, "admin_revoked");
    assert_eq!(events[2].action, "admin_granted");
    for index in [0, 2] {
        assert_eq!(events[index].actor, "root");
        assert_eq!(events[index].subject, "admin@example.com → second.example");
    }
    assert_eq!(events[1].action, "account_created");
    assert_eq!(events[1].actor, "admin@example.com");
    assert_eq!(events[1].subject, "first@second.example");
}

#[test]
fn daily_traffic_counts_committed_envelopes_and_survives_restart() {
    let f = setup(0, 0);
    let local = "admin@example.com";
    let body = b"From: admin@example.com\r\n\r\nmessage\r\n";
    let recipients = || vec![local.to_owned(), local.to_owned()];
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "INSERT INTO daily_mail_traffic VALUES(unixepoch()/86400-9,3,4)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO domain_mail_traffic(domain,utc_day,received) VALUES(?,unixepoch()/86400-9,7)",
        [f.domain],
    )
    .unwrap();
    f.core.deliver_local(recipients(), &body[..]).unwrap();
    assert!(
        f.core
            .deliver_local(vec![local.into(), "unknown@example.com".into()], &body[..])
            .is_err()
    );
    f.core
        .submit(
            &f.user,
            local,
            vec![local.into(), "external@example.net".into()],
            &body[..],
        )
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    f.core
        .finish_delivery(job, rmail_core::DeliveryOutcome::Temporary(Some(451)))
        .unwrap();
    assert!(
        f.core
            .submit(
                &f.user,
                local,
                vec!["unknown@example.com".into()],
                &body[..]
            )
            .is_err()
    );
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let days = core.overview(&f.admin).unwrap().server.daily_traffic;
    assert_eq!(days.len(), 7);
    for pair in days.windows(2) {
        assert_eq!(pair[0].utc_day + 1, pair[1].utc_day);
    }
    assert!(
        days[..6]
            .iter()
            .all(|d| d.received == 0 && d.submitted == 0)
    );
    assert_eq!((days[6].received, days[6].submitted), (1, 1));
    assert!(days[..6].iter().all(|day| day.spam_deliveries.is_none()));
    assert_eq!(days[6].spam_deliveries, Some(0));
    let scoped = core.domain_traffic(&f.admin, f.domain).unwrap();
    assert_eq!(scoped.len(), 7);
    assert!(
        scoped[..6]
            .iter()
            .all(|day| (day.received, day.submitted, day.spam_deliveries) == (0, 0, Some(0)))
    );
    let today = scoped.last().unwrap();
    assert_eq!(
        (today.received, today.submitted, today.spam_deliveries),
        (1, 1, Some(0))
    );
}

#[test]
fn schema_49_sender_rules_survive_the_server_policy_migration() {
    let f = setup(0, 0);
    f.core
        .update_sender_rule(&f.admin, f.domain, "domain.test", Some(true))
        .unwrap();
    f.core
        .update_sender_rule(&f.user, None, "personal.test", Some(false))
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("DROP TABLE server_sender_rules; PRAGMA user_version=49")
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert!(
        core.sender_rules(&f.admin, rmail_core::RuleScope::Server, "", 10)
            .unwrap()
            .items
            .is_empty()
    );
    let domain = core.sender_rules(&f.admin, f.domain, "", 10).unwrap().items;
    assert_eq!(
        (domain[0].sender.as_str(), domain[0].spam),
        ("domain.test", true)
    );
    let personal = core.sender_rules(&f.user, None, "", 10).unwrap().items;
    assert_eq!(
        (personal[0].sender.as_str(), personal[0].spam),
        ("personal.test", false)
    );
}

#[test]
fn disguised_attachment_is_recoverable_and_sender_exceptions_are_scoped() {
    let f = setup(0, 0);
    enable_verified_forwarding(&f, "external@example.net");
    let other = f
        .core
        .create_account(&f.admin, f.domain, "second", PASSWORD, 0)
        .unwrap();
    let other_user = f.core.login("second@example.com", PASSWORD).unwrap();
    let sender = "author@sender.test";
    f.core
        .update_sender_rule(&other_user, None, sender, Some(false))
        .unwrap();
    // Inert header markers only, carried as a base64 MIME attachment.
    let original = concat!(
        "Subject: Receipt\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n",
        "--b\r\nContent-Type: text/plain\r\n\r\nReceipt attached.\r\n",
        "--b\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=Receipt.PDF.exe\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\n", "TVoAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAQAAAAFBFAAA=", "\r\n--b--\r\n"
    ).as_bytes();
    f.core
        .receive_from(
            sender,
            vec!["admin@example.com".into(), "second@example.com".into()],
            original,
        )
        .unwrap();
    let spam = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|f| f.name == "Spam")
        .unwrap()
        .id;
    let uid = f.core.entries(&f.user, spam, 0, 10).unwrap()[0].uid;
    let mut retained = Vec::new();
    std::io::Read::read_to_end(&mut f.core.open(&f.user, spam, uid).unwrap(), &mut retained)
        .unwrap();
    assert_eq!(retained, original);
    assert!(
        f.core
            .entries(&f.user, f.mailbox, 0, 10)
            .unwrap()
            .is_empty()
    );
    let inbox = f
        .core
        .mailboxes(&other_user, other)
        .unwrap()
        .into_iter()
        .find(|f| f.name == "Inbox")
        .unwrap()
        .id;
    assert_eq!(f.core.entries(&other_user, inbox, 0, 10).unwrap().len(), 1);
    assert!(f.core.claim_delivery().unwrap().is_none());
}

#[test]
fn schema_56_gains_default_content_policy_and_missing_policy_is_detected() {
    let f = setup(0, 0);
    drop(f.core);
    let path = f.dir.path().join("database/mailserver.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE spam_content_policy; PRAGMA user_version=56")
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(core.content_threshold(&f.admin).unwrap(), 1);
    drop(core);
    let db = Connection::open(&path).unwrap();
    db.execute("DELETE FROM spam_content_policy", []).unwrap();
    drop(db);
    assert!(LocalStore::start(f.dir.path()).is_err());
}

#[test]
fn upgrading_from_schema_58_preserves_domain_policy_for_existing_mail_users() {
    let f = setup(0, 0);
    f.core
        .update_domain_threshold(&f.admin, f.domain, Some(2))
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("DROP TABLE account_content_policy; PRAGMA user_version=58")
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(core.domain_threshold(&f.admin, f.domain).unwrap(), Some(2));
    assert_eq!(core.threshold_override(&f.user, None).unwrap(), None);
}

#[test]
fn personal_content_threshold_is_private_and_inherits_live_domain_policy() {
    let f = setup(0, 0);
    let peer = f
        .core
        .create_account(&f.admin, f.domain, "peer", PASSWORD, 0)
        .unwrap();
    let peer_user = f.core.login("peer@example.com", PASSWORD).unwrap();
    f.core
        .update_domain_threshold(&f.admin, f.domain, Some(1))
        .unwrap();
    f.core
        .update_threshold_override(&f.user, None, Some(3))
        .unwrap();
    assert!(
        f.core
            .update_threshold_override(&f.user, None, Some(0))
            .is_err()
    );
    assert!(
        f.core
            .update_threshold_override(&f.admin, None, Some(2))
            .is_err()
    );
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(core.threshold_override(&f.user, None).unwrap(), Some(3));
    assert_eq!(core.threshold_override(&peer_user, None).unwrap(), None);
    let receive = || {
        core.receive_from("sender@example.net", vec!["admin@example.com".into(), "peer@example.com".into()],
        b"Content-Type: text/html\r\n\r\n<a href='https://shop.test@outside.test'>shop.test</a>".as_slice()).unwrap()
    };
    let counts = |user: &SessionToken, account| {
        let folders = core.mailboxes(user, account).unwrap();
        let count = |name| {
            let id = folders
                .iter()
                .find(|folder| folder.name == name)
                .unwrap()
                .id;
            core.entries(user, id, 0, 10).unwrap().len()
        };
        (count("Inbox"), count("Spam"))
    };
    receive();
    assert_eq!(counts(&f.user, f.account), (1, 0));
    assert_eq!(counts(&peer_user, peer), (0, 1));
    core.update_threshold_override(&f.user, None, None).unwrap();
    receive();
    assert_eq!(counts(&f.user, f.account), (1, 1));
    core.update_domain_threshold(&f.admin, f.domain, Some(2))
        .unwrap();
    receive();
    assert_eq!(counts(&f.user, f.account), (2, 1));
    assert_eq!(counts(&peer_user, peer), (1, 2));
}

#[test]
fn schema_57_keeps_the_server_threshold_and_existing_domains_inherit() {
    let f = setup(0, 0);
    f.core.set_content_threshold(&f.admin, 2).unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("DROP TABLE domain_content_policy; PRAGMA user_version=57")
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(core.content_threshold(&f.admin).unwrap(), 2);
    assert_eq!(core.domain_threshold(&f.admin, f.domain).unwrap(), None);
}

#[test]
fn delegated_domain_content_threshold_routes_each_recipient_and_can_inherit_again() {
    let f = setup(0, 0);
    let other = f.core.create_domain(&f.admin, "other.test", 0).unwrap();
    let peer = f
        .core
        .create_account(&f.admin, other, "peer", PASSWORD, 0)
        .unwrap();
    let peer_user = f.core.login("peer@other.test", PASSWORD).unwrap();
    let inbox = f
        .core
        .mailboxes(&peer_user, peer)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Inbox")
        .unwrap()
        .id;
    assert!(matches!(
        f.core.update_domain_threshold(&f.user, f.domain, Some(2)),
        Err(Error::Denied)
    ));
    f.core
        .grant_domain_admin(&f.admin, f.domain, f.account)
        .unwrap();
    assert_eq!(f.core.domain_threshold(&f.user, f.domain).unwrap(), None);
    assert!(matches!(
        f.core.domain_threshold(&f.user, other),
        Err(Error::Denied)
    ));
    assert!(matches!(
        f.core.update_domain_threshold(&f.user, other, Some(3)),
        Err(Error::Denied)
    ));
    assert!(matches!(
        f.core.update_domain_threshold(&f.user, f.domain, Some(4)),
        Err(Error::Invalid)
    ));
    f.core
        .update_domain_threshold(&f.user, f.domain, Some(2))
        .unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(core.domain_threshold(&f.user, f.domain).unwrap(), Some(2));
    let deliver = || {
        core.receive_from("sender@example.net", vec!["admin@example.com".into(), "peer@other.test".into()],
        b"Content-Type: text/html\r\n\r\n<a href='https://shop.test@outside.test'>shop.test</a>".as_slice()).unwrap()
    };
    deliver();
    let counts = || {
        (
            core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(),
            core.entries(&peer_user, inbox, 0, 10).unwrap().len(),
        )
    };
    assert_eq!(counts(), (1, 0));
    core.update_domain_threshold(&f.user, f.domain, None)
        .unwrap();
    deliver();
    assert_eq!(counts(), (1, 0));
    core.set_content_threshold(&f.admin, 3).unwrap();
    deliver();
    assert_eq!(counts(), (2, 1));
    for (user, account, expected) in [(&f.user, f.account, 1), (&peer_user, peer, 2)] {
        let spam = core
            .mailboxes(user, account)
            .unwrap()
            .into_iter()
            .find(|m| m.name == "Spam")
            .unwrap()
            .id;
        assert_eq!(core.entries(user, spam, 0, 10).unwrap().len(), expected);
    }
}

#[test]
fn content_threshold_survives_restart_and_governs_inbound_delivery() {
    let f = setup(0, 0);
    assert_eq!(f.core.content_threshold(&f.admin).unwrap(), 1);
    assert!(matches!(
        f.core.content_threshold(&f.user),
        Err(Error::Denied)
    ));
    assert!(matches!(
        f.core.set_content_threshold(&f.user, 2),
        Err(Error::Denied)
    ));
    for invalid in [0, 4] {
        assert!(matches!(
            f.core.set_content_threshold(&f.admin, invalid),
            Err(Error::Invalid)
        ));
    }
    f.core.set_content_threshold(&f.admin, 3).unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    assert_eq!(core.content_threshold(&f.admin).unwrap(), 3);
    let html = r#"<a href="https://shop.test@outside.test">shop.test</a>"#;
    let attachment = concat!(
        "--b\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=Receipt.PDF.exe\r\n",
        "Content-Transfer-Encoding: base64\r\n\r\nTVoAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAQAAAAFBFAAA=\r\n"
    );
    for extra in ["", attachment] {
        let raw = format!(
            "Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/html\r\n\r\n{html}\r\n{extra}--b--\r\n"
        );
        core.receive_from(
            "sender@example.net",
            vec!["admin@example.com".into()],
            raw.as_bytes(),
        )
        .unwrap();
    }
    let spam = core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|folder| folder.name == "Spam")
        .unwrap()
        .id;
    assert_eq!(core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(), 1);
    assert_eq!(core.entries(&f.user, spam, 0, 10).unwrap().len(), 1);
}

#[test]
fn inbound_links_require_corresponding_display_and_userinfo_to_quarantine() {
    let f = setup(0, 0);
    for (href, label) in [
        ("https://tracker.example/click", "https://shop.example"),
        ("https://alice@shop.example", "shop.example"),
        ("https://shop.example@outside.example", "shop.example"),
    ] {
        let original =
            format!("Content-Type: text/html; charset=utf-8\r\n\r\n<a href=\"{href}\">{label}</a>");
        f.core
            .receive_from(
                "sender@example.net",
                vec!["admin@example.com".into()],
                original.as_bytes(),
            )
            .unwrap();
    }
    let spam = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|folder| folder.name == "Spam")
        .unwrap()
        .id;
    assert_eq!(f.core.entries(&f.user, f.mailbox, 0, 10).unwrap().len(), 2);
    let messages = f.core.entries(&f.user, spam, 0, 10).unwrap();
    assert_eq!(messages.len(), 1);
    let mut source = String::new();
    std::io::Read::read_to_string(
        &mut f.core.open(&f.user, spam, messages[0].uid).unwrap(),
        &mut source,
    )
    .unwrap();
    assert!(source.contains("shop.example@outside.example"));
}

#[test]
fn spam_traffic_counts_committed_recipient_copies_only() {
    let f = setup(0, 0);
    let second = f
        .core
        .create_account(&f.admin, f.domain, "second", PASSWORD, 0)
        .unwrap();
    let second_user = f.core.login("second@example.com", PASSWORD).unwrap();
    f.core
        .create_alias(&f.admin, f.domain, "also", f.account)
        .unwrap();
    f.core
        .update_sender_rule(&f.admin, f.domain, "sender.test", Some(true))
        .unwrap();
    let receive = |addresses: &[&str]| {
        f.core.receive_from(
            "news@sender.test",
            addresses.iter().map(|a| a.to_string()).collect(),
            &b"Subject: hello\r\n\r\nbody\r\n"[..],
        )
    };
    let recipients = [
        "admin@example.com",
        "also@example.com",
        "second@example.com",
    ];
    receive(&recipients).unwrap();
    f.core
        .update_sender_rule(&second_user, None, "sender.test", Some(false))
        .unwrap();
    receive(&recipients).unwrap();
    assert!(receive(&["admin@example.com", "missing@example.com"]).is_err());
    let inbox = f
        .core
        .mailboxes(&second_user, second)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Inbox")
        .unwrap()
        .id;
    let uid = f.core.entries(&second_user, inbox, 0, 10).unwrap()[0].uid;
    f.core
        .classify_message(&second_user, inbox, uid, true)
        .unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let stats = core.overview(&f.admin).unwrap().server;
    assert_eq!(stats.daily_traffic.last().unwrap().spam_deliveries, Some(3));
    assert_eq!(stats.daily_traffic.last().unwrap().received, 2);
    let scoped = core.domain_traffic(&f.admin, f.domain).unwrap();
    let day = scoped.last().unwrap();
    assert_eq!((day.received, day.spam_deliveries), (2, Some(3)));
}

#[test]
fn one_envelope_counts_once_for_each_addressed_domain() {
    let f = setup(0, 0);
    let second = f.core.create_domain(&f.admin, "second.example", 0).unwrap();
    f.core
        .create_account(&f.admin, second, "support", PASSWORD, 0)
        .unwrap();
    f.core
        .create_alias(&f.admin, f.domain, "also", f.account)
        .unwrap();
    f.core
        .deliver_local(
            vec![
                "admin@example.com".into(),
                "also@example.com".into(),
                "support@second.example".into(),
            ],
            &b"Subject: shared\r\n\r\nbody"[..],
        )
        .unwrap();
    for id in [f.domain, second] {
        let days = f.core.domain_traffic(&f.admin, id).unwrap();
        assert_eq!(days.last().unwrap().received, 1);
    }
    assert_eq!(
        f.core
            .server_statistics(&f.admin)
            .unwrap()
            .daily_traffic
            .last()
            .unwrap()
            .received,
        1
    );
}

#[test]
fn draft_sender_is_owned_at_save_and_delivery() {
    let f = setup(0, 0);
    let other = f
        .core
        .create_account(&f.admin, f.domain, "second", PASSWORD, 0)
        .unwrap();
    for (alias, account) in [
        ("help", f.account),
        ("support", f.account),
        ("other", other),
    ] {
        f.core
            .create_alias(&f.admin, f.domain, alias, account)
            .unwrap();
    }
    f.core
        .set_catch_all(&f.admin, f.domain, Some(f.account))
        .unwrap();
    let first = f.core.sender_identities(&f.user, "", 1).unwrap();
    assert_eq!(first.primary, "admin@example.com");
    assert_eq!(first.aliases.items, ["help@example.com"]);
    let last = f
        .core
        .sender_identities(&f.user, first.aliases.next.as_deref().unwrap(), 1)
        .unwrap();
    assert_eq!(last.aliases.items, ["support@example.com"]);
    assert!(last.aliases.next.is_none());
    let content = |sender: &str| rmail_core::DraftContent {
        from: sender.into(),
        to: "outside@example.net".into(),
        markdown: "signed body".into(),
        ..Default::default()
    };
    for bad in [
        "other@example.com",
        "unregistered@example.com",
        "elsewhere@example.net",
    ] {
        assert!(matches!(
            f.core.save_draft(&f.user, None, content(bad)),
            Err(Error::Denied)
        ));
    }
    let d = f
        .core
        .save_draft(&f.user, None, content("HELP@EXAMPLE.COM"))
        .unwrap();
    assert_eq!(d.content.from, "help@example.com");
    f.core.remove_alias(&f.admin, f.domain, "help").unwrap();
    f.core
        .create_alias(&f.admin, f.domain, "help", other)
        .unwrap();
    assert!(matches!(
        f.core.send_draft(&f.user, d.id, d.revision),
        Err(Error::Denied)
    ));
    assert!(f.core.claim_delivery().unwrap().is_none());
    let saved = f.core.draft(&f.user, d.id).unwrap();
    assert_eq!(saved.content.from, "help@example.com");
    let fixed = f
        .core
        .save_draft(
            &f.user,
            Some((d.id, d.revision)),
            content("support@example.com"),
        )
        .unwrap();
    f.core
        .send_draft(&f.user, fixed.id, fixed.revision)
        .unwrap();
    let job = f.core.claim_delivery().unwrap().unwrap();
    assert_eq!(job.sender, "support@example.com");
    let sent = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|folder| folder.name == "Sent")
        .unwrap();
    let messages = f.core.message_list(&f.user, sent.id, 0, 10).unwrap();
    assert_eq!(
        messages.items[0].from_address.as_deref(),
        Some("support@example.com")
    );
}

#[test]
fn answered_flag_commits_with_submission_and_only_on_the_reply_source() {
    let f = setup(0, 0);
    let raw = b"From: missing@example.com\r\nMessage-ID: <thread@example.com>\r\nSubject: Inquiry\r\n\r\nBody\r\n";
    let uid = f.core.append(&f.user, f.mailbox, raw.as_slice()).unwrap();
    f.core.set_flags(&f.user, f.mailbox, uid, 4).unwrap();
    f.core
        .transfer(
            &f.user,
            f.mailbox,
            f.mailbox,
            vec![uid],
            rmail_core::Transfer::Copy,
        )
        .unwrap();
    let flags = |core: &MailCore<LocalStore>| {
        core.entries(&f.user, f.mailbox, 0, 10)
            .unwrap()
            .into_iter()
            .map(|entry| entry.flags)
            .collect::<Vec<_>>()
    };
    let discarded = f.core.reply(&f.user, f.mailbox, uid, false).unwrap();
    f.core
        .discard_draft(&f.user, discarded.id, discarded.revision)
        .unwrap();
    let mut reply = f.core.reply(&f.user, f.mailbox, uid, false).unwrap();
    assert_eq!(flags(&f.core), [4, 4]);
    assert!(matches!(
        f.core.send_draft(&f.user, reply.id, reply.revision),
        Err(Error::Missing)
    ));
    assert_eq!(flags(&f.core), [4, 4]);
    reply.content.to = "recipient@outside.test".into();
    let reply = f
        .core
        .save_draft(&f.user, Some((reply.id, reply.revision)), reply.content)
        .unwrap();
    let copy = f
        .core
        .copy_draft(&f.user, reply.id, reply.content, vec![])
        .unwrap();
    f.core
        .discard_draft(&f.user, reply.id, reply.revision)
        .unwrap();
    drop(f.core);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    core.send_draft(&f.user, copy.id, copy.revision).unwrap();
    assert_eq!(flags(&core), [6, 4]);

    // Expunging the source detaches its drafts while preserving the quoted reply.
    let reply = core.reply(&f.user, f.mailbox, uid, true).unwrap();
    core.set_flags(&f.user, f.mailbox, uid, 8).unwrap();
    core.expunge(&f.user, f.mailbox).unwrap();
    let mut content = reply.content;
    content.to = "other@outside.test".into();
    let reply = core
        .save_draft(&f.user, Some((reply.id, reply.revision)), content)
        .unwrap();
    core.send_draft(&f.user, reply.id, reply.revision).unwrap();
    assert_eq!(flags(&core), [4]);
}

#[test]
fn reply_identity_uses_only_owned_visible_recipients() {
    let f = setup(0, 0);
    for alias in ["help", "support"] {
        f.core
            .create_alias(&f.admin, f.domain, alias, f.account)
            .unwrap();
    }
    f.core
        .set_catch_all(&f.admin, f.domain, Some(f.account))
        .unwrap();
    for (headers, expected_sender, expected_cc) in [
        (
            "To: TEAM@outside.test, unknown@example.com\r\nCc: HeLp@example.com, SUPPORT@example.com",
            "help@example.com",
            "TEAM@outside.test, unknown@example.com",
        ),
        (
            "To: ADMIN@example.com, help@example.com\r\nCc: external@outside.test",
            "",
            "external@outside.test",
        ),
        (
            "To: support@outside.test\r\nBcc: help@example.com\r\nDelivered-To: support@example.com",
            "",
            "support@outside.test",
        ),
    ] {
        let raw = format!("From: person@outside.test\r\n{headers}\r\nSubject: reply\r\n\r\nBody");
        f.core
            .deliver_local(vec!["unlisted@example.com".into()], raw.as_bytes())
            .unwrap();
        let uid = f.core.message_list(&f.user, f.mailbox, 0, 1).unwrap().items[0]
            .entry
            .uid;
        let draft = f.core.reply(&f.user, f.mailbox, uid, true).unwrap();
        assert_eq!(draft.content.from, expected_sender);
        assert_eq!(draft.content.to, "person@outside.test");
        assert_eq!(draft.content.cc, expected_cc);
        assert!(draft.content.bcc.is_empty());
    }
}

#[test]
fn locally_failed_dmarc_quarantines_before_sender_exceptions_and_forwarding() {
    use rmail_core::{DmarcCheck, DmarcStatus, InboundChecks};
    let f = setup(0, 0);
    f.core
        .update_threshold_override(&f.user, None, Some(3))
        .unwrap();
    let sender = "sender@origin.example";
    f.core
        .update_sender_rule(&f.user, None, sender, Some(false))
        .unwrap();
    enable_verified_forwarding(&f, "external@other.test");
    let spam = f
        .core
        .mailboxes(&f.user, f.account)
        .unwrap()
        .into_iter()
        .find(|m| m.name == "Spam")
        .unwrap()
        .id;
    let raw = &b"From: Author <author@example.net>\r\nAuthentication-Results: other; dmarc=pass\r\n\r\nbody\r\n"[..];
    for (status, policy, envelope, quarantine) in [
        (DmarcStatus::Fail, "quarantine", sender, true),
        (DmarcStatus::Fail, "reject", "", true),
        (DmarcStatus::Fail, "none", sender, false),
        (DmarcStatus::Pass, "reject", sender, false),
        (DmarcStatus::TemporaryError, "reject", sender, false),
        (DmarcStatus::Unchecked, "quarantine", sender, false),
    ] {
        let folder = if quarantine { spam } else { f.mailbox };
        let before = f.core.mailbox_status(&f.user, folder).unwrap().messages;
        let queued = f.core.queue_entries(&f.admin, 0, 50).unwrap().len();
        f.core
            .receive_inspected(envelope, vec!["admin@example.com".into()], raw, |_| {
                Ok(InboundChecks {
                    dmarc: Some(DmarcCheck {
                        domain: Some("example.net".into()),
                        status,
                        policy: Some(policy.into()),
                    }),
                    ..Default::default()
                })
            })
            .unwrap();
        assert_eq!(
            f.core.mailbox_status(&f.user, folder).unwrap().messages,
            before + 1
        );
        let entry = f
            .core
            .entries(&f.user, folder, 0, 50)
            .unwrap()
            .pop()
            .unwrap();
        let mut stored = Vec::new();
        f.core
            .open(&f.user, folder, entry.uid)
            .unwrap()
            .read_to_end(&mut stored)
            .unwrap();
        assert_eq!(stored, raw);
        assert_eq!(
            f.core.queue_entries(&f.admin, 0, 50).unwrap().len(),
            queued + usize::from(!quarantine)
        );
    }
}

#[test]
fn app_passwords_are_device_scoped_and_revoked_with_sessions() {
    use rmail_core::SessionSource::{Imap, Smtp, Web};
    let f = setup(0, 0);
    let login = "admin@example.com";
    let (id, phone) = f.core.create_app_password(&f.user, "Phone").unwrap();
    let (_, laptop) = f.core.create_app_password(&f.user, "Laptop").unwrap();
    assert!(f.core.create_app_password(&f.admin, "Admin").is_err());
    assert_eq!(f.core.app_passwords(&f.user).unwrap()[0].label, "Phone");
    assert!(f.core.login_from(login, &phone, Web).is_err());
    let imap = f.core.login_from(login, &phone, Imap).unwrap();
    let smtp = f.core.login_from(login, &phone, Smtp).unwrap();
    let other = f.core.login_from(login, &laptop, Imap).unwrap();
    f.core
        .create_account(&f.admin, f.domain, "other", PASSWORD, 0)
        .unwrap();
    let stranger = f.core.login("other@example.com", PASSWORD).unwrap();
    assert!(f.core.revoke_app_password(&stranger, id).is_err());
    assert!(
        f.core
            .login_from("other@example.com", &phone, Imap)
            .is_err()
    );
    f.core.revoke_app_password(&f.user, id).unwrap();
    for connection in [imap, smtp] {
        assert!(f.core.validate_session(&connection).is_err());
    }
    assert!(f.core.login_from(login, &phone, Smtp).is_err());
    f.core.validate_session(&other).unwrap();
    f.core
        .change_password(&f.user, PASSWORD, "changed primary passphrase")
        .unwrap();
    assert!(f.core.validate_session(&other).is_err());
    assert!(f.core.login_from(login, &laptop, Imap).is_err());
}

#[test]
fn schema_44_login_history_upgrades_without_guessing_the_device() {
    use rmail_core::SessionSource::Imap;
    let f = setup(0, 0);
    let (id, secret) = f.core.create_app_password(&f.user, "Tablet").unwrap();
    let session = f
        .core
        .login_from("admin@example.com", &secret, Imap)
        .unwrap();
    drop(f.core);
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute_batch("ALTER TABLE login_history DROP COLUMN app_label; ALTER TABLE originals DROP COLUMN sha256; PRAGMA user_version=44;")
        .unwrap();
    drop(db);
    let core = MailCore::new(LocalStore::start(f.dir.path()).unwrap());
    let events = core.login_history(&f.user, 0, 100).unwrap().items;
    assert!(events.iter().any(|e| e.source == "imap" && e.success));
    assert!(events.iter().all(|e| e.app_label.is_none()));
    let sessions = core.active_sessions(&session, 0, 100).unwrap().items;
    assert!(
        sessions
            .iter()
            .any(|s| s.current && s.app_label.as_deref() == Some("Tablet"))
    );
    core.login_from("admin@example.com", &secret, Imap).unwrap();
    core.revoke_app_password(&f.user, id).unwrap();
    let events = core.login_history(&f.user, 0, 100).unwrap().items;
    assert_eq!(events[0].app_label.as_deref(), Some("Tablet"));
}

fn remove_app_password_schema(db: &Connection) {
    db.execute_batch(
        "ALTER TABLE login_history DROP COLUMN app_label;
        DROP TABLE two_factor;
        DROP INDEX session_app_password;
        ALTER TABLE sessions DROP COLUMN app_password;
        DROP TABLE app_passwords;",
    )
    .unwrap();
}

#[test]
fn restoring_backup_does_not_reactivate_a_revoked_device() {
    let f = setup(0, 0);
    let (id, secret) = f.core.create_app_password(&f.user, "Phone").unwrap();
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let destination = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    f.core.revoke_app_password(&f.user, id).unwrap();
    restore(&snapshot, &destination).unwrap();
    let restored = MailCore::new(LocalStore::start(&destination).unwrap());
    let login = "admin@example.com";
    let user = restored.login(login, PASSWORD).unwrap();
    assert!(restored.app_passwords(&user).unwrap().is_empty());
    assert!(
        restored
            .login_from(login, &secret, rmail_core::SessionSource::Imap)
            .is_err()
    );
}

#[test]
fn two_factor_survives_restore_and_online_reset_but_allows_offline_recovery() {
    let f = setup(0, 0);
    let login = "admin@example.com";
    let db = Connection::open(f.dir.path().join("database/mailserver.db")).unwrap();
    db.execute(
        "INSERT INTO two_factor(principal,secret,last_counter)
                SELECT id,'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ',1 FROM principals WHERE login=?",
        [login],
    )
    .unwrap();
    drop(db);
    f.core
        .reset_account_password(&f.admin, f.account, "new managed passphrase")
        .unwrap();
    assert!(f.core.login(login, "new managed passphrase").is_err());
    let work = tempdir().unwrap();
    let snapshot = work.path().join("snapshot");
    let restored = work.path().join("restored");
    backup(f.dir.path(), &snapshot).unwrap();
    restore(&snapshot, &restored).unwrap();
    let db = Connection::open(restored.join("database/mailserver.db")).unwrap();
    let counter: i64 = db
        .query_row("SELECT last_counter FROM two_factor", [], |row| row.get(0))
        .unwrap();
    assert!(counter > 1);
    drop(db);
    let recovered = MailCore::new(LocalStore::start(&restored).unwrap());
    assert!(recovered.login(login, "new managed passphrase").is_err());
    recovered
        .reset_password_offline(login, "new offline passphrase")
        .unwrap();
    assert!(recovered.login(login, "new offline passphrase").is_err());
    recovered
        .recover_authenticator_offline(login, "new recovery passphrase")
        .unwrap();
    let session = recovered.login(login, "new recovery passphrase").unwrap();
    assert!(!recovered.two_factor_enabled(&session).unwrap());
}

#[test]
fn domain_sender_rule_audit_tracks_only_authorized_changes() {
    let f = setup(0, 0);
    let edit = |spam| {
        f.core
            .update_sender_rule(&f.user, f.domain, "Sender.Test", spam)
    };
    assert!(matches!(edit(Some(true)), Err(Error::Denied)));
    f.core
        .grant_domain_admin(&f.admin, f.domain, f.account)
        .unwrap();
    edit(Some(true)).unwrap();
    edit(Some(true)).unwrap();
    edit(Some(false)).unwrap();
    edit(None).unwrap();
    edit(None).unwrap();
    f.core
        .update_sender_rule(&f.user, None, "private.test", Some(true))
        .unwrap();
    let events = f
        .core
        .audit_events(&f.admin, 0, 100, Default::default())
        .unwrap()
        .items;
    assert!(
        events
            .iter()
            .all(|event| !event.subject.contains("private.test"))
    );
    let changes: Vec<_> = events
        .iter()
        .filter(|event| event.action.starts_with("domain_sender_"))
        .collect();
    assert_eq!(
        changes
            .iter()
            .map(|e| e.action.as_str())
            .collect::<Vec<_>>(),
        [
            "domain_sender_removed",
            "domain_sender_inbox",
            "domain_sender_spam"
        ]
    );
    assert!(
        changes
            .iter()
            .all(|e| e.actor == "admin@example.com" && e.subject == "example.com / sender.test")
    );
}

#[test]
fn admin_mailbox_filters_by_domain_and_folder() {
    let f = setup(0, 0);
    let other = f.core.create_domain(&f.admin, "other.example", 0).unwrap();
    f.core.append(&f.user, f.mailbox, MESSAGE).unwrap();
    assert!(f.core.admin_message_preview(&f.admin, f.mailbox, 1).is_ok());
    assert!(matches!(f.core.admin_message_preview(&f.user, f.mailbox, 1), Err(Error::Denied)));
    let list = |session, domain, folder: &str| {
        f.core.admin_mail_entries(session, domain, folder.to_owned(), 0)
    };
    assert!(list(&f.user, None, "Inbox").is_err());
    assert_eq!(list(&f.admin, None, "Inbox").unwrap().len(), 1);
    assert_eq!(list(&f.admin, Some(f.domain), "Inbox").unwrap()[0].address, "admin@example.com");
    assert!(list(&f.admin, Some(other), "Inbox").unwrap().is_empty());
    assert!(list(&f.admin, None, "Spam").unwrap().is_empty());
    assert!(list(&f.admin, None, "Sent").unwrap().is_empty());
    assert!(list(&f.admin, None, "Trash").unwrap().is_empty());
}

#[test]
fn admin_composition_uses_active_mailbox_and_charges_its_quota() {
    let f = setup(0, 0);
    let send = |session| f.core.admin_send_markdown(session, f.account,
        "admin@example.com".into(), "Compose check".into(), "**Hello**".into(), None);
    assert!(matches!(send(&f.user), Err(Error::Denied)));
    send(&f.admin).unwrap();
    for folder in ["Inbox", "Sent"] {
        let items = f.core.admin_mail_entries(&f.admin, Some(f.domain), folder.into(), 0).unwrap();
        assert_eq!(items.len(), 1);
        let body = f.core.message_preview(&f.user, items[0].mailbox, items[0].uid).unwrap();
        assert!(body.html.unwrap().contains("<strong>Hello</strong>"));
    }
    assert_eq!(f.core.quota_usage(&f.admin, rmail_core::QuotaTarget::Account(f.account)).unwrap().sent_today, 1);
}
