use clap::{ArgAction, ArgMatches, CommandFactory, Subcommand, parser::ValueSource};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};
#[cfg(target_os = "macos")]
mod launchd;
#[cfg(any(target_os = "linux", all(unix, test)))]
mod systemd;
#[cfg(windows)]
pub mod windows;
#[cfg(unix)]
use std::os::unix::{ffi::OsStrExt, fs::DirBuilderExt};
#[derive(Subcommand)]
pub enum Action {
    Install,
    Uninstall,
    Start,
    Stop,
}

fn utf8(value: &OsStr) -> io::Result<&str> {
    value.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Service paths and arguments must be UTF-8",
        )
    })
}

fn resolved_data_dir(path: &Path) -> io::Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(path) => Ok(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let path = std::path::absolute(path)?;
            let parent = path.parent().ok_or(e)?;
            Ok(resolved_data_dir(parent)?.join(
                path.file_name()
                    .ok_or_else(|| io::Error::other("Invalid data directory"))?,
            ))
        }
        Err(e) => Err(e),
    }
}

fn program_arguments(exe: &Path, data: &Path, matches: &ArgMatches) -> io::Result<Vec<String>> {
    let mut args = vec![
        utf8(exe.as_os_str())?.into(),
        "run".into(),
        "--data-dir".into(),
        utf8(data.as_os_str())?.into(),
    ];
    for arg in crate::Cli::command()
        .get_arguments()
        .filter(|arg| arg.is_global_set())
    {
        let id = arg.get_id().as_str();
        if id == "data_dir" || matches.value_source(id) != Some(ValueSource::CommandLine) {
            continue;
        }
        let name = arg
            .get_long()
            .ok_or_else(|| io::Error::other("Missing long option name"))?;
        if matches!(arg.get_action(), ArgAction::SetTrue) {
            args.push(format!("--{name}"));
        } else {
            for value in matches.get_raw(id).into_iter().flatten() {
                args.push(format!("--{name}"));
                if arg.get_value_parser().type_id()
                    == clap::builder::ValueParser::path_buf().type_id()
                {
                    args.push(utf8(std::path::absolute(Path::new(value))?.as_os_str())?.to_owned());
                } else {
                    args.push(utf8(value)?.to_owned());
                }
            }
        }
    }
    Ok(args)
}

#[cfg(unix)]
fn checked(result: std::process::Output) -> io::Result<()> {
    if result.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        )))
    }
}

#[cfg(unix)]
fn mkdir(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

pub fn manage(action: Action, data: &Path, matches: &ArgMatches) -> io::Result<()> {
    let data = resolved_data_dir(data)?;
    #[cfg(unix)]
    let label = format!(
        "org.rmail.mailserver.{:x}",
        Sha256::digest(data.as_os_str().as_bytes())
    );
    #[cfg(windows)]
    let label = {
        use std::os::windows::ffi::OsStrExt;
        let bytes: Vec<u8> = data
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect();
        format!("RMail-{:x}", Sha256::digest(bytes))
    };
    #[cfg(target_os = "macos")]
    use launchd as platform;
    #[cfg(target_os = "linux")]
    use systemd as platform;
    #[cfg(windows)]
    use windows as platform;
    platform::manage(action, &data, &label, matches)
}

#[cfg(test)]
mod arguments_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn service_preserves_each_certificate_name() {
        let matches = crate::Cli::command()
            .try_get_matches_from([
                "mailserver",
                "--hostname",
                "mail.example.org",
                "--acme-http-listen",
                "127.0.0.1:8080",
                "--acme-agree-tos",
                "--acme-name",
                "imap.example.org",
                "--acme-name",
                "smtp.example.org",
                "service",
                "install",
            ])
            .unwrap();
        let args = program_arguments(Path::new("mailserver"), Path::new("data"), &matches).unwrap();
        let restored = crate::Cli::try_parse_from(args).unwrap();
        assert_eq!(
            restored.acme_names,
            ["imap.example.org", "smtp.example.org"]
        );
    }
}
