//! The run command holds an exclusive lock distinct from the data-directory
//! lock used during recovery and maintenance. OS locks disappear on exit.
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};

pub struct RunningServer(File);

impl RunningServer {
    /// Called after storage initialization and binding the configured listeners.
    pub fn mark(directory: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("runtime.lock"))?;
        file.lock()?;
        Ok(Self(file))
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub enum ServerStatus {
    Running,
    Stopped,
    Uninitialized,
}

pub fn server_status(directory: &Path) -> io::Result<ServerStatus> {
    match fs::metadata(directory.join("database/mailserver.db")) {
        Ok(meta) if meta.is_file() => (),
        Ok(_) => return Err(io::Error::other("Mail database path is not a file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if directory.join("server.lock").try_exists()?
                || directory.join("messages").try_exists()?
            {
                return Err(io::Error::other(
                    "Mail database missing from an existing data directory",
                ));
            }
            return Ok(ServerStatus::Uninitialized);
        }
        Err(e) => return Err(e),
    }
    let file = match File::open(directory.join("runtime.lock")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ServerStatus::Stopped),
        Err(e) => return Err(e),
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(ServerStatus::Stopped),
        Err(fs::TryLockError::WouldBlock) => Ok(ServerStatus::Running),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}
