//! SMTP reception and local delivery.
mod auth;
mod data;
mod dkim;
mod dmarc;
mod envelope;
mod help;
mod policies;
mod spf;
#[cfg(test)]
mod test_dns;
const SESSION_ENDED: &str = "421 4.7.0 Session ended";
static MAIL_AUTH: tokio::sync::OnceCell<mail_auth::MessageAuthenticator> =
    tokio::sync::OnceCell::const_new();
use data::{Data, control_line};
use rmail_core::{Error, MailCore, Store, valid_hostname};
use rmail_net::{TimedSocket, Transport};
use rmail_system::MESSAGE_LIMIT;
use smtp_proto::{Error as ParseError, Request};
use std::{
    future::Future,
    io::{self, BufReader, Read, Write},
    net::IpAddr,
    time::SystemTime,
};
use tokio::net::TcpListener;

#[derive(Clone)]
pub enum ListenerMode {
    Inbound(Option<rmail_tls::Certificate>),
    Submission {
        certificate: rmail_tls::Certificate,
        implicit_tls: bool,
    },
}
impl ListenerMode {
    fn certificate(&self) -> Option<&rmail_tls::Certificate> {
        match self {
            Self::Inbound(cert) => cert.as_ref(),
            Self::Submission { certificate, .. } => Some(certificate),
        }
    }
}
pub async fn serve<S: Store>(
    listener: TcpListener,
    core: MailCore<S>,
    hostname: String,
    mode: ListenerMode,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    if !valid_hostname(&hostname) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid SMTP hostname",
        ));
    }
    let busy = if matches!(
        mode,
        ListenerMode::Submission {
            implicit_tls: true,
            ..
        }
    ) {
        None
    } else {
        Some(&b"421 Too many connections\r\n"[..])
    };
    rmail_net::serve(listener, busy, stop, move |socket, peer| {
        let _connection = core.track_connection(rmail_core::MailProtocol::Smtp);
        session(socket, peer, &hostname, core.clone(), mode.clone())
    })
    .await
}

