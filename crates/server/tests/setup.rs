#[test]
fn https_setup_and_mail_survive_binary_restart() {
    use std::{fs, process::Command};
    let dir = tempfile::tempdir().unwrap();
    for (prefix, year) in [("", 2090), ("renewed-", 2091)] {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut names = vec!["localhost".into()];
        if prefix == "renewed-" {
            names.extend(["*.example.org".into(), "127.0.0.1".into()]);
        }
        let mut params = rcgen::CertificateParams::new(names).unwrap();
        params.not_after = rcgen::date_time_ymd(year, 1, 1);
        let cert = params.self_signed(&key).unwrap();
        fs::write(dir.path().join(format!("{prefix}chain.pem")), cert.pem()).unwrap();
        fs::write(
            dir.path().join(format!("{prefix}key.pem")),
            key.serialize_pem(),
        )
        .unwrap();
    }
    let python = if cfg!(windows) { "python" } else { "python3" };
    let result = Command::new(python)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/setup.py"))
        .arg(env!("CARGO_BIN_EXE_mailserver"))
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn route_preflight_uses_startup_settings_without_touching_server_data() {
    use std::{fs, process::Command};
    let work = tempfile::tempdir().unwrap();
    let data = work.path().join("data");
    let routes = work.path().join("routes.json");
    let secret = "disposable-relay-secret";
    fs::write(work.path().join("credential"), secret).unwrap();
    fs::write(&routes, r#"[{"mode":"relay","domain":"EXAMPLE.ORG.","host":"smtp.example.org","port":465,"implicit_tls":true,"username":"test-user","password_file":"credential"}]"#).unwrap();
    let invoke = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_mailserver"))
            .arg("--data-dir")
            .arg(&data)
            .args(args)
            .output()
            .unwrap()
    };
    let path = routes.to_str().unwrap();
    let result = invoke(&["check-routes", "--delivery-routes", path]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let modes: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        modes,
        serde_json::json!({"default_delivery":"direct_mx","domain_delivery":{"example.org":"relay"}})
    );
    assert!(
        !invoke(&["check-routes", "--relay-port", "465"])
            .status
            .success()
    );
    let result = invoke(&["check-routes", "--relay-host", "unreachable.invalid"]);
    assert!(result.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap(),
        serde_json::json!({"default_delivery":"relay"})
    );
    fs::write(
        &routes,
        format!(r#"[{{"mode":"relay","domain":"example.org","password":"{secret}"}}]"#),
    )
    .unwrap();
    for cmd in ["check-routes", "run"] {
        let result = invoke(&[cmd, "--delivery-routes", path]);
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && diagnostic.contains("Invalid delivery routes"));
        assert!(!diagnostic.contains(secret));
        assert!(!data.exists());
    }
}

#[test]
fn occupied_ports_identify_the_listener_option_and_address() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = held.local_addr().unwrap();
    let directory = tempfile::tempdir().unwrap();
    for option in [
        "--https-listen",
        "--smtp-listen",
        "--submission-listen",
        "--submissions-listen",
        "--imap-listen",
        "--imaps-listen",
        "--local-dashboard-port",
    ] {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_mailserver"));
        command
            .arg("run")
            .arg("--data-dir")
            .arg(directory.path())
            .arg("--local-tls");
        if option == "--local-dashboard-port" {
            command
                .args([
                    "--remote-dashboard",
                    "--https-listen",
                    "127.0.0.1:0",
                    option,
                ])
                .arg(address.port().to_string());
        } else {
            command.arg(option).arg(address.to_string());
        }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains(&format!("Cannot bind {option} at {address}:")),
            "{error}"
        );
    }
}
