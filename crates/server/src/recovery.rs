use rmail_core::MailCore;
use rmail_storage::LocalStore;
use std::{
    io::{self, BufRead, IsTerminal, Read},
    path::Path,
};

pub fn reset(
    directory: &Path,
    login: &str,
    from_stdin: bool,
    clear_two_factor: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if !directory.join("database/mailserver.db").is_file() {
        return Err("No mail database found in the selected data directory".into());
    }
    let core = MailCore::new(LocalStore::start(directory)?);
    let password = if from_stdin {
        let stdin = io::stdin();
        if stdin.is_terminal() {
            return Err(
                "Use redirected input with --password-stdin, or omit it for a hidden prompt".into(),
            );
        }
        let mut line = String::new();
        stdin.lock().take(1027).read_line(&mut line)?;
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        line
    } else {
        let password = rpassword::prompt_password("New password: ")?;
        if password != rpassword::prompt_password("Confirm new password: ")? {
            return Err("Passwords do not match".into());
        }
        password
    };
    if clear_two_factor {
        core.recover_authenticator_offline(login, &password)?;
        println!("Two-factor authentication cleared.");
    } else {
        core.reset_password_offline(login, &password)?;
    }
    println!("Password reset. All sessions for this account have been revoked.");
    Ok(())
}
