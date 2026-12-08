//! Current resident memory of this process, including shared resident pages.
use std::io;

#[cfg(target_os = "linux")]
pub fn resident_memory_bytes() -> io::Result<u64> {
    linux_rss(&std::fs::read_to_string("/proc/self/status")?)
}

#[cfg(any(target_os = "linux", test))]
fn linux_rss(status: &str) -> io::Result<u64> {
    let reading = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
    let mut fields = reading.unwrap_or_default().split_whitespace();
    let bytes = fields
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .and_then(|kb| kb.checked_mul(1024));
    match (bytes, fields.next(), fields.next()) {
        (Some(bytes), Some("kB"), None) => Ok(bytes),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Missing or invalid resident memory size",
        )),
    }
}

#[cfg(target_os = "macos")]
pub fn resident_memory_bytes() -> io::Result<u64> {
    use std::mem::{MaybeUninit, size_of};
    let mut info = MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = size_of::<libc::proc_taskinfo>() as i32;
    // The kernel fills a proc_taskinfo for this PID. Read it only after a full write.
    let written = unsafe {
        libc::proc_pidinfo(
            std::process::id() as i32,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        return Err(io::Error::other("Cannot read process task information"));
    }
    Ok(unsafe { info.assume_init() }.pti_resident_size)
}

#[cfg(windows)]
pub fn resident_memory_bytes() -> io::Result<u64> {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // The pseudo-handle describes this process and the buffer lives for the call.
    if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(counters.WorkingSetSize as u64)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn resident_memory_bytes() -> io::Result<u64> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linux_reads_current_rss_in_kibibytes() {
        assert_eq!(
            linux_rss("VmHWM: 15000 kB\nVmRSS:\t  1111 kB\nVmSize: 12345 kB").unwrap(),
            1111 * 1024
        );
        for input in [
            "VmSize: 99 kB",
            "VmRSS: 18446744073709551615 kB",
            "VmRSS: 12 MB",
            "VmRSS: 15 kB 6",
        ] {
            assert!(linux_rss(input).is_err());
        }
    }
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    #[test]
    fn reads_running_process_resident_memory() {
        assert!(resident_memory_bytes().unwrap() > 0);
    }
}
