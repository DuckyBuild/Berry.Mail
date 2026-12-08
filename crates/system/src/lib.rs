//! Runtime data directory and lifetime lock shared by the CLI and storage.
mod cpu;
pub use cpu::process_cpu_time;
mod disk;
mod memory;
pub use disk::available_bytes;
pub use memory::resident_memory_bytes;
mod status;
pub use status::{RunningServer, ServerStatus, server_status};
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
};

pub const SCHEMA_VERSION: i64 = 62;
pub const MESSAGE_LIMIT: u64 = 25 * 1024 * 1024;

pub struct DataDirectory {
    pub path: PathBuf,
    lock: File,
}

fn private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

impl DataDirectory {
    pub fn acquire(path: &Path, initialize: bool) -> io::Result<Self> {
        if initialize {
            private_directory(path)?;
        }
        let path = path.canonicalize()?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(initialize)
            .truncate(false)
            .open(path.join("server.lock"))?;
        lock.try_lock().map_err(io::Error::from)?;
        if initialize {
            for name in [
                "database",
                "messages",
                "queue",
                "certificates",
                "keys",
                "logs",
                "backups",
                "temporary",
            ] {
                private_directory(&path.join(name))?;
            }
        }
        Ok(Self { path, lock })
    }
}

impl Drop for DataDirectory {
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}
