//! TLS IMAP adapter over the shared Mail Core.
mod body_search;
mod envelope;
mod fetch;
mod headers;
mod idle;
mod mime;
mod search;
mod selected;
mod uidplus;
mod wire;
use imap_codec::{
    CommandCodec,
    decode::{CommandDecodeError, Decoder},
    imap_types::{command::CommandBody as Cmd, core::LiteralMode, mailbox::Mailbox},
};
use rmail_core::{Error, MailCore, Store};
use rmail_net::{Login, SignInError, TimedSocket, Transport};
use rmail_tls::Certificate;
use std::{
    collections::BTreeMap,
    future::Future,
    io::{self, BufReader, Read, Write},
    net::IpAddr,
};
use tokio::net::TcpListener;

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("I/O error")]
    Io(#[from] io::Error),
    #[error("Mail operation failed")]
    Core(#[from] Error),
    #[error("Invalid command arguments")]
    Bad,
    #[error("{0}")]
    No(&'static str),
}
impl From<rmail_core::mime::MimeError> for Failure {
    fn from(e: rmail_core::mime::MimeError) -> Self {
        match e {
            rmail_core::mime::MimeError::Io(e) => Self::Io(e),
            rmail_core::mime::MimeError::Invalid(reason) => Self::No(reason),
        }
    }
}
type Result<T> = std::result::Result<T, Failure>;
type Stream = BufReader<Box<dyn Transport>>;
const COMMAND_LIMIT: usize = 64 * 1024;

pub async fn serve<S: Store>(
    listener: TcpListener,
    core: MailCore<S>,
    certificate: Certificate,
    implicit: bool,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    let busy = (!implicit).then_some(&b"* BYE Too many connections\r\n"[..]);
    rmail_net::serve(listener, busy, stop, move |socket, peer| {
        let _connection = core.track_connection(rmail_core::MailProtocol::Imap);
        session(socket, peer, &core, &certificate, implicit)
    })
    .await
}

#[derive(Default)]
struct MailboxNode {
    selectable: bool,
    has_children: bool,
}

struct Session<'a, S: Store> {
    login: Login<'a, S>,
    selected: Option<selected::Selection>,
}
impl<S: Store> Session<'_, S> {
    fn token(&self) -> Result<&rmail_core::SessionToken> {
        self.login
            .token
            .as_ref()
            .ok_or(Failure::No("Authenticate first"))
    }
    fn find_folder(&self, mailbox: &Mailbox<'_>) -> Result<Option<rmail_core::Mailbox>> {
        let name = wire::mailbox(mailbox)?;
        Ok(self.login.core.find_own_folder(self.token()?, &name)?)
    }
    fn folder(&self, mailbox: &Mailbox<'_>) -> Result<rmail_core::Mailbox> {
        self.find_folder(mailbox)?
            .ok_or(Failure::No("[NONEXISTENT] Unknown mailbox"))
    }
    fn destination(&self, mailbox: &Mailbox<'_>) -> Result<rmail_core::Mailbox> {
        self.find_folder(mailbox)?
            .ok_or(Failure::No("[TRYCREATE] Unknown mailbox"))
    }
    fn finish_append(
        &mut self,
        folder: &rmail_core::Mailbox,
        uid: u32,
        out: &mut dyn Write,
    ) -> Result<String> {
        if let Some(selected) = self.selected.as_mut().filter(|s| s.id == folder.id) {
            let token = self
                .login
                .token
                .as_ref()
                .expect("APPEND requires authentication");
            selected.refresh_after_commit(self.login.core, token, out)?;
        }
        Ok(uidplus::appended(folder.uid_validity, uid))
    }
    fn command(
        &mut self,
        body: &Cmd<'_>,
        extensions: &[(usize, wire::StatusExtension)],
        out: &mut dyn Write,
    ) -> Result<String> {
        let core = self.login.core;
        let token = self.token()?;
        let account = core.own_account(token)?;
        match body {
            Cmd::Subscribe { mailbox } | Cmd::Unsubscribe { mailbox } => {
                core.set_subscription(
                    token,
                    &wire::mailbox(mailbox)?,
                    matches!(body, Cmd::Subscribe { .. }),
                )?;
            }
            Cmd::List {
                reference,
                mailbox_wildcard,
            }
            | Cmd::Lsub {
                reference,
                mailbox_wildcard,
            } => {
                let lsub = matches!(body, Cmd::Lsub { .. });
                let verb = if lsub { "LSUB" } else { "LIST" };
                let reference = wire::mailbox(reference)?;
                let pattern = wire::pattern(mailbox_wildcard)?;
                if pattern.is_empty() {
                    if !lsub {
                        write!(out, "* LIST (\\Noselect) \"/\" \"\"\r\n")?;
                    }
                } else {
                    let names = if lsub {
                        core.subscription_states(token)?
                    } else {
                        core.mailboxes(token, account)?
                            .into_iter()
                            .map(|m| (m.name, true))
                            .collect()
                    };
                    let mut tree = BTreeMap::<String, MailboxNode>::new();
                    for (name, selectable) in names {
                        for (at, _) in name
                            .match_indices('/')
                            .filter(|_| !lsub || pattern.ends_with('%'))
                        {
                            tree.entry(name[..at].to_owned()).or_default().has_children = true;
                        }
                        tree.entry(name).or_default().selectable = selectable;
                    }
                    for (name, node) in tree {
                        if wire::list_matches(&reference, &pattern, &name) {
                            let attrs = if !node.selectable {
                                r"\Noselect"
                            } else if lsub {
                                ""
                            } else {
                                wire::special_use(&name)
                            };
                            let children = if lsub {
                                ""
                            } else if node.has_children {
                                r"\HasChildren"
                            } else {
                                r"\HasNoChildren"
                            };
                            let separator = if !attrs.is_empty() && !children.is_empty() {
                                " "
                            } else {
                                ""
                            };
                            write!(
                                out,
                                "* {verb} ({attrs}{separator}{children}) \"/\" {}\r\n",
                                wire::quoted_name(&name)
                            )?;
                        }
                    }
                }
            }
            Cmd::Create { mailbox } => {
                let name = wire::mailbox(mailbox)?;
                core.create_folder(token, account, name.strip_suffix('/').unwrap_or(&name))
                    .map_err(folder_write_failure)?;
            }
            Cmd::Delete { mailbox } => {
                let id = core
                    .delete_named_folder(token, &wire::mailbox(mailbox)?)
                    .map_err(folder_write_failure)?;
                if self.selected.as_ref().is_some_and(|s| s.id == id) {
                    self.selected = None;
                }
            }
            Cmd::Rename { from, to } => {
                core.rename_named_folder(token, &wire::mailbox(from)?, &wire::mailbox(to)?)
                    .map_err(folder_write_failure)?;
            }
            Cmd::GetQuotaRoot { mailbox } => {
                let folder = self.folder(mailbox)?;
                let usage = core.mailbox_quota(token)?;
                write!(
                    out,
                    "* QUOTAROOT {} \"\"\r\n",
                    wire::quoted_name(&folder.name)
                )?;
                wire::quota(out, &usage)?;
            }
            Cmd::GetQuota { root } => {
                if !root.as_ref().is_empty() {
                    return Err(Failure::No("Unknown quota root"));
                }
                wire::quota(out, &core.mailbox_quota(token)?)?;
            }
            Cmd::SetQuota { .. } => return Err(Failure::No("[NOPERM] Quota is read-only")),
            Cmd::Status {
                mailbox,
                item_names,
            } => {
                use imap_codec::imap_types::status::StatusDataItemName::*;
                let (status, storage) = core.mailbox_status_with_storage(
                    token,
                    self.folder(mailbox)?.id,
                    item_names.iter().any(|item| matches!(item, DeletedStorage))
                        || extensions
                            .iter()
                            .any(|(_, e)| matches!(e, wire::StatusExtension::Size)),
                )?;
                let mut items = Vec::new();
                let mut limits = extensions.iter().copied().peekable();
                for (index, item) in item_names.iter().enumerate() {
                    if let Some((_, extension)) = limits.next_if(|(pos, _)| *pos == index) {
                        items.push(match extension {
                            wire::StatusExtension::AppendLimit => {
                                format!("APPENDLIMIT {}", rmail_system::MESSAGE_LIMIT)
                            }
                            wire::StatusExtension::Size => {
                                format!("SIZE {}", storage.as_ref().ok_or(Error::Integrity)?.bytes)
                            }
                        });
                        continue;
                    }
                    let (key, value) = match item {
                        Messages => ("MESSAGES", status.messages),
                        UidNext => (
                            "UIDNEXT",
                            u32::try_from(status.uid_next)
                                .map_err(|_| Failure::No("Mailbox UID space exhausted"))?,
                        ),
                        UidValidity => ("UIDVALIDITY", status.uid_validity),
                        Unseen => ("UNSEEN", status.unseen),
                        Recent => ("RECENT", status.recent),
                        Deleted => ("DELETED", status.deleted),
                        DeletedStorage => {
                            let bytes = storage.as_ref().ok_or(Error::Integrity)?.deleted_bytes;
                            items.push(format!("DELETED-STORAGE {bytes}"));
                            continue;
                        }
                    };
                    items.push(format!("{key} {value}"));
                }
                write!(
                    out,
                    "* STATUS {} ({})\r\n",
                    wire::quoted_name(&wire::mailbox(mailbox)?),
                    items.join(" ")
                )?;
            }
            Cmd::Select { mailbox } | Cmd::Examine { mailbox } => {
                self.selected = None;
                let token = self.token()?;
                let id = self.folder(mailbox)?.id;
                let readonly = matches!(body, Cmd::Examine { .. });
                let membership_revision = core.revision();
                let (status, entries) = core.selection_snapshot(token, id, !readonly)?;
                let recent = entries
                    .iter()
                    .rev()
                    .take_while(|e| i64::from(e.uid) >= status.first_recent_uid)
                    .map(|e| e.uid)
                    .collect();
                let perm = if readonly { "" } else { wire::FLAGS };
                write!(
                    out,
                    "* FLAGS ({} \\Recent)\r\n* OK [PERMANENTFLAGS ({perm})] Flags\r\n* {} EXISTS\r\n* {} RECENT\r\n* OK [UIDVALIDITY {}] Mailbox identity\r\n",
                    wire::FLAGS,
                    entries.len(),
                    status.recent,
                    status.uid_validity,
                )?;
                if let Ok(next) = u32::try_from(status.uid_next) {
                    write!(out, "* OK [UIDNEXT {next}] Next UID\r\n")?;
                }
                if let Some(i) = entries.iter().position(|e| e.flags & 1 == 0) {
                    write!(out, "* OK [UNSEEN {}] First unseen\r\n", i + 1)?;
                }
                self.selected = Some(selected::Selection {
                    id,
                    entries,
                    readonly,
                    recent,
                    membership_revision,
                });
                return Ok(if readonly {
                    "[READ-ONLY] Selected"
                } else {
                    "[READ-WRITE] Selected"
                }
                .into());
            }
            Cmd::Append {
                mailbox,
                flags,
                date,
                message,
            } => {
                let folder = self.destination(mailbox)?;
                let uid = core.append_with_internal_date(
                    token,
                    folder.id,
                    message.as_ref(),
                    wire::bits(flags)?,
                    date.as_ref().map(|d| wire::append_date(d.as_ref())),
                )?;
                return self.finish_append(&folder, uid, out);
            }
            Cmd::Close | Cmd::Unselect => {
                let selection = self
                    .selected
                    .as_ref()
                    .ok_or(Failure::No("Select a mailbox first"))?;
                if matches!(body, Cmd::Close) && !selection.readonly {
                    core.expunge(token, selection.id)?;
                }
                self.selected = None;
            }
            _ => {
                let destination = match body {
                    Cmd::Copy { mailbox, .. } | Cmd::Move { mailbox, .. } => {
                        Some(self.destination(mailbox)?)
                    }
                    _ => None,
                };
                let token = self.login.token.as_ref().unwrap();
                return self
                    .selected
                    .as_mut()
                    .ok_or(Failure::No("Select a mailbox first"))?
                    .command(core, token, body, destination, out);
            }
        }
        Ok("Completed".into())
    }
}

