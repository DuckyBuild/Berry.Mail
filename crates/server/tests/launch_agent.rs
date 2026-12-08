#![cfg(target_os = "macos")]

use std::process::Command;

#[test]
fn login_service_preserves_arguments_and_mail_storage() {
    let result = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/launch_agent.py"
        ))
        .arg(env!("CARGO_BIN_EXE_mailserver"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
