use super::*;
use std::time::{Duration, Instant};

pub fn wait<S: Store>(
    input: &mut Stream,
    timeout: &rmail_net::ReadTimeout,
    state: &mut Session<'_, S>,
) -> Result<()> {
    let token = state
        .login
        .token
        .as_ref()
        .ok_or(Failure::No("Authenticate first"))?;
    let core = state.login.core;
    core.own_account(token)?;
    input.get_mut().write_all(b"+ Idling\r\n")?;
    input.get_mut().flush()?;
    let old = timeout.get();
    timeout.set(Duration::from_secs(1));
    let result = (|| {
        let mut previous = None;
        let mut done = Vec::new();
        let until = Instant::now() + Duration::from_secs(1800);
        loop {
            core.own_account(token)?;
            let revision = core.revision();
            if previous != Some(revision) {
                if let Some(selection) = &mut state.selected {
                    selection.refresh(core, token, input.get_mut())?;
                    input.get_mut().flush()?;
                }
                previous = Some(revision);
            }
            match wire::read_line(input, &mut done, 32) {
                Ok(()) if done.eq_ignore_ascii_case(b"DONE\r\n") => return Ok(()),
                Ok(()) => return Err(Failure::Bad),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) && Instant::now() < until
                        && done.len() <= 32 => {}
                Err(e) => return Err(e.into()),
            }
        }
    })();
    timeout.set(old);
    result
}
