//! Online data-directory snapshots. Pin immutable originals across a SQLite snapshot
//! without holding a write transaction while streaming the message data.
use super::{
    DatabaseCheck, Db, Error, SCHEMA_VERSION, StartupResult, original_name, validate_database,
    validate_metadata,
};
use ring::digest::{Context, SHA256};
use rusqlite::{Connection, OpenFlags};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
    path::Path,
};

/// Keep capacity failures on the same retryable path as ordinary database writes.
pub(super) fn operation_error(error: &(dyn std::error::Error + 'static), fallback: Error) -> Error {
    if let Some(error) = error.downcast_ref::<io::Error>() {
        return match error.kind() {
            kind if super::storage_full(kind) => Error::StorageFull,
            io::ErrorKind::InvalidData => Error::Integrity,
            io::ErrorKind::PermissionDenied => Error::Storage,
            _ => fallback,
        };
    }
    if let Some(error) = error.downcast_ref::<rusqlite::Error>() {
        return match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DiskFull) => Error::StorageFull,
            Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase) => {
                Error::Integrity
            }
            _ => fallback,
        };
    }
    match error.downcast_ref::<Error>() {
        Some(Error::StorageFull) => Error::StorageFull,
        Some(Error::Integrity) => Error::Integrity,
        _ => fallback,
    }
}

pub(super) fn originals_lock(root: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("originals.lock"))
}

const DATABASE: &str = "database/mailserver.db";
const SEAL: &str = "snapshot-v1.sha256";

pub(super) fn names(backups: &Path, after: &str, limit: u16) -> io::Result<Vec<String>> {
    directory(backups)?;
    let mut page = std::collections::BTreeSet::new();
    for entry in fs::read_dir(backups)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || name.as_str() <= after || !entry.file_type()?.is_dir() {
            continue;
        }
        match entry.path().join(SEAL).symlink_metadata() {
            Ok(meta) if meta.is_file() && meta.len() == 64 => {
                page.insert(name);
                if page.len() > usize::from(limit) {
                    page.pop_last();
                }
            }
            Ok(_) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
    }
    Ok(page.into_iter().collect())
}

fn regular(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Required snapshot file is missing",
            )
        } else {
            error
        }
    })?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a regular snapshot file",
        ));
    }
    Ok(())
}

fn directory(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::other("Expected a snapshot directory"));
    }
    Ok(())
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn readonly(path: &Path) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn stream(
    source: &Path,
    destination: Option<&Path>,
    relative: &str,
    checksum: &mut Context,
) -> io::Result<(u64, ring::digest::Digest)> {
    regular(source)?;
    let mut src = File::open(source)?;
    let mut dst = destination.map(private_file).transpose()?;
    let (size, digest) = super::digest_stream(&mut src, dst.as_mut())?;
    if let Some(file) = dst {
        file.sync_all()?;
    }
    checksum.update(relative.as_bytes());
    checksum.update(&[0]);
    checksum.update(digest.as_ref());
    Ok((size, digest))
}

fn visit_keys(
    root: &Path,
    stage: Option<&Path>,
    folder: &str,
    sum: &mut Context,
) -> StartupResult<()> {
    directory(&root.join(folder))?;
    let mut names = fs::read_dir(root.join(folder))?
        .map(|e| {
            e?.file_name()
                .into_string()
                .map_err(|_| io::Error::other("Non-UTF-8 key or certificate name"))
        })
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    for name in names {
        let relative = format!("{folder}/{name}");
        if relative == "keys/remote-setup.token" {
            continue;
        }
        let source = root.join(&relative);
        let target = stage.map(|base| base.join(&relative));
        if fs::symlink_metadata(&source)?.is_dir() {
            if let Some(path) = &target {
                fs::create_dir(path)?;
            }
            visit_keys(root, stage, &relative, sum)?;
        } else {
            stream(&source, target.as_deref(), &relative, sum).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Could not process snapshot file {relative}: {error}"),
                )
            })?;
        }
    }
    if let Some(stage) = stage {
        sync_directory(&stage.join(folder))?;
    }
    Ok(())
}