fn capabilities(encrypted: bool) -> String {
    let capabilities = if encrypted {
        "IMAP4rev1 NAMESPACE QUOTA QUOTA=RES-STORAGE UIDPLUS CHILDREN UNSELECT MOVE IDLE AUTH=PLAIN SASL-IR"
    } else {
        "IMAP4rev1 NAMESPACE CHILDREN STARTTLS LOGINDISABLED"
    };
    format!(
        "{capabilities} STATUS=SIZE LITERAL- APPENDLIMIT={}",
        rmail_system::MESSAGE_LIMIT
    )
}
fn session<S: Store>(
    mut socket: TimedSocket,
    peer: IpAddr,
    core: &MailCore<S>,
    cert: &Certificate,
    mut encrypted: bool,
) -> io::Result<()> {
    socket.set_lifetime(std::time::Duration::from_secs(86400));
    let login = Login::new(core, Some(socket.authentication_deadline()?));
    let timeout = socket.read_timeout();
    timeout.set(std::time::Duration::from_secs(1800));
    let transport: Box<dyn Transport> = if encrypted {
        Box::new(cert.accept(socket)?)
    } else {
        Box::new(socket)
    };
    let mut input = BufReader::new(transport);
    let mut state = Session {
        login,
        selected: None,
    };
    write!(
        input.get_mut(),
        "* OK [CAPABILITY {}] Blueberry Mail ready\r\n",
        capabilities(encrypted)
    )?;
    let codec = CommandCodec::default();
    let mut bytes = Vec::new();
    'command: loop {
        bytes.clear();
        input.get_mut().flush()?;
        wire::read_command_line(&mut input, &mut bytes, COMMAND_LIMIT)?;
        if let Err(error) = state.login.check_session() {
            return close_session(input.get_mut().as_mut(), error);
        }
        let extension = wire::tagged_command(&bytes);
        if let Some((tag, command)) = extension
            && command.eq_ignore_ascii_case("NAMESPACE")
        {
            let result = state.token().and_then(|token| {
                core.own_account(token)?;
                input
                    .get_mut()
                    .write_all(b"* NAMESPACE ((\"\" \"/\")) NIL NIL\r\n")?;
                Ok("NAMESPACE completed")
            });
            respond(input.get_mut(), tag, result)?;
            continue;
        }
        if let Some((tag, command)) = extension
            && let Some(set) = uidplus::expunge_command(command)
        {
            let result = set.and_then(|set| {
                let token = state
                    .login
                    .token
                    .as_ref()
                    .ok_or(Failure::No("Authenticate first"))?;
                let selected = state
                    .selected
                    .as_mut()
                    .ok_or(Failure::No("Select a mailbox first"))?;
                selected.expunge_uids(core, token, &set, input.get_mut())?;
                Ok("UID EXPUNGE completed")
            });
            respond(input.get_mut(), tag, result)?;
            continue;
        }
        let (cmd, extensions) = loop {
            let extensions = wire::status_extensions(&mut bytes);
            match codec.decode(&bytes) {
                Ok(([], cmd)) => break (cmd, extensions),
                Err(CommandDecodeError::LiteralFound {
                    tag,
                    length,
                    mode: LiteralMode::Sync,
                }) => {
                    let tag = tag.as_ref().to_owned();
                    let marker = bytes
                        .iter()
                        .rposition(|b| *b == b'{')
                        .ok_or(io::ErrorKind::InvalidData)?;
                    let mut probe = bytes[..marker].to_vec();
                    probe.extend_from_slice(b"{0}\r\n\r\n");
                    if let Ok(([], cmd)) = codec.decode(&probe)
                        && let Cmd::Append {
                            mailbox,
                            flags,
                            date,
                            ..
                        } = cmd.body
                    {
                        let target = state
                            .destination(&mailbox)
                            .and_then(|id| Ok((id, wire::bits(&flags)?)));
                        if u64::from(length) > rmail_system::MESSAGE_LIMIT {
                            write!(input.get_mut(), "{tag} NO [TOOBIG] Message too large\r\n")?;
                            continue 'command;
                        }
                        match target {
                            Err(e) => {
                                respond(input.get_mut(), &tag, Err::<&str, _>(e))?;
                            }
                            Ok((folder, bits)) => {
                                input.get_mut().write_all(b"+ Send message\r\n")?;
                                input.get_mut().flush()?;
                                let mut literal = wire::Literal {
                                    input: &mut input,
                                    remaining: length.into(),
                                    finished: false,
                                };
                                let result = core.append_with_internal_date(
                                    state.login.token.as_ref().unwrap(),
                                    folder.id,
                                    &mut literal,
                                    bits,
                                    date.map(|d| wire::append_date(d.as_ref())),
                                );
                                if !literal.finished {
                                    return Err(io::ErrorKind::InvalidData.into());
                                }
                                let response = result.map_err(Failure::from).and_then(|uid| {
                                    state.finish_append(&folder, uid, input.get_mut())
                                });
                                respond(input.get_mut(), &tag, response)?;
                            }
                        }
                        continue 'command;
                    }
                    let end = bytes.len() + length as usize;
                    if end >= COMMAND_LIMIT {
                        write!(input.get_mut(), "{tag} BAD Command too long\r\n")?;
                        continue 'command;
                    }
                    input.get_mut().write_all(b"+ Continue\r\n")?;
                    input.get_mut().flush()?;
                    let start = bytes.len();
                    bytes.resize(end, 0);
                    input.read_exact(&mut bytes[start..])?;
                    wire::read_command_line(&mut input, &mut bytes, COMMAND_LIMIT)?;
                }
                Err(CommandDecodeError::LiteralFound { .. }) => {
                    input
                        .get_mut()
                        .write_all(b"* BYE Invalid literal framing\r\n")?;
                    return input.get_mut().finish();
                }
                _ => {
                    let candidate = bytes
                        .split(|b| b.is_ascii_whitespace())
                        .next()
                        .unwrap_or_default();
                    let tag = std::str::from_utf8(candidate)
                        .ok()
                        .and_then(|s| imap_codec::imap_types::core::Tag::try_from(s).ok());
                    let label = tag.as_ref().map_or("*", |t| t.as_ref());
                    write!(input.get_mut(), "{label} BAD Invalid command\r\n")?;
                    continue 'command;
                }
            }
        };
        let tag = cmd.tag.as_ref();
        let result = match cmd.body {
            Cmd::Search { ref charset, .. }
                if search::ascii_charset(charset.as_ref().map(|c| c.as_ref()))
                    && !bytes.is_ascii() =>
            {
                Err(Failure::Bad)
            }
            Cmd::Capability => {
                write!(
                    input.get_mut(),
                    "* CAPABILITY {}\r\n",
                    capabilities(encrypted)
                )?;
                Ok("Completed")
            }
            Cmd::Idle => match idle::wait(&mut input, &timeout, &mut state) {
                Err(Failure::Core(error @ (Error::Authentication | Error::Storage))) => {
                    return close_session(input.get_mut().as_mut(), error);
                }
                result => result.map(|()| "IDLE completed"),
            },
            Cmd::Authenticate {
                mechanism: imap_codec::imap_types::auth::AuthMechanism::Plain,
                initial_response,
            } if encrypted && state.login.token.is_none() => {
                use base64::{Engine, engine::general_purpose::STANDARD};
                let payload = if let Some(response) = initial_response {
                    Some(response.declassify().to_vec())
                } else {
                    input.get_mut().write_all(b"+ \r\n")?;
                    input.get_mut().flush()?;
                    let mut line = Vec::new();
                    wire::read_line(&mut input, &mut line, 12288)?;
                    STANDARD.decode(&line[..line.len() - 2]).ok()
                };
                match payload.and_then(|bytes| String::from_utf8(bytes).ok()) {
                    Some(plain) => match rmail_net::plain_credentials(&plain) {
                        Some((username, password)) => state
                            .login
                            .sign_in_from(username, password, peer, rmail_core::SessionSource::Imap)
                            .map(|()| "Authenticated")
                            .map_err(signin_failure),
                        None => Err(Failure::Bad),
                    },
                    None => Err(Failure::Bad),
                }
            }
            Cmd::Logout => {
                write!(
                    input.get_mut(),
                    "* BYE Closing connection\r\n{tag} OK Logout completed\r\n"
                )?;
                return input.get_mut().finish();
            }
            Cmd::StartTLS if !encrypted => {
                write!(input.get_mut(), "{tag} OK Begin TLS\r\n")?;
                input.get_mut().flush()?;
                input = BufReader::new(Box::new(cert.accept(input.into_inner())?));
                encrypted = true;
                continue;
            }
            Cmd::Login { username, password } if encrypted && state.login.token.is_none() => {
                match std::str::from_utf8(username.as_ref())
                    .ok()
                    .zip(std::str::from_utf8(password.declassify().as_ref()).ok())
                {
                    Some((u, p)) => state
                        .login
                        .sign_in_from(u, p, peer, rmail_core::SessionSource::Imap)
                        .map(|()| "Authenticated")
                        .map_err(signin_failure),
                    None => Err(Failure::Bad),
                }
            }
            Cmd::Login { .. } if !encrypted => Err(Failure::No("[PRIVACYREQUIRED] TLS required")),
            Cmd::Noop if state.selected.is_none() => Ok("Completed"),
            ref body => {
                let result = state.command(body, &extensions, input.get_mut());
                respond(input.get_mut(), tag, result)?;
                continue;
            }
        };
        respond(input.get_mut(), tag, result)?;
    }
}
fn close_session(out: &mut dyn Transport, error: Error) -> io::Result<()> {
    let reply = match error {
        Error::Authentication => "* BYE Session ended\r\n",
        _ => "* BYE Session lookup unavailable\r\n",
    };
    out.write_all(reply.as_bytes())?;
    out.finish()
}

