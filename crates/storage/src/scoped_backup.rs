//! Project the selected tenant into an empty schema so unrelated database pages,
//! FTS segments and credentials can never be published in a scoped snapshot.
use super::{LocalStore, SCHEMA_VERSION, StartupResult};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

use rmail_core::BackupScope;

pub(super) fn metadata(source: &Path, output: &Path, scope: BackupScope<'_>) -> StartupResult<()> {
    let scratch = tempfile::tempdir_in(output.parent().ok_or("Missing destination parent")?)?;
    drop(LocalStore::start(scratch.path())?);
    let mut db = Connection::open(scratch.path().join("database/mailserver.db"))?;
    db.execute(
        "ATTACH DATABASE ? AS live",
        [source.to_str().ok_or("Invalid database path")?],
    )?;
    db.execute_batch("PRAGMA foreign_keys=ON")?;
    let tx = db.transaction()?;
    let version: i64 = tx.query_row("PRAGMA live.user_version", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        return Err("Start the current server to migrate the source before a scoped backup".into());
    }
    let (domain, local) = match scope {
        BackupScope::Domain(name) => (name.to_ascii_lowercase(), None),
        BackupScope::Account(address) => {
            let address = rmail_core::normalize_recipient(address)?;
            let (local, domain) = address
                .rsplit_once('@')
                .ok_or("Expected an account address")?;
            (domain.to_owned(), Some(local.to_ascii_lowercase()))
        }
    };
    let domain_id: i64 = tx
        .query_row("SELECT id FROM live.domains WHERE name=?", [&domain], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or(rmail_core::Error::Missing)?;
    tx.execute_batch(
        "CREATE TEMP TABLE selected_accounts(id INTEGER PRIMARY KEY, owner INTEGER NOT NULL)",
    )?;
    let accounts = tx.execute("INSERT INTO selected_accounts SELECT id,owner FROM live.accounts WHERE domain=?1 AND (?2 IS NULL OR local=?2)", rusqlite::params![domain_id,local])?;
    if local.is_some() && accounts != 1 {
        return Err(rmail_core::Error::Missing.into());
    }
    if local.is_some() {
        tx.execute("INSERT INTO main.domains(id,name,active,quota) SELECT id,name,active,0 FROM live.domains WHERE id=?", [domain_id])?;
    } else {
        tx.execute(
            "INSERT INTO main.domains SELECT * FROM live.domains WHERE id=?",
            [domain_id],
        )?;
    }
    tx.execute_batch(include_str!("scoped_mailboxes.sql"))?;
    if local.is_none() {
        tx.execute_batch(include_str!("scoped_domain.sql"))?;
    }
    tx.commit()?;
    db.execute("DETACH DATABASE live", [])?;
    db.execute(
        "VACUUM main INTO ?",
        [output.to_str().ok_or("Invalid output path")?],
    )?;
    Ok(())
}
