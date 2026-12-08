//! Run the operator's DNS adapter and retain outstanding records across interruptions.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tempfile::NamedTempFile;
use tokio::process::Command;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Record {
    name: String,
    value: String,
}

pub struct Hook {
    executable: PathBuf,
    journal: PathBuf,
    timeout: Duration,
}

impl Hook {
    pub fn new(executable: PathBuf, data: &Path) -> io::Result<Self> {
        // Resolve once, independently of PATH or a later service working directory.
        let executable = executable.canonicalize()?;
        if !executable.is_file() {
            return Err(io::Error::other("Expected a DNS hook executable"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if executable.metadata()?.permissions().mode() & 0o111 == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "DNS hook requires execute permission",
                ));
            }
        }
        #[cfg(windows)]
        if !executable
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(io::Error::other("DNS hook must be a Windows executable"));
        }
        Ok(Self {
            executable,
            journal: data.join("acme-dns-pending.json"),
            timeout: Duration::from_secs(120),
        })
    }

    fn pending(&self) -> io::Result<Vec<Record>> {
        match fs::File::open(&self.journal) {
            Ok(file) => Ok(serde_json::from_reader(file)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(e),
        }
    }

    fn save(&self, records: &[Record]) -> io::Result<()> {
        if records.is_empty() {
            fs::remove_file(&self.journal)?;
        } else {
            let file = NamedTempFile::new_in(self.journal.parent().unwrap())?;
            serde_json::to_writer(&file, records)?;
            file.as_file().sync_all()?;
            file.persist(&self.journal)?;
        }
        super::sync_parent(&self.journal)
    }

    async fn invoke(&self, action: &'static str, record: &Record) -> io::Result<()> {
        let mut command = Command::new(&self.executable);
        command
            .args([action, &record.name, &record.value])
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = command.spawn()?;
        let status = match tokio::time::timeout(self.timeout, child.wait()).await {
            Ok(status) => status?,
            Err(_) => {
                child.kill().await?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "DNS hook timed out",
                ));
            }
        };
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "DNS hook {action} exited with {status}"
            )))
        }
    }

    pub async fn present(&self, host: &str, value: String) -> io::Result<()> {
        let record = Record {
            name: format!("_acme-challenge.{host}."),
            value,
        };
        let mut pending = self.pending()?;
        pending.push(record);
        self.save(&pending)?;
        self.invoke("present", pending.last().unwrap()).await
    }

    pub async fn cleanup(&self) -> io::Result<()> {
        let mut pending = self.pending()?;
        let mut failure = None;
        for index in (0..pending.len()).rev() {
            match self.invoke("cleanup", &pending[index]).await {
                Ok(()) => {
                    pending.remove(index);
                    self.save(&pending)?;
                }
                Err(e) => failure = Some(e),
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn timeout_reaps_child_before_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("hook");
        fs::write(
            &executable,
            r#"#!/bin/sh
set -eu
cd "$(dirname "$0")"
if [ "$1" = present ]; then
    echo $$ > pid
    exec sleep 60
fi
! kill -0 "$(cat pid)" 2>/dev/null
"#,
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let mut hook = Hook::new(executable, dir.path()).unwrap();
        hook.timeout = Duration::from_secs(1);
        let error = hook
            .present("mail.example.test", "value".into())
            .await
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(dir.path().join("pid").exists());
        hook.cleanup().await.unwrap();
        assert!(!hook.journal.exists());
    }

    #[tokio::test]
    async fn cancelled_presentation_is_cleaned_up_by_restarted_hook() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dns-hook");
        fs::write(
            &path,
            r#"#!/bin/sh
set -eu
cd "$(dirname "$0")"
case "$1" in
    present) touch "$2$3"; exec sleep 60 ;;
    cleanup) rm -f "$2$3" ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let hook = Hook::new(path.clone(), dir.path()).unwrap();
        let owned = dir.path().join("_acme-challenge.mail.example.test.active");
        let unrelated = dir.path().join("_acme-challenge.mail.example.test.other");
        fs::write(&unrelated, []).unwrap();

        let worker =
            tokio::spawn(async move { hook.present("mail.example.test", "active".into()).await });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !owned.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());

        let restarted = Hook::new(path, dir.path()).unwrap();
        assert_eq!(restarted.pending().unwrap().len(), 1);
        restarted.cleanup().await.unwrap();
        assert!(!owned.exists());
        assert!(unrelated.exists());
        assert!(!restarted.journal.exists());
    }

    #[tokio::test]
    async fn interrupted_hook_retries_only_outstanding_txt_values_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dns-hook");
        fs::write(
            &path,
            r#"#!/bin/sh
set -eu
cd "$(dirname "$0")"
case "$1" in
    present) touch "$2$3"; test "$3" != interrupted ;;
    cleanup) test "$3" != interrupted || test -e retry; rm -f "$2$3" ;;
esac
"#,
        )
        .unwrap();
        assert!(
            matches!(Hook::new(path.clone(), dir.path()), Err(e) if e.kind() == io::ErrorKind::PermissionDenied)
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let hook = Hook::new(path.clone(), dir.path()).unwrap();
        let host = "mail.example.test";
        let prefix = "_acme-challenge.mail.example.test.";
        let entry = |value: &str| dir.path().join(format!("{prefix}{value}"));
        fs::write(entry("unrelated"), []).unwrap();
        hook.present(host, "success".into()).await.unwrap();
        assert!(hook.present(host, "interrupted".into()).await.is_err());
        assert!(entry("interrupted").exists());

        let restarted = Hook::new(path.clone(), dir.path()).unwrap();
        assert!(restarted.cleanup().await.is_err());
        assert!(!entry("success").exists());
        let pending = restarted.pending().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].name, prefix);
        assert_eq!(pending[0].value, "interrupted");

        fs::write(dir.path().join("retry"), []).unwrap();
        let restarted = Hook::new(path, dir.path()).unwrap();
        restarted.cleanup().await.unwrap();
        restarted.cleanup().await.unwrap();
        assert!(!entry("interrupted").exists());
        assert!(entry("unrelated").exists());
        assert!(!restarted.journal.exists());
    }
}