fn respond(
    out: &mut dyn Write,
    tag: &str,
    result: Result<impl std::fmt::Display>,
) -> io::Result<()> {
    let response = match result {
        Ok(text) => return write!(out, "{tag} OK {text}\r\n"),
        Err(Failure::Io(e)) => return Err(e),
        Err(Failure::Bad) => "BAD Invalid or unsupported arguments",
        Err(Failure::No(text)) => return write!(out, "{tag} NO {text}\r\n"),
        Err(Failure::Core(Error::StorageFull)) => "NO [UNAVAILABLE] Insufficient server storage",
        Err(Failure::Core(Error::Quota)) => "NO [OVERQUOTA] Quota exceeded",
        Err(Failure::Core(Error::Denied | Error::Authentication)) => "NO [NOPERM] Access denied",
        Err(Failure::Core(Error::Missing)) => "NO Mailbox or message unavailable",
        Err(Failure::Core(_)) => "NO Mailbox operation failed",
    };
    write!(out, "{tag} {response}\r\n")
}

fn folder_write_failure(error: Error) -> Failure {
    match error {
        Error::Missing => Failure::No("[NONEXISTENT] Unknown mailbox"),
        Error::Conflict => Failure::No("[ALREADYEXISTS] Mailbox already exists"),
        other => other.into(),
    }
}

fn signin_failure(error: SignInError) -> Failure {
    match error {
        SignInError::Invalid | SignInError::FactorRequired => {
            Failure::No("[AUTHENTICATIONFAILED] Invalid credentials")
        }
        SignInError::Busy => Failure::No("[UNAVAILABLE] Authentication busy"),
    }
}
