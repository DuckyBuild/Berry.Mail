//! The date and ciphertext digest identify a published archive for one recovery key.
use age::x25519::Recipient;
use chrono::NaiveDate;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Write},
    num::NonZeroU32,
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct HashWriter<'a> {
    file: &'a mut File,
    digest: Sha256,
}

impl Write for HashWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.file.write(buf)?;
        self.digest.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn verify(path: &Path, expected: &str) -> Result<()> {
    if !path.symlink_metadata()?.is_file() {
        return Err("Expected a regular encrypted backup".into());
    }
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    if format!("{:x}", hash.finalize()) != expected {
        return Err("Encrypted backup checksum mismatch".into());
    }
    Ok(())
}

fn archive_name(name: &str) -> Option<(NaiveDate, &str)> {
    let (day, hash) = name.strip_suffix(".tar.age")?.rsplit_once('.')?;
    let date = day.parse::<NaiveDate>().ok()?;
    (date.to_string() == day
        && hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)))
    .then_some((date, hash))
}

pub fn maintain(
    data: &Path,
    today: NaiveDate,
    keep: Option<NonZeroU32>,
    key: &Recipient,
) -> Result<()> {
    let backups = data.join("backups");
    if !backups.symlink_metadata()?.is_dir() {
        return Err("Expected a regular backups directory".into());
    }
    let directory = backups.join(format!("daily-{key}"));
    match fs::create_dir(&directory) {
        Ok(()) => {
            #[cfg(unix)]
            File::open(&backups)?.sync_all()?;
        }
        Err(e)
            if e.kind() == io::ErrorKind::AlreadyExists
                && directory.symlink_metadata()?.is_dir() => {}
        Err(e) => return Err(e.into()),
    }

    let mut complete = false;
    let mut expired = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some((date, checksum)) = name.to_str().and_then(archive_name) else {
            continue;
        };
        if date == today {
            if complete {
                return Err("Multiple encrypted backups for the current day".into());
            }
            verify(&entry.path(), checksum)?;
            complete = true;
        } else if keep.is_some_and(|days| (today - date).num_days() >= i64::from(days.get()))
            && entry.file_type()?.is_file()
        {
            expired.push((entry.path(), checksum.to_owned()));
        }
    }
    if !complete {
        let mut archive = tempfile::NamedTempFile::new_in(&directory)?;
        let mut writer = HashWriter {
            file: archive.as_file_mut(),
            digest: Sha256::new(),
        };
        super::encrypted_backup::write_archive(data, key, &mut writer, None)?;
        let checksum = format!("{:x}", writer.digest.finalize());
        archive.as_file().sync_all()?;
        verify(archive.path(), &checksum)?;
        let path = directory.join(format!("{today}.{checksum}.tar.age"));
        super::encrypted_backup::publish(archive, &path)?;
        tracing::info!(date = %today, "Encrypted daily backup created");
    }
    for (path, checksum) in expired {
        verify(&path, &checksum)?;
        fs::remove_file(path)?;
    }
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use age::{secrecy::ExposeSecret, x25519::Identity};

    #[test]
    fn verifies_before_retention_and_preserves_other_recipients_and_manual_files() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data");
        let core = rmail_core::MailCore::new(rmail_storage::LocalStore::start(&data).unwrap());
        core.bootstrap("operator", "fixture passphrase").unwrap();
        let identity = Identity::generate();
        let key = identity.to_public();
        let old_key = Identity::generate().to_public();
        let yesterday = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        let today = yesterday.succ_opt().unwrap();
        let dir = data.join(format!("backups/daily-{key}"));
        let list = |day| {
            fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .find(|p| {
                    p.file_name()
                        .unwrap()
                        .to_str()
                        .and_then(archive_name)
                        .is_some_and(|(date, _)| date == day)
                })
                .unwrap()
        };
        maintain(&data, yesterday, None, &old_key).unwrap();
        maintain(&data, yesterday, None, &key).unwrap();
        let first = list(yesterday);
        fs::write(dir.join("manual.tar.age"), b"operator-owned").unwrap();
        maintain(&data, today, None, &key).unwrap();
        let latest = list(today);
        let original = fs::read(&latest).unwrap();
        fs::write(&latest, b"incomplete").unwrap();
        let retention = NonZeroU32::new(1);
        assert!(maintain(&data, today, retention, &key).is_err());
        assert!(first.exists());
        fs::write(&latest, &original).unwrap();
        maintain(&data, today, retention, &key).unwrap();
        assert!(!first.exists());
        assert_eq!(fs::read(&latest).unwrap(), original);
        assert!(dir.join("manual.tar.age").is_file());
        assert_eq!(
            data.join(format!("backups/daily-{old_key}"))
                .read_dir()
                .unwrap()
                .count(),
            1
        );
        let private = temp.path().join("offline.key");
        fs::write(&private, identity.to_string().expose_secret()).unwrap();
        let restored = temp.path().join("restore");
        super::super::encrypted_backup::with_snapshot(&latest, Some(&private), |s| {
            rmail_storage::restore(s, &restored)
        })
        .unwrap();
        let recovered =
            rmail_core::MailCore::new(rmail_storage::LocalStore::start(&restored).unwrap());
        assert!(recovered.login("operator", "fixture passphrase").is_ok());
    }
}
