use rmail_core::{Error, MailCore, SessionToken, Store};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

// Bound expensive Argon2 work across all submission listeners in this process.
static VERIFIERS: Semaphore = Semaphore::const_new(2);
static ATTEMPTS: LazyLock<Mutex<HashMap<IpAddr, (Instant, u8)>>> = LazyLock::new(Mutex::default);

fn reserve_attempt(peer: IpAddr) -> bool {
    let Ok(mut attempts) = ATTEMPTS.lock() else {
        return false;
    };
    let now = Instant::now();
    attempts.retain(|_, (start, _)| now.duration_since(*start) < Duration::from_secs(300));
    if attempts.len() >= 4096 && !attempts.contains_key(&peer) {
        return false;
    }
    let (_, count) = attempts.entry(peer).or_insert((now, 0));
    if *count >= 10 {
        return false;
    }
    *count += 1;
    true
}

pub struct Login<'a, S: Store> {
    pub core: &'a MailCore<S>,
    pub token: Option<SessionToken>,
    deadline: Option<super::AuthenticationDeadline>,
}
impl<S: Store> Drop for Login<'_, S> {
    fn drop(&mut self) {
        if let Some(token) = &self.token {
            let _ = self.core.logout(token);
        }
    }
}

#[derive(Debug)]
pub enum SignInError {
    FactorRequired,
    Invalid,
    Busy,
}
pub enum PasswordAttemptError {
    Throttled,
    Core(Error),
}

/// Share the expensive password-work limit across protocol adapters.
pub fn password_attempt<T>(
    peer: IpAddr,
    attempt: impl FnOnce() -> Result<T, Error>,
) -> Result<T, PasswordAttemptError> {
    let _permit = VERIFIERS
        .try_acquire()
        .map_err(|_| PasswordAttemptError::Throttled)?;
    if !reserve_attempt(peer) {
        return Err(PasswordAttemptError::Throttled);
    }
    let result = attempt();
    if result.is_ok()
        && let Ok(mut attempts) = ATTEMPTS.lock()
    {
        attempts.remove(&peer);
    }
    result.map_err(PasswordAttemptError::Core)
}

impl<S: Store> Login<'_, S> {
    pub fn new(
        core: &MailCore<S>,
        deadline: Option<super::AuthenticationDeadline>,
    ) -> Login<'_, S> {
        Login {
            core,
            token: None,
            deadline,
        }
    }

    /// Anonymous connections may continue their handshake. Authenticated connections
    /// must still have an active session before beginning another protocol command.
    pub fn check_session(&self) -> Result<(), Error> {
        match &self.token {
            Some(token) => self.core.validate_session(token),
            None => Ok(()),
        }
    }

    pub fn sign_in(
        &mut self,
        username: &str,
        password: &str,
        peer: IpAddr,
    ) -> Result<(), SignInError> {
        self.sign_in_from(username, password, peer, rmail_core::SessionSource::Unknown)
    }
    pub fn sign_in_from(
        &mut self,
        username: &str,
        password: &str,
        peer: IpAddr,
        source: rmail_core::SessionSource,
    ) -> Result<(), SignInError> {
        self.sign_in_with_code(username, password, peer, source, None)
    }

    pub fn sign_in_with_code(
        &mut self,
        username: &str,
        password: &str,
        peer: IpAddr,
        source: rmail_core::SessionSource,
        code: Option<&str>,
    ) -> Result<(), SignInError> {
        if username.is_empty() || password.len() > 1024 {
            return Err(SignInError::Invalid);
        }
        match password_attempt(peer, || {
            self.core.login_with_code(username, password, source, code)
        }) {
            Ok(token) => {
                if self
                    .deadline
                    .as_ref()
                    .is_some_and(|deadline| deadline.expired())
                {
                    let _ = self.core.logout(&token);
                    return Err(SignInError::Busy);
                }
                self.deadline.take();
                self.token = Some(token);
                Ok(())
            }
            Err(PasswordAttemptError::Core(Error::FactorRequired)) => {
                Err(SignInError::FactorRequired)
            }
            Err(PasswordAttemptError::Core(Error::Authentication)) => Err(SignInError::Invalid),
            Err(_) => Err(SignInError::Busy),
        }
    }
}

pub fn plain_credentials(plain: &str) -> Option<(&str, &str)> {
    let mut fields = plain.split('\0');
    let identity = fields.next()?;
    let username = fields.next()?;
    let password = fields.next()?;
    if fields.next().is_some()
        || username.is_empty()
        || password.len() > 1024
        || (!identity.is_empty() && !identity.eq_ignore_ascii_case(username))
    {
        return None;
    }
    Some((username, password))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn concurrent_password_work_is_bounded_and_recovers_after_completion() {
        let peer = IpAddr::from([127, 0, 0, 1]);
        std::thread::scope(|scope| {
            let (entered, ready) = mpsc::channel();
            let mut release = Vec::new();
            for _ in 0..2 {
                let entered = entered.clone();
                let (finish, wait) = mpsc::channel();
                release.push(finish);
                scope.spawn(move || {
                    assert!(
                        password_attempt(peer, || {
                            entered.send(()).unwrap();
                            wait.recv_timeout(Duration::from_secs(5)).unwrap();
                            Ok(())
                        })
                        .is_ok()
                    );
                });
            }
            for _ in 0..2 {
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            assert!(matches!(
                password_attempt(peer, || -> Result<(), Error> {
                    panic!("busy verifier ran password work")
                }),
                Err(PasswordAttemptError::Throttled)
            ));
            for finish in release {
                finish.send(()).unwrap();
            }
        });
        assert!(password_attempt(peer, || Ok(())).is_ok());
    }
}
