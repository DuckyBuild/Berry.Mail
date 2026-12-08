//! CPU time consumed by all threads of the current process.
use std::time::Duration;

#[cfg(unix)]
pub fn process_cpu_time() -> Option<Duration> {
    let mut usage = std::mem::MaybeUninit::uninit();
    // getrusage initializes the whole output on success.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    let usage = unsafe { usage.assume_init() };
    let duration = |v: libc::timeval| {
        Some(
            Duration::from_secs(u64::try_from(v.tv_sec).ok()?)
                + Duration::from_micros(u64::try_from(v.tv_usec).ok()?),
        )
    };
    Some(duration(usage.ru_utime)? + duration(usage.ru_stime)?)
}

#[cfg(windows)]
pub fn process_cpu_time() -> Option<Duration> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let (mut created, mut exited, mut kernel, mut user) = Default::default();
    if unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } == 0
    {
        return None;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    let total = ticks(kernel).checked_add(ticks(user))?;
    Some(Duration::new(
        total / 10_000_000,
        ((total % 10_000_000) * 100) as u32,
    ))
}

#[cfg(not(any(unix, windows)))]
pub fn process_cpu_time() -> Option<Duration> {
    None
}
