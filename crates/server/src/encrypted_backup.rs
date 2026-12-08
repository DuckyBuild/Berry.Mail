//! Stream a consistent server snapshot into an interoperable age-encrypted tar file.
use age::{Decryptor, Encryptor, secrecy::ExposeSecret, x25519};
use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Seek, Write},
    path::{Component, Path},
};
use tempfile::{NamedTempFile, TempDir};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn scratch(directory: &Path) -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".rmail-private-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    builder.tempdir_in(directory)
}

pub(super) fn publish(file: NamedTempFile, destination: &Path) -> Result<()> {
    file.as_file().sync_all()?;
    file.persist_noclobber(destination)?;
    #[cfg(unix)]
    File::open(parent(destination))?.sync_all()?;
    Ok(())
}

pub fn keygen(path: &Path) -> Result<()> {
    let key = x25519::Identity::generate();
    let mut file = NamedTempFile::new_in(parent(path))?;
    writeln!(file, "# public key: {}", key.to_public())?;
    writeln!(file, "{}", key.to_string().expose_secret())?;
    publish(file, path)?;
    println!("{}", key.to_public());
    Ok(())
}

pub fn create(
    data: &Path,
    output: &Path,
    recipient: &str,
    scope: Option<rmail_storage::BackupScope<'_>>,
) -> Result<()> {
    let recipient: x25519::Recipient = recipient.parse()?;
    let data = data.canonicalize()?;
    let target = parent(output).canonicalize()?;
    if target.starts_with(&data) && !target.starts_with(data.join("backups")) {
        return Err("Use a separate destination or the server backups directory".into());
    }
    if output.try_exists()? {
        return Err("Destination already exists".into());
    }
    let mut file = NamedTempFile::new_in(&target)?;
    write_archive(&data, &recipient, file.as_file_mut(), scope)?;
    publish(file, output)
}

pub fn download(
    data: &Path,
    recipient: &x25519::Recipient,
    scope: Option<rmail_core::BackupScope<'_>>,
) -> Result<File> {
    let mut file = tempfile::tempfile_in(data.join("temporary"))?;
    write_archive(data, recipient, &mut file, scope)?;
    file.rewind()?;
    Ok(file)
}

pub(super) fn write_archive(
    data: &Path,
    recipient: &x25519::Recipient,
    file: impl Write,
    scope: Option<rmail_storage::BackupScope<'_>>,
) -> Result<()> {
    let stage = scratch(&data.join("backups"))?;
    let snapshot = stage.path().join("snapshot");
    if let Some(scope) = scope {
        rmail_storage::scoped_snapshot(data, &snapshot, scope)?;
    } else {
        rmail_storage::backup(data, &snapshot)?;
    }
    rmail_storage::verify_backup(&snapshot)?;
    let encrypt = Encryptor::with_recipients(std::iter::once(recipient as &dyn age::Recipient))?;
    let mut archive = tar::Builder::new(encrypt.wrap_output(file)?);
    archive.follow_symlinks(false);
    archive.sparse(false);
    for folder in ["database", "messages", "certificates", "keys"] {
        archive.append_dir_all(folder, snapshot.join(folder))?;
    }
    let seal = "snapshot-v1.sha256";
    archive.append_path_with_name(snapshot.join(seal), seal)?;
    archive.into_inner()?.finish()?;
    Ok(())
}

fn safe_path(name: &str) -> Result<&Path> {
    let path = Path::new(name);
    if name.is_empty()
        || name.contains('\0')
        || path
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
    {
        return Err("Invalid archive path".into());
    }
    #[cfg(windows)]
    for part in path.components() {
        let part = part.as_os_str().to_str().ok_or("Invalid archive name")?;
        let stem = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        if part.contains(':')
            || part.ends_with([' ', '.'])
            || matches!(
                stem.as_str(),
                "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
            )
            || ["COM", "LPT"].iter().any(|prefix| {
                stem.strip_prefix(prefix).is_some_and(|n| {
                    matches!(
                        n,
                        "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            })
        {
            return Err("Invalid archive name".into());
        }
    }
    Ok(path)
}

fn extract(input: impl Read, root: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(input);
    let mut next_name = None;
    // Only regular files, directories and bounded GNU long names are written by create().
    for entry in archive.entries()?.raw(true) {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if kind.is_gnu_longname() {
            if next_name.is_some() || entry.size() > 65536 {
                return Err("Invalid extended archive name".into());
            }
            let mut name = String::new();
            entry.read_to_string(&mut name)?;
            next_name = Some(
                name.strip_suffix('\0')
                    .ok_or("Invalid extended archive name")?
                    .to_owned(),
            );
            continue;
        }
        let name = match next_name.take() {
            Some(name) => name,
            None => String::from_utf8(entry.path_bytes().into_owned())?,
        };
        let path = root.join(safe_path(&name)?);
        if kind.is_dir() && entry.size() == 0 {
            fs::create_dir_all(path)?;
        } else if kind.is_file() {
            fs::create_dir_all(parent(&path))?;
            let mut dest = File::create_new(path)?;
            let expected = entry.size();
            if io::copy(&mut entry, &mut dest)? != expected {
                return Err("Incomplete archive file".into());
            }
        } else {
            return Err("Unexpected archive entry type".into());
        }
    }
    if next_name.is_some() {
        return Err("Incomplete archive name".into());
    }
    // Consume final tar padding and validate the final age authentication tag.
    let mut input = archive.into_inner();
    let mut buffer = [0; 8192];
    loop {
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if buffer[..n].iter().any(|&byte| byte != 0) {
            return Err("Unexpected trailing archive data".into());
        }
    }
    Ok(())
}

pub fn with_snapshot(
    source: &Path,
    identity: Option<&Path>,
    operation: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    if fs::metadata(source)?.is_dir() {
        if identity.is_some() {
            return Err("A snapshot directory does not use a recovery identity".into());
        }
        operation(source)
    } else {
        let key = identity.ok_or("Specify --identity FILE to open an encrypted backup")?;
        let stage = open(source, key)?;
        operation(stage.path())
    }
}

fn open(source: &Path, identity: &Path) -> Result<TempDir> {
    let mut text = String::new();
    File::open(identity)?.take(8193).read_to_string(&mut text)?;
    if text.len() > 8192 {
        return Err("Identity file is too large".into());
    }
    let secret = age::secrecy::SecretString::from(text);
    let mut lines = secret
        .expose_secret()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let key: x25519::Identity = lines.next().ok_or("Missing age identity")?.parse()?;
    if lines.next().is_some() {
        return Err("Expected one age identity".into());
    }
    let decrypt = Decryptor::new_buffered(BufReader::new(File::open(source)?))?;
    let reader = decrypt.decrypt(std::iter::once(&key as &dyn age::Identity))?;
    let stage = scratch(&std::env::temp_dir())?;
    extract(reader, stage.path())?;
    Ok(stage)
}
