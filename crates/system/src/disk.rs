use std::{io, path::Path};

/// Free bytes available to the caller on the volume containing this directory.
#[cfg(unix)]
pub fn available_bytes(path: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(path)?;
    stat.f_frsize
        .checked_mul(stat.f_bavail)
        .ok_or_else(|| io::Error::other("Filesystem capacity overflow"))
}

#[cfg(windows)]
pub fn available_bytes(path: &Path) -> io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid directory",
        ));
    }
    wide.push(0);
    let mut bytes = 0;
    // The input is NUL-terminated and the output remains valid for this synchronous call.
    if unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_capacity_for_existing_directory_only() {
        let path = std::env::current_dir().unwrap();
        assert!(available_bytes(&path).is_ok());
        assert!(available_bytes(&path.join("missing-capacity-test-directory")).is_err());
    }
}