fn session<S: Store>(
    socket: TimedSocket,
    peer: IpAddr,
    hostname: &str,
    core: MailCore<S>,
    mode: ListenerMode,
) -> io::Result<()> {
    let tls = mode.certificate();
    let submission = matches!(mode, ListenerMode::Submission { .. });
    let deadline = submission
        .then(|| socket.authentication_deadline())
        .transpose()?;
    let mut login = rmail_net::Login::new(&core, deadline);
    let transport: Box<dyn Transport> = Box::new(socket);
    let mut encrypted = matches!(
        mode,
        ListenerMode::Submission {
            implicit_tls: true,
            ..
        }
    );
    let transport: Box<dyn Transport> = if let ListenerMode::Submission {
        certificate,
        implicit_tls: true,
    } = &mode
    {
        Box::new(certificate.accept(transport)?)
    } else {
        transport
    };
    let mut input = BufReader::new(transport);
    let mut failures = 0;
    write!(input.get_mut(), "220 {hostname} ESMTP Blueberry Mail\r\n")?;
    let mut greeting = None;
    let mut extended = false;
    let mut sender = None;
    let mut recipients = Vec::new();
    let mut command = Vec::new();
    let mut envelope = Vec::new();
    loop {
        input.get_mut().flush()?;
        control_line(&mut input, &mut command, b"500 Command too long\r\n")?;
        if let Err(error) = login.check_session() {
            let response = match error {
                Error::Authentication => SESSION_ENDED,
                _ => "421 4.3.0 Session lookup unavailable",
            };
            write!(input.get_mut(), "{response}\r\n")?;
            return input.get_mut().finish();
        }
        let path = envelope::path(&command);
        let options = envelope::mail_options(&command, path, extended, submission && encrypted);
        let options = match options {
            Ok(options) => options,
            Err(reply) => {
                write!(input.get_mut(), "{reply}\r\n")?;
                continue;
            }
        };
        let request = if let Some(options) = &options {
            envelope.clear();
            envelope.extend_from_slice(&command[..options.end]);
            envelope.extend_from_slice(b"\r\n");
            Request::parse(&mut envelope.iter()).map(|mut request| {
                if let Request::Mail { from } = &mut request {
                    from.size = options.size;
                }
                request
            })
        } else {
            Request::parse(&mut command.iter())
        };
        let offer_starttls = tls.is_some() && !encrypted;
        let offer_auth = submission && encrypted && login.token.is_none();
        let reply = match request {
            Ok(Request::Ehlo { host }) | Ok(Request::Helo { host }) => {
                if host.is_empty() {
                    "501 Missing host"
                } else {
                    greeting = Some(host.into_owned());
                    extended = command[..4].eq_ignore_ascii_case(b"EHLO");
                    sender = None;
                    recipients.clear();
                    if extended {
                        write!(
                            input.get_mut(),
                            "250-{hostname}\r\n250-PIPELINING\r\n250-HELP\r\n"
                        )?;
                        if offer_starttls {
                            input.get_mut().write_all(b"250-STARTTLS\r\n")?;
                        }
                        if offer_auth {
                            input.get_mut().write_all(b"250-AUTH PLAIN\r\n")?;
                        }
                        write!(input.get_mut(), "250 SIZE {}\r\n", advertised_size())?;
                    } else {
                        write!(input.get_mut(), "250 {hostname}\r\n")?;
                    }
                    continue;
                }
            }
            Ok(Request::Mail { from }) => {
                if greeting.is_none() {
                    "503 Send HELO first"
                } else if submission && login.token.is_none() {
                    "530 Authentication required"
                } else if sender.is_some() {
                    "503 Transaction already started"
                } else if !command.is_ascii() || from.address.bytes().any(|b| b.is_ascii_control())
                {
                    "553 Invalid sender"
                } else if options.is_none()
                    && path.is_some_and(|p| !p.suffix.trim_ascii().is_empty())
                {
                    "555 Unsupported MAIL parameter"
                } else if from.size as u64 > advertised_size() {
                    "552 5.3.4 Message too large"
                } else {
                    // The parser normalizes quoted local parts. Preserve the validated
                    // wire path in the final Return-Path header.
                    let Some(path) = path.filter(|p| !p.address.iter().any(u8::is_ascii_control))
                    else {
                        input.get_mut().write_all(b"501 Invalid reverse path\r\n")?;
                        continue;
                    };
                    let path = String::from_utf8_lossy(path.address).into_owned();
                    match login
                        .token
                        .as_ref()
                        .map(|token| core.check_sender(token, &path))
                        .transpose()
                    {
                        Ok(_) => {
                            sender = Some(path);
                            "250 Sender accepted"
                        }
                        Err(Error::Denied | Error::Authentication) => "553 Sender not authorized",
                        Err(_) => "451 Sender lookup unavailable",
                    }
                }
            }
            Ok(Request::Rcpt { to }) => {
                if sender.is_none() {
                    "503 Send MAIL first"
                } else if path.is_none() {
                    "501 Invalid forward path"
                } else if path.is_some_and(|p| !p.suffix.trim_ascii().is_empty()) {
                    "555 Unsupported RCPT parameter"
                } else if recipients.len() >= 100 {
                    "452 Too many recipients"
                } else {
                    let wire_address = path.and_then(|p| std::str::from_utf8(p.address).ok());
                    let (address, check) = if let Some(token) = &login.token {
                        let address = wire_address.unwrap_or_default().to_owned();
                        let check = core.check_submission_recipient(token, &address);
                        (address, check)
                    } else {
                        // Prefer the decoded mailbox so redundant quotes still match local accounts.
                        let mut address = to.address.to_ascii_lowercase();
                        let mut check = core.check_local_recipient(&address);
                        if matches!(check, Err(Error::Invalid))
                            && let Some(quoted) = wire_address.filter(|path| path.starts_with('"'))
                        {
                            address = quoted.to_ascii_lowercase();
                            check = core.check_local_recipient(&address);
                        }
                        (address, check)
                    };
                    match check {
                        Ok(()) => {
                            if !recipients.contains(&address) {
                                recipients.push(address);
                            }
                            "250 Recipient accepted"
                        }
                        Err(Error::Invalid) => "553 Invalid recipient",
                        Err(Error::Missing) => "550 5.1.1 Unknown local recipient",
                        Err(_) => "451 Recipient lookup unavailable",
                    }
                }
            }
            Ok(Request::Data) if recipients.is_empty() => "503 Send RCPT first",
            Ok(Request::Data) => {
                input
                    .get_mut()
                    .write_all(b"354 End with <CRLF>.<CRLF>\r\n")?;
                input.get_mut().flush()?;
                let remote = match peer {
                    IpAddr::V4(ip) => format!("[{ip}]"),
                    IpAddr::V6(ip) => format!("[IPv6:{ip}]"),
                };
                let name = greeting
                    .as_deref()
                    .filter(|name| valid_hostname(name))
                    .unwrap_or(&remote);
                let date = httpdate::fmt_http_date(SystemTime::now()).replace("GMT", "+0000");
                let protocol = if login.token.is_some() {
                    "ESMTPSA"
                } else if encrypted {
                    "ESMTPS"
                } else if extended {
                    "ESMTP"
                } else {
                    "SMTP"
                };
                let sender = sender.take().expect("DATA requires a sender");
                let trace = format!(
                    "Received: from {name} ({remote}) by {hostname} with {protocol};\r\n {date}\r\n"
                );
                let recipients = std::mem::take(&mut recipients);
                let mut data = Data::new(&mut input, advertised_size());
                let result = if let Some(token) = &login.token {
                    core.submit(
                        token,
                        &sender,
                        recipients,
                        trace.as_bytes().chain(&mut data),
                    )
                } else {
                    let header = format!("Return-Path: <{sender}>\r\n{trace}");
                    core.receive_inspected(
                        &sender,
                        recipients,
                        header.as_bytes().chain(&mut data),
                        |file| {
                            let dkim = dkim::inspect(file.try_clone()?, header.len() as u64)?;
                            let spf = spf::inspect(peer, name, hostname, &sender);
                            let dmarc = dmarc::inspect(file, header.len() as u64, &spf, &dkim)?;
                            Ok(rmail_core::InboundChecks {
                                dkim: Some(dkim),
                                spf: Some(spf),
                                dmarc: Some(dmarc),
                            })
                        },
                    )
                };
                if matches!(result, Err(Error::Authentication)) {
                    write!(input.get_mut(), "{SESSION_ENDED}\r\n")?;
                    return input.get_mut().finish();
                }
                let response = match result {
                    Ok(()) if submission => "250 Message accepted",
                    Ok(()) => "250 Message delivered",
                    Err(_) if data.complete && data.too_many_hops() => {
                        "554 5.4.6 Too many mail hops"
                    }
                    Err(Error::Invalid) => "554 Invalid submission",
                    Err(Error::Denied) => "550 Sender not authorized",
                    Err(Error::Size) => "552 5.3.4 Message too large",
                    Err(_) if data.failure == Some(io::ErrorKind::InvalidData) => {
                        "554 Invalid message framing"
                    }
                    Err(_) if data.failure == Some(io::ErrorKind::FileTooLarge) => {
                        "552 5.3.4 Message too large"
                    }
                    Err(_) if data.failure.is_some() => "451 4.4.2 Message transfer interrupted",
                    Err(Error::SendingLimit) => "452 Daily sending limit reached",
                    Err(Error::StorageFull) => "452 4.3.1 Insufficient server storage",
                    Err(Error::Quota) => "452 4.2.2 Insufficient mailbox storage",
                    Err(_) => "451 4.3.0 Message could not be stored",
                };
                data.finish_oversized();
                if !data.complete {
                    write!(input.get_mut(), "{response}\r\n")?;
                    return input.get_mut().finish();
                }
                response
            }
            Ok(Request::Rset) => {
                sender = None;
                recipients.clear();
                "250 Reset"
            }
            Ok(Request::Help { value }) => {
                help::reply(
                    input.get_mut(),
                    &value,
                    extended && offer_starttls && sender.is_none(),
                    extended && offer_auth && sender.is_none(),
                    extended,
                    submission && encrypted,
                )?;
                continue;
            }
            Ok(Request::Noop { .. }) => "250 OK",
            Ok(Request::Vrfy { .. }) => "252 Cannot verify user",
            Ok(Request::StartTls) if encrypted || !extended || sender.is_some() => {
                "503 STARTTLS unavailable in this state"
            }
            Ok(Request::StartTls) if tls.is_some() => {
                input.get_mut().write_all(b"220 Ready to start TLS\r\n")?;
                input.get_mut().flush()?;
                // Drop any plaintext commands already buffered across the encryption boundary.
                let secured = tls.as_ref().unwrap().accept(input.into_inner())?;
                input = BufReader::new(Box::new(secured));
                encrypted = true;
                greeting = None;
                extended = false;
                continue;
            }
            Ok(Request::Auth {
                mechanism,
                initial_response,
            }) if encrypted && submission => {
                if !extended || sender.is_some() || login.token.is_some() {
                    "503 AUTH unavailable in this state"
                } else if mechanism != smtp_proto::AUTH_PLAIN {
                    "504 Unsupported authentication mechanism"
                } else {
                    let response =
                        auth::authenticate(&mut login, &mut input, &initial_response, peer)?;
                    if response.starts_with("535") {
                        failures += 1;
                        if failures >= 3 {
                            input
                                .get_mut()
                                .write_all(b"421 Too many authentication failures\r\n")?;
                            return input.get_mut().finish();
                        }
                    }
                    response
                }
            }
            Ok(Request::Auth { .. }) if encrypted => "502 AUTH unavailable on inbound SMTP",
            Ok(Request::Auth { .. }) => "538 Encryption required for authentication",
            Ok(Request::Quit) => {
                input.get_mut().write_all(b"221 Closing connection\r\n")?;
                return input.get_mut().finish();
            }
            Ok(_) => "502 Command not implemented",
            Err(ParseError::UnsupportedParameter { .. }) => "555 Unsupported envelope parameter",
            Err(ParseError::InvalidParameter { .. } | ParseError::SyntaxError { .. }) => {
                "501 Invalid command arguments"
            }
            Err(ParseError::InvalidSenderAddress) => "553 Invalid sender",
            Err(ParseError::InvalidRecipientAddress) => "553 Invalid recipient",
            Err(_) => "500 Invalid command",
        };
        write!(input.get_mut(), "{reply}\r\n")?;
    }
}
fn advertised_size() -> u64 {
    MESSAGE_LIMIT - 2048
}
