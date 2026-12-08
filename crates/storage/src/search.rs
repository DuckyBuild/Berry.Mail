//! One searchable document per immutable original, shared by all folder entries.
use super::{DbResult, Error, Result, io_error, original_name};
pub(super) use rmail_core::extract_search_document as extract;
use rusqlite::{Connection, params};
use std::{fs::File, path::Path};

pub(super) use rmail_core::normalize_search_text as normalize;

pub(super) fn phrase(literal: &str) -> String {
    format!("\"{}\"", literal.replace('"', "\"\""))
}

pub(super) fn insert(db: &Connection, id: &str, text: &str) -> Result<()> {
    db.execute(
        "INSERT INTO search_documents(original,content) VALUES(?,?)",
        params![id, normalize(text).as_ref()],
    )
    .db()?;
    Ok(())
}
pub(super) fn insert_addresses(db: &Connection, id: &str, fields: &(String, String)) -> Result<()> {
    db.execute(
        "INSERT INTO search_addresses(original,sender,recipient) VALUES(?,?,?)",
        params![
            id,
            normalize(&fields.0).as_ref(),
            normalize(&fields.1).as_ref()
        ],
    )
    .db()?;
    Ok(())
}

fn open_original(root: &Path, id: &str) -> Result<File> {
    if !original_name(id) {
        return Err(Error::Integrity);
    }
    let path = root.join("messages").join(id);
    if !path.symlink_metadata().map_err(io_error)?.is_file() {
        return Err(Error::Integrity);
    }
    File::open(path).map_err(io_error)
}

fn verified_original(root: &Path, id: &str, size: i64, hash: Option<Vec<u8>>) -> Result<File> {
    let mut file = open_original(root, id)?;
    super::verify_original_file(&mut file, size, hash.as_deref())?;
    Ok(file)
}

pub(super) fn backfill_addresses(db: &Connection, root: &Path) -> Result<()> {
    let mut stmt = db
        .prepare(
            "SELECT id,bytes,sha256 FROM originals o WHERE NOT EXISTS
        (SELECT 1 FROM search_addresses a WHERE a.original=o.id)",
        )
        .db()?;
    let mut rows = stmt.query([]).db()?;
    while let Some(row) = rows.next().db()? {
        let id: String = row.get(0).db()?;
        let file = verified_original(root, &id, row.get(1).db()?, row.get(2).db()?)?;
        let fields = rmail_core::extract_search_addresses(file)?;
        insert_addresses(db, &id, &fields)?;
    }
    Ok(())
}
fn backfill(db: &Connection, root: &Path) -> Result<()> {
    let mut stmt = db
        .prepare(
            "SELECT o.id,o.bytes,o.sha256 FROM originals o WHERE NOT EXISTS
        (SELECT 1 FROM search_documents d WHERE d.original=o.id)",
        )
        .db()?;
    let mut rows = stmt.query([]).db()?;
    while let Some(row) = rows.next().db()? {
        let id: String = row.get(0).db()?;
        let file = verified_original(root, &id, row.get(1).db()?, row.get(2).db()?)?;
        insert(db, &id, &extract(file)?)?;
    }
    Ok(())
}

/// Regenerate searchable text from originals while holding the data directory lock.
pub fn rebuild_search(root: &Path) -> super::StartupResult<()> {
    let directory = rmail_system::DataDirectory::acquire(root, false)?;
    let mut db = Connection::open_with_flags(
        directory.path.join("database/mailserver.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    let schema: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if schema != super::SCHEMA_VERSION {
        return Err(
            "Start the server once to migrate this database before rebuilding search".into(),
        );
    }
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;

    let tx = db.transaction()?;
    rebuild_documents(&tx, &directory.path)?;
    tx.execute(REBUILD_ADDRESSES, [])?;
    tx.execute("DELETE FROM search_addresses", [])?;
    backfill_addresses(&tx, &directory.path)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn rebuild_documents(db: &Connection, root: &Path) -> super::StartupResult<()> {
    // Repair the derived index before invoking delete triggers on the content table.
    db.execute(REBUILD_FTS, [])?;
    db.execute("DELETE FROM search_documents", [])?;
    backfill(db, root)?;
    Ok(())
}

const REBUILD_ADDRESSES: &str = "INSERT INTO address_search(address_search) VALUES('rebuild')";
const REBUILD_FTS: &str = "INSERT INTO message_search(message_search) VALUES('rebuild')";

/// A snapshot can faithfully preserve an incomplete derived index. Repair
/// only the staged restore, while its originals and database are private.
pub(super) fn check_restored_index(root: &Path) -> super::StartupResult<()> {
    const CHECK_FTS: &str =
        "INSERT INTO message_search(message_search,rank) VALUES('integrity-check',1)";
    let mut db = Connection::open_with_flags(
        root.join("database/mailserver.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
    )?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
    let tx = db.transaction()?;
    for (check, rebuild) in [
        (CHECK_FTS, REBUILD_FTS),
        (
            "INSERT INTO address_search(address_search,rank) VALUES('integrity-check',1)",
            REBUILD_ADDRESSES,
        ),
    ] {
        match tx.execute(check, []) {
            Ok(_) => (),
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.extended_code == rusqlite::ffi::SQLITE_CORRUPT_VTAB =>
            {
                tx.execute(rebuild, [])?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    // Insert missing documents through the same FTS maintenance triggers as delivery.
    backfill(&tx, root)?;
    backfill_addresses(&tx, root)?;
    tx.commit()?;
    Ok(())
}
