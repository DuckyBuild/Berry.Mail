use super::{Action, checked, mkdir, program_arguments};
use clap::ArgMatches;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::NamedTempFile;

fn unit(args: &[String]) -> io::Result<String> {
    let mut words = Vec::new();
    for arg in args {
        if arg.chars().any(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Control character in systemd argument",
            ));
        }
        let literal = arg
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        words.push(format!("\"{literal}\""));
    }
    // env execs the absolute binary path, including characters systemd prohibits in argv[0].
    // The colon prefix preserves literal dollar signs in each argument.
    Ok(format!(
        "[Unit]\nDescription=Blueberry Mail mail server\n\n[Service]\nExecStart=:/usr/bin/env -- {}\nRestart=on-failure\nRestartSec=10\nUMask=0077\n\n[Install]\nWantedBy=default.target\n",
        words.join(" ")
    ))
}

fn lifecycle(
    action: Action,
    directory: &Path,
    name: &str,
    definition: Option<&str>,
    mut ctl: impl FnMut(&[&str]) -> io::Result<()>,
) -> io::Result<()> {
    let file = directory.join(name);
    match action {
        Action::Install => {
            mkdir(directory)?;
            let contents =
                definition.ok_or_else(|| io::Error::other("Missing service definition"))?;
            let mut tmp = NamedTempFile::new_in(directory)?;
            tmp.write_all(contents.as_bytes())?;
            tmp.as_file().sync_all()?;
            if let Err(e) = tmp.persist_noclobber(&file) {
                if e.error.kind() != io::ErrorKind::AlreadyExists
                    || fs::read(&file)? != contents.as_bytes()
                {
                    return Err(e.error);
                }
            }
            ctl(&["daemon-reload"])?;
            ctl(&["enable", name])
        }
        Action::Start | Action::Stop => {
            fs::metadata(file)?;
            ctl(&[
                if matches!(action, Action::Start) {
                    "start"
                } else {
                    "stop"
                },
                name,
            ])
        }
        Action::Uninstall => {
            if file.try_exists()? {
                ctl(&["disable", "--now", name])?;
                fs::remove_file(file)?;
            }
            ctl(&["daemon-reload"])
        }
    }
}

#[cfg_attr(all(test, not(target_os = "linux")), allow(dead_code))]
pub fn manage(action: Action, data: &Path, label: &str, matches: &ArgMatches) -> io::Result<()> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config"))
        })
        .ok_or_else(|| io::Error::other("Missing user configuration directory"))?;
    let definition = if matches!(action, Action::Install) {
        let args = program_arguments(&std::env::current_exe()?, data, matches)?;
        Some(unit(&args)?)
    } else {
        None
    };
    let name = format!("{label}.service");
    lifecycle(
        action,
        &config.join("systemd/user"),
        &name,
        definition.as_deref(),
        |args| {
            checked(
                Command::new("systemctl")
                    .arg("--user")
                    .args(args)
                    .output()?,
            )
        },
    )?;
    println!("Service command completed for {name}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quotes_arguments_without_expansion() {
        assert!(
            unit(&["/path to/server".into(), "50% $USER \"x\"".into()])
                .unwrap()
                .contains(
                    "ExecStart=:/usr/bin/env -- \"/path to/server\" \"50%% $USER \\\"x\\\"\"\n"
                )
        );
        assert!(unit(&["a\nb".into()]).is_err());
    }
    #[test]
    fn interrupted_install_can_resume_without_overwriting_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("r.service");
        let mut calls = Vec::new();
        assert!(
            lifecycle(
                Action::Install,
                dir.path(),
                "r.service",
                Some("original"),
                |_| Err(io::Error::other("offline"))
            )
            .is_err()
        );
        let mut ctl = |args: &[&str]| {
            calls.push(args.join(" "));
            Ok(())
        };
        lifecycle(
            Action::Install,
            dir.path(),
            "r.service",
            Some("original"),
            &mut ctl,
        )
        .unwrap();
        assert!(
            lifecycle(
                Action::Install,
                dir.path(),
                "r.service",
                Some("different"),
                &mut ctl
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "original");
        for action in [Action::Start, Action::Stop, Action::Uninstall] {
            lifecycle(action, dir.path(), "r.service", None, &mut ctl).unwrap();
        }
        assert!(!file.exists());
        assert_eq!(
            calls,
            [
                "daemon-reload",
                "enable r.service",
                "start r.service",
                "stop r.service",
                "disable --now r.service",
                "daemon-reload"
            ]
        );
    }
}