fn visit_originals(
    db: &Connection,
    schema: i64,
    root: &Path,
    target: Option<&Path>,
    sum: &mut Context,
    mut legacy: Option<&mut BufWriter<File>>,
) -> StartupResult<()> {
    let mut stmt = db.prepare(if schema >= 47 {
        "SELECT id, bytes, sha256 FROM originals ORDER BY id"
    } else {
        "SELECT id, bytes, NULL FROM originals ORDER BY id"
    })?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if !original_name(&id) {
            return Err(Error::Integrity.into());
        }
        let relative = format!("messages/{id}");
        let expected = u64::try_from(row.get::<_, i64>(1)?)?;
        let (actual, digest) = stream(
            &root.join(&relative),
            target.map(|base| base.join(&relative)).as_deref(),
            &relative,
            sum,
        )
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Could not process stored original {relative}: {error}"),
            )
        })?;
        if actual != expected {
            return Err(super::invalid_metadata(format!(
                "Stored original {relative} has {actual} bytes, expected {expected}"
            )));
        }
        let stored: Option<Vec<u8>> = row.get(2)?;
        if stored.is_none()
            && let Some(log) = legacy.as_mut()
        {
            writeln!(log, "{id} {}", hex::encode(digest.as_ref()))?;
        }
        if stored
            .as_deref()
            .is_some_and(|hash| hash != digest.as_ref())
        {
            return Err(super::invalid_metadata(format!(
                "Stored original {relative} failed SHA-256 verification"
            )));
        }
    }
    Ok(())
}

