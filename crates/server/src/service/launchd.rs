use super::{Action, checked, mkdir, program_arguments, utf8};
use clap::ArgMatches;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::NamedTempFile;
fn launchctl(args: &[&str]) -> io::Result<std::process::Output> {
    Command::new("/bin/launchctl").args(args).output()
}

fn loaded(target: &str) -> io::Result<bool> {
    let result = launchctl(&["print", target])?;
    match result.status.code() {
        Some(0) => Ok(true),
        Some(113) => Ok(false), // launchd's service-not-found status
        _ => checked(result).map(|_| false),
    }
}

pub fn manage(action: Action, data: &Path, label: &str, matches: &ArgMatches) -> io::Result<()> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("Missing absolute HOME directory"))?;
    let directory = home.join("Library/LaunchAgents");
    let plist = directory.join(format!("{label}.plist"));
    if matches!(action, Action::Install) {
        mkdir(&directory)?;
        let logs = data.join("logs");
        mkdir(&logs)?;
        let working_directory = std::env::current_dir()?;
        let log_file = logs.join("service.log");
        let arguments = program_arguments(&std::env::current_exe()?, data, matches)?;
        let definition = serde_json::json!({
            "Label": label,
            "ProgramArguments": arguments,
            "WorkingDirectory": utf8(working_directory.as_os_str())?,
            "RunAtLoad": true,
            "KeepAlive": {"SuccessfulExit": false},
            "ThrottleInterval": 10,
            "Umask": 0o077,
            "StandardErrorPath": utf8(log_file.as_os_str())?,
        });
        let mut file = NamedTempFile::new_in(&directory)?;
        serde_json::to_writer(file.as_file_mut(), &definition)?;
        checked(
            Command::new("/usr/bin/plutil")
                .args(["-convert", "xml1"])
                .arg(file.path())
                .output()?,
        )?;
        // plutil may replace the inode. Sync and fix permissions on the converted file.
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(file.path(), fs::Permissions::from_mode(0o600))?;
        fs::File::open(file.path())?.sync_all()?;
        file.into_temp_path()
            .persist_noclobber(&plist)
            .map_err(|e| e.error)?;
        println!(
            "Installed {}. Use service start to run it now.",
            plist.display()
        );
        return Ok(());
    }
    let uid = Command::new("/usr/bin/id").arg("-u").output()?;
    let uid = std::str::from_utf8(&uid.stdout)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .ok_or_else(|| io::Error::other("Cannot determine the user ID"))?;
    let domain = format!("gui/{uid}");
    let target = format!("{domain}/{label}");
    match action {
        Action::Start => {
            fs::metadata(&plist)?;
            if loaded(&target)? {
                checked(launchctl(&["kickstart", &target])?)?;
            } else {
                checked(launchctl(&[
                    "bootstrap",
                    &domain,
                    utf8(plist.as_os_str())?,
                ])?)?;
            }
            println!("Start requested for {label}");
        }
        Action::Stop | Action::Uninstall => {
            if loaded(&target)? {
                checked(launchctl(&["bootout", &target])?)?;
                // bootout can return while the job is still being removed. A
                // subsequent start must bootstrap a new job, not kick the old one.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
                while loaded(&target)? {
                    if std::time::Instant::now() >= deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Service is still unloading",
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            if matches!(action, Action::Uninstall) {
                match fs::remove_file(&plist) {
                    Ok(()) => (),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
                println!("Uninstalled {label}");
            } else {
                println!("Stopped {label}");
            }
        }
        Action::Install => unreachable!(),
    }
    Ok(())
}
