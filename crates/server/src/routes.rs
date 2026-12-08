//! Local boot configuration for per-sender-domain delivery routes.
use rmail_queue::{Relay, Route, Routes};
use serde::Deserialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
enum Setting {
    Direct {
        domain: String,
    },
    Relay {
        domain: String,
        host: String,
        port: u16,
        #[serde(default)]
        implicit_tls: bool,
        username: Option<String>,
        password_file: Option<PathBuf>,
    },
}
pub fn load(cli: &super::Cli) -> io::Result<Routes> {
    let default = if let Some(host) = &cli.relay_host {
        let auth = credentials(cli.relay_user.clone(), cli.relay_password_file.as_deref())?;
        Route::Relay(Relay::new(
            host.clone(),
            cli.relay_port,
            cli.relay_implicit_tls,
            &cli.hostname,
            auth,
        )?)
    } else {
        Route::Direct
    };
    let mut routes = Routes::new(cli.hostname.clone(), default)?;
    if let Some(path) = &cli.delivery_routes {
        apply_file(&mut routes, path, &cli.hostname)?;
    }
    Ok(routes)
}

fn credentials(
    user: Option<String>,
    password: Option<&Path>,
) -> io::Result<Option<(String, String)>> {
    match (user, password) {
        (Some(user), Some(path)) => {
            let contents = fs::read_to_string(path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Cannot read relay password file: {error}"),
                )
            })?;
            let password = contents.trim_end_matches(['\r', '\n']);
            if user.is_empty()
                || user.contains('\0')
                || password.is_empty()
                || password.contains('\0')
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Relay credentials must be nonempty and cannot contain NUL",
                ));
            }
            Ok(Some((user, password.to_owned())))
        }
        (None, None) => Ok(None),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Relay credentials require a username and password file",
        )),
    }
}
fn apply_file(routes: &mut Routes, path: &Path, hostname: &str) -> io::Result<()> {
    let settings: Vec<Setting> = serde_json::from_reader(fs::File::open(path)?).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Invalid delivery routes at line {}, column {}",
                e.line(),
                e.column()
            ),
        )
    })?;
    let parent = path.parent().unwrap_or(Path::new("."));
    for setting in settings {
        match setting {
            Setting::Direct { domain } => routes.set_domain(&domain, Route::Direct)?,
            Setting::Relay {
                domain,
                host,
                port,
                implicit_tls,
                username,
                password_file,
            } => {
                let auth = credentials(username, password_file.map(|p| parent.join(p)).as_deref())?;
                routes.set_domain(
                    &domain,
                    Route::Relay(Relay::new(host, port, implicit_tls, hostname, auth)?),
                )?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relay_credentials_preserve_spaces_and_reject_incomplete_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret");
        fs::write(&path, " left and right \r\n").unwrap();
        let read = |user: &str| credentials(Some(user.into()), Some(&path));
        assert_eq!(read("sender").unwrap().unwrap().1, " left and right ");
        for user in ["", "sender\0extra"] {
            assert_eq!(read(user).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
        for content in ["", "\n", "private\0suffix"] {
            fs::write(&path, content).unwrap();
            let error = read("sender").unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert!(!error.to_string().contains("private"));
        }
    }

    #[test]
    fn loads_relative_secret_files_and_rejects_conflicting_routes() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("password"), "private-test-value\n").unwrap();
        let file = dir.path().join("routes.json");
        fs::write(&file,r#"[{"mode":"relay","domain":"Example.Org","host":"mx.example.org","port":587,"username":"a","password_file":"password"},{"mode":"direct","domain":"example.net"}]"#).unwrap();
        let mut routes = Routes::new("mail.example.org".into(), Route::Direct).unwrap();
        apply_file(&mut routes, &file, "mail.example.org").unwrap();
        let modes = routes.delivery_modes();
        assert_eq!(
            modes.for_domain("example.org"),
            rmail_core::DeliveryMode::Relay
        );
        assert_eq!(
            modes.for_domain("example.net"),
            rmail_core::DeliveryMode::DirectMx
        );
        assert_eq!(
            modes.for_domain("other.example"),
            rmail_core::DeliveryMode::DirectMx
        );
        assert!(apply_file(&mut routes, &file, "mail.example.org").is_err());
        fs::write(&file,r#"[{"mode":"relay","domain":"typo.example","port":465,"host":"mx.example.org","password":"private-test-value"}]"#).unwrap();
        let err = apply_file(&mut routes, &file, "mail.example.org")
            .unwrap_err()
            .to_string();
        assert!(!err.contains("private-test-value"));
    }
}
