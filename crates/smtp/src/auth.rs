use crate::data::control_line;
use base64::{Engine, engine::general_purpose::STANDARD};
use rmail_core::Store;
use rmail_net::{Login, SignInError, Transport};
use std::{
    io::{self, Write},
    net::IpAddr,
};
pub(crate) fn authenticate<S: Store>(
    login: &mut Login<'_, S>,
    input: &mut std::io::BufReader<Box<dyn Transport>>,
    initial: &str,
    peer: IpAddr,
) -> io::Result<&'static str> {
    let mut challenge = Vec::new();
    let response = if initial.is_empty() {
        input.get_mut().write_all(b"334 \r\n")?;
        input.get_mut().flush()?;
        control_line(
            input,
            &mut challenge,
            b"500 5.5.6 Authentication response too long\r\n",
        )?;
        challenge.truncate(challenge.len() - 2);
        challenge.as_slice()
    } else {
        initial.as_bytes()
    };
    if response == b"*" {
        return Ok("501 Authentication cancelled");
    }
    let Ok(decoded) = STANDARD.decode(response) else {
        return Ok("501 Invalid SASL response");
    };
    let Ok(plain) = std::str::from_utf8(&decoded) else {
        return Ok("501 Invalid SASL response");
    };
    let Some((username, password)) = rmail_net::plain_credentials(plain) else {
        return Ok("535 Authentication failed");
    };
    Ok(
        match login.sign_in_from(username, password, peer, rmail_core::SessionSource::Smtp) {
            Ok(()) => "235 Authentication successful",
            Err(SignInError::Invalid | SignInError::FactorRequired) => "535 Authentication failed",
            Err(SignInError::Busy) => "454 Authentication temporarily unavailable",
        },
    )
}