/// Replay only hashes computed from the bytes covered by the verified snapshot seal.
fn restore_legacy_hashes(database: &Path, mut log: BufWriter<File>) -> StartupResult<()> {
    log.flush()?;
    let mut file = log.into_inner()?;
    if file.metadata()?.len() == 0 {
        return Ok(());
    }
    file.rewind()?;
    let mut db = Connection::open(database)?;
    let tx = db.transaction()?;
    {
        let mut update =
            tx.prepare("UPDATE originals SET sha256=? WHERE id=? AND sha256 IS NULL")?;
        for line in BufReader::new(file).lines() {
            let line = line?;
            let (id, digest) = line.split_once(' ').ok_or(Error::Integrity)?;
            update.execute(rusqlite::params![hex::decode(digest)?, id])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn verify_seal(root: &Path, checksum: &str) -> StartupResult<()> {
    let seal = root.join(SEAL);
    regular(&seal)?;
    let mut expected = String::new();
    File::open(seal)?.take(65).read_to_string(&mut expected)?;
    if expected != checksum {
        return Err(super::invalid_metadata("Snapshot checksum mismatch"));
    }
    Ok(())
}

fn snapshot_schema(db: &Connection) -> StartupResult<i64> {
    let schema = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !(17..=SCHEMA_VERSION).contains(&schema) {
        return Err("Unsupported snapshot schema".into());
    }
    validate_database(db, DatabaseCheck::Full)?;
    validate_metadata(db, schema)?;
    Ok(schema)
}

fn visit_identities(
    db: &Connection,
    root: &Path,
    stage: Option<&Path>,
    sum: &mut Context,
) -> StartupResult<()> {
    for folder in ["certificates", "keys"] {
        visit_keys(root, stage, folder, sum)?;
    }
    let invalid = Db(db, stage.unwrap_or(root)).invalid_dkim_domains()?;
    if !invalid.is_empty() {
        return Err(super::invalid_metadata(format!(
            "DKIM signing key unavailable or invalid for {}",
            invalid.join(", ")
        )));
    }
    Ok(())
}

pub fn verify_backup(source: &Path) -> StartupResult<()> {
    let root = source.canonicalize()?;
    directory(&root.join("database"))?;
    directory(&root.join("messages"))?;
    // Inspect precisely the sealed database bytes, independent of SQLite sidecars.
    let scratch = tempfile::tempdir()?;
    let database = scratch.path().join("mailserver.db");
    let mut sum = Context::new(&SHA256);
    stream(&root.join(DATABASE), Some(&database), DATABASE, &mut sum)?;
    let db = readonly(&database)?;
    let schema = snapshot_schema(&db)?;
    visit_originals(&db, schema, &root, None, &mut sum, None)?;
    visit_identities(&db, &root, None, &mut sum)?;
    verify_seal(&root, &hex::encode(sum.finish().as_ref()))
}

pub fn backup(source: &Path, destination: &Path) -> StartupResult<()> {
    snapshot(source, destination, SnapshotKind::Manual)
}

pub fn restore(source: &Path, destination: &Path) -> StartupResult<()> {
    snapshot(source, destination, SnapshotKind::Restore)
}

pub fn scoped_snapshot(
    source: &Path,
    destination: &Path,
    scope: super::BackupScope<'_>,
) -> StartupResult<()> {
    snapshot(source, destination, SnapshotKind::Scoped(scope))
}

enum SnapshotKind<'a> {
    Scoped(super::BackupScope<'a>),
    Manual,
    Scheduled,
    Restore,
}

const SCHEDULED_MARKER: &str = ".rmail-scheduled-v1";

pub fn scheduled_backup(source: &Path, destination: &Path) -> StartupResult<()> {
    snapshot(source, destination, SnapshotKind::Scheduled)
}

fn snapshot(source: &Path, destination: &Path, kind: SnapshotKind<'_>) -> StartupResult<()> {
    let restoring = matches!(kind, SnapshotKind::Restore);
    let root = source.canonicalize()?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let destination = parent.join(
        destination
            .file_name()
            .ok_or("Expected a new directory name")?,
    );
    if fs::symlink_metadata(&destination).is_ok() {
        return Err("Destination already exists".into());
    }
    if parent.starts_with(&root) && (restoring || !parent.starts_with(root.join("backups"))) {
        return Err("Use a separate destination or the server backups directory".into());
    }
    directory(&root.join("database"))?;
    directory(&root.join("messages"))?;
    regular(&root.join(DATABASE))?;
    let guard = if restoring {
        None
    } else {
        let guard = originals_lock(&root)?;
        guard.lock_shared()?;
        Some(guard)
    };
    let mut builder = tempfile::Builder::new();
    builder.prefix(".rmail-snapshot-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(&parent)?;
    let target = stage.path();
    for name in ["database", "messages", "keys", "certificates"] {
        fs::create_dir(target.join(name))?;
    }
    let database = target.join(DATABASE);
    let mut sum = Context::new(&SHA256);
    if restoring {
        stream(&root.join(DATABASE), Some(&database), DATABASE, &mut sum)?;
    } else {
        drop(private_file(&database)?);
        if let SnapshotKind::Scoped(scope) = kind {
            super::scoped_backup::metadata(&root.join(DATABASE), &database, scope)?;
        } else {
            let live = readonly(&root.join(DATABASE))?;
            live.execute(
                "VACUUM INTO ?1",
                [database.to_str().ok_or("Invalid snapshot path")?],
            )?;
        }
        OpenOptions::new().write(true).open(&database)?.sync_all()?;
        stream(&database, None, DATABASE, &mut sum)?;
    }
    let db = readonly(&database)?;
    let schema = snapshot_schema(&db)?;
    let mut legacy = if restoring {
        Some(BufWriter::new(tempfile::tempfile_in(target)?))
    } else {
        None
    };
    visit_originals(&db, schema, &root, Some(target), &mut sum, legacy.as_mut())?;
    drop(guard);
    if matches!(kind, SnapshotKind::Scoped(_)) {
        // Only a selected domain with a published DKIM key carries a signing identity.
        let mut stmt = db.prepare("SELECT name FROM domains JOIN domain_dns ON domain=domains.id WHERE dkim_public IS NOT NULL")?;
        for name in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let relative = Path::new("keys").join(super::dkim::key_name(&name?));
            directory(&root.join("keys"))?;
            let source = root.join(&relative);
            regular(&source)?;
            let mut file = private_file(&target.join(&relative))?;
            io::copy(&mut File::open(source)?, &mut file)?;
            file.sync_all()?;
        }
        visit_identities(&db, target, None, &mut sum)?;
        sync_directory(&target.join("keys"))?;
    } else {
        visit_identities(&db, &root, Some(target), &mut sum)?;
    }
    drop(db);
    let checksum = hex::encode(sum.finish().as_ref());
    if restoring {
        verify_seal(&root, &checksum)?;
        let mut db = Connection::open(&database)?;
        let tx = db.transaction()?;
        tx.execute("DELETE FROM sessions", [])?;
        if schema >= 61 {
            tx.execute("UPDATE ownership_rechecks SET due_at=0,lease=NULL", [])?;
        }
        if schema >= 44 {
            // A code may have been consumed on the original server after this snapshot.
            tx.execute(
                "UPDATE two_factor SET last_counter=max(last_counter,unixepoch()/30+1)",
                [],
            )?;
        }
        if schema >= 43 {
            tx.execute("DELETE FROM app_passwords", [])?;
        }
        if schema >= 26 {
            tx.execute(
                "UPDATE forward_destinations SET pending=NULL,digest=NULL
                 WHERE pending IS NOT NULL OR digest IS NOT NULL",
                [],
            )?;
        }
        tx.commit()?;
        drop(db);
        OpenOptions::new().write(true).open(&database)?.sync_all()?;
        for name in ["queue", "logs", "temporary", "backups"] {
            fs::create_dir(target.join(name))?;
        }
        private_file(&target.join("server.lock"))?.sync_all()?;
        if schema < SCHEMA_VERSION {
            drop(super::LocalStore::start(target)?);
        }
        if let Some(log) = legacy {
            restore_legacy_hashes(&database, log)?;
        }
        super::search::check_restored_index(target)?;
    } else {
        let mut seal = private_file(&target.join(SEAL))?;
        seal.write_all(checksum.as_bytes())?;
        seal.sync_all()?;
        if matches!(kind, SnapshotKind::Scheduled) {
            let mut marker = private_file(&target.join(SCHEDULED_MARKER))?;
            marker.write_all(
                destination
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or("Invalid daily snapshot name")?
                    .as_bytes(),
            )?;
            marker.sync_all()?;
        }
    }
    sync_directory(&target.join("database"))?;
    sync_directory(&target.join("messages"))?;
    sync_directory(target)?;
    publish(target, &destination)?;
    let _ = stage.keep();
    sync_directory(&parent)?;
    Ok(())
}

/// Retire a scheduler-owned snapshot. The hidden name lets a later run finish
/// an interrupted deletion without exposing a partially deleted backup to restore.
pub fn retire_scheduled_backup(backups: &Path, name: &str) -> StartupResult<()> {
    if !name.starts_with("daily-")
        || name
            .bytes()
            .any(|c| !c.is_ascii_alphanumeric() && c != b'-')
    {
        return Err("Invalid daily snapshot name".into());
    }
    directory(backups)?;
    let path = backups.join(name);
    let retired = backups.join(format!(".expired-{name}"));
    let owned = |candidate: &Path| -> io::Result<bool> {
        let marker = candidate.join(SCHEDULED_MARKER);
        if !candidate.symlink_metadata()?.is_dir() {
            return Ok(false);
        }
        let metadata = match marker.symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        Ok(metadata.is_file()
            && metadata.len() == name.len() as u64
            && fs::read(marker)? == name.as_bytes())
    };
    if !retired.try_exists()? {
        if !owned(&path)? {
            return Ok(());
        }
        // An operator may have repurposed the directory. Leave additional files
        // in place together with their snapshot instead of moving the directory.
        for entry in fs::read_dir(&path)? {
            let filename = entry?.file_name();
            if !matches!(
                filename.to_str(),
                Some("database" | "messages" | "certificates" | "keys" | SEAL | SCHEDULED_MARKER)
            ) {
                return Ok(());
            }
        }
        publish(&path, &retired)?;
        sync_directory(backups)?;
    }
    if owned(&retired)? {
        for folder in ["database", "messages", "certificates", "keys"] {
            match fs::remove_dir_all(retired.join(folder)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                result => result?,
            }
        }
        for file in [SEAL, SCHEDULED_MARKER] {
            match fs::remove_file(retired.join(file)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                result => result?,
            }
        }
        fs::remove_dir(retired)?;
        sync_directory(backups)?;
    }
    Ok(())
}

#[cfg(unix)]
fn publish(source: &Path, destination: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(
        CWD,
        source,
        CWD,
        destination,
        RenameFlags::NOREPLACE,
    )?)
}
#[cfg(windows)]
use super::publish_windows as publish;

#[cfg(test)]
mod inventory_tests {
    use super::*;

    #[test]
    fn inventory_skips_staging_directories_and_non_snapshot_entries() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            "visible",
            ".rmail-snapshot-temp",
            ".expired-daily-2026-12-01",
            "partial",
        ] {
            let dir = root.path().join(name);
            fs::create_dir(&dir).unwrap();
            if name != "partial" {
                fs::write(dir.join(SEAL), "0".repeat(64)).unwrap();
            }
        }
        fs::write(root.path().join("notes.txt"), "operator notes").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.path().join("visible"), root.path().join("linked"))
                .unwrap();
            std::os::unix::fs::symlink(
                root.path().join("visible").join(SEAL),
                root.path().join("partial").join(SEAL),
            )
            .unwrap();
        }
        assert_eq!(names(root.path(), "", 10).unwrap(), ["visible"]);
    }
}
