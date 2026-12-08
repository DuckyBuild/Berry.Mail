//! Mailbox views for the embedded webmail adapter.
use super::{
    DirectoryPage, Entry, Error, Id, MailCore, Result, SessionToken, Store, directory, require,
};
use mail_parser::{MessageParser, MimeHeaders};
use serde::Serialize;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
};

/// None means this original's headers exceed the parsing budget.
pub fn read_header_block(source: impl Read) -> io::Result<Option<Vec<u8>>> {
    const LIMIT: usize = 256 * 1024;
    let mut headers = Vec::new();
    let mut reader = BufReader::new(source).take(LIMIT as u64 + 1);
    loop {
        let start = headers.len();
        let n = reader.read_until(b'\n', &mut headers)?;
        if headers.len() > LIMIT {
            return Ok(None);
        }
        if n == 0 || matches!(&headers[start..], b"\r\n" | b"\n") {
            return Ok(Some(headers));
        }
    }
}

#[derive(Serialize)]
pub struct FolderSummary {
    pub id: Id,
    pub name: String,
    pub uid_validity: u32,
    pub messages: u32,
    pub unread: u32,
}

#[derive(Serialize)]
pub struct MessageSummary {
    #[serde(flatten)]
    pub entry: Entry,
    pub subject: Option<String>,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
}

/// Search boundaries apply to the folder entry's internal date in Unix seconds.
#[derive(Default, PartialEq, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MessageSearch {
    pub query: String,
    pub sender: String,
    pub recipient: String,
    pub since: Option<i64>,
    pub before: Option<i64>,
    pub read: Option<bool>,
    pub starred: Option<bool>,
    pub answered: Option<bool>,
    pub draft: Option<bool>,
    pub deleted: Option<bool>,
}

fn caption(s: &str) -> String {
    s.chars().take(512).collect()
}

#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SignatureStatus {
    Pass,
    Fail,
    Neutral,
    TemporaryError,
    PermanentError,
    Unchecked,
}

#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
pub struct SignatureCheck {
    pub status: SignatureStatus,
    pub domain: Option<String>,
}

#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SpfStatus {
    Pass,
    Fail,
    SoftFail,
    Neutral,
    None,
    TemporaryError,
    PermanentError,
    Unchecked,
}

#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SpfIdentity {
    MailFrom,
    Helo,
}

#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
pub struct SpfCheck {
    pub identity: SpfIdentity,
    pub domain: Option<String>,
    pub status: SpfStatus,
}

#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DmarcStatus {
    Pass,
    Fail,
    None,
    TemporaryError,
    PermanentError,
    Unchecked,
}

#[derive(Debug, serde::Deserialize, Serialize, PartialEq)]
pub struct DmarcCheck {
    pub domain: Option<String>,
    pub status: DmarcStatus,
    pub policy: Option<String>,
}

#[derive(Default)]
pub struct InboundChecks {
    pub dkim: Option<Vec<SignatureCheck>>,
    pub spf: Option<SpfCheck>,
    pub dmarc: Option<DmarcCheck>,
}

#[derive(Default, Serialize)]
pub struct MessagePreview {
    pub has_external_images: bool,
    pub link_warnings: Vec<(String, String)>,
    pub dmarc: Option<DmarcCheck>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub dkim: Option<Vec<SignatureCheck>>,
    pub spf: Option<SpfCheck>,
}

impl<S: Store> MailCore<S> {
    pub fn message_preview(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
    ) -> Result<MessagePreview> {
        self.preview_with_access(session, folder, uid, false)
    }

    pub fn admin_message_preview(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
    ) -> Result<MessagePreview> {
        self.preview_with_access(session, folder, uid, true)
    }

    fn preview_with_access(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
        admin_view: bool,
    ) -> Result<MessagePreview> {
        let (original, dkim, spf, dmarc) = self.authorized(session, move |db, actor| {
            if admin_view {
                require(db.server_admin(actor)?)?;
            } else {
                require(db.mailbox_owner(folder)? == actor)?;
            }
            let id = db.original(folder, uid)?;
            let checks = db.inbound_dkim(&id)?;
            let spf = db.inbound_spf(&id)?;
            let dmarc = db.inbound_dmarc(&id)?;
            Ok((id, checks, spf, dmarc))
        })?;
        let mut preview =
            match extract_preview(self.0.open_original(&original)?, PreviewMode::Blocked) {
                Err(Error::Invalid | Error::Size) => MessagePreview::default(),
                result => result?,
            };
        preview.dkim = dkim;
        preview.spf = spf;
        preview.dmarc = dmarc;
        Ok(preview)
    }

    pub fn message_with_images(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
    ) -> Result<String> {
        extract_preview(self.open(session, folder, uid)?, PreviewMode::Images)?
            .html
            .ok_or(Error::Missing)
    }

    /// Produce plain display text only. Large originals remain available via streaming download.
    pub fn message_text(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
    ) -> Result<Option<String>> {
        match display_text(self.open(session, folder, uid)?) {
            Err(Error::Invalid | Error::Size) => Ok(None),
            result => result,
        }
    }
    pub fn folders(&self, session: &SessionToken) -> Result<Vec<FolderSummary>> {
        self.authorized(session, |db, actor| {
            db.folder_summaries(db.owned_account(actor)?)
        })
    }
    pub fn message_list(
        &self,
        session: &SessionToken,
        mailbox: Id,
        after: u32,
        limit: u16,
    ) -> Result<DirectoryPage<MessageSummary, u32>> {
        self.search_messages(session, mailbox, after, limit, "")
    }
    pub fn search_messages(
        &self,
        session: &SessionToken,
        mailbox: Id,
        after: u32,
        limit: u16,
        query: &str,
    ) -> Result<DirectoryPage<MessageSummary, u32>> {
        self.filtered_messages(
            session,
            mailbox,
            after,
            limit,
            MessageSearch {
                query: query.into(),
                ..Default::default()
            },
        )
    }
    pub fn filtered_messages(
        &self,
        session: &SessionToken,
        mailbox: Id,
        after: u32,
        limit: u16,
        mut search: MessageSearch,
    ) -> Result<DirectoryPage<MessageSummary, u32>> {
        for term in [&mut search.query, &mut search.sender, &mut search.recipient] {
            *term = term.trim().to_owned();
            if term.len() > 512 || term.chars().any(char::is_control) {
                return Err(Error::Invalid);
            }
        }
        if matches!((search.since,search.before), (Some(start),Some(end)) if end <= start) {
            return Err(Error::Invalid);
        }
        if !(1..=100).contains(&limit) {
            return Err(Error::Invalid);
        }
        let entries = self.authorized(session, move |db, actor| {
            require(db.mailbox_owner(mailbox)? == actor)?;
            let before = if after == 0 {
                i64::from(u32::MAX) + 1
            } else {
                i64::from(after)
            };
            if search == MessageSearch::default() {
                db.entries_before(mailbox, before, limit + 1)
            } else {
                db.search_entries(mailbox, before, limit + 1, &search)
            }
        })?;
        let page = directory::page(entries, limit, |e| e.uid);
        let mut items = Vec::with_capacity(page.items.len());
        for entry in page.items {
            let file = match self.open(session, mailbox, entry.uid) {
                Err(Error::Missing) => continue, // Concurrent IMAP expunge.
                other => other?,
            };
            let raw = read_header_block(file).map_err(|_| Error::Storage)?;
            let message = raw
                .as_deref()
                .and_then(|bytes| MessageParser::default().parse_headers(bytes));
            let sender = message.as_ref().and_then(|m| m.from()?.first());
            items.push(MessageSummary {
                entry,
                subject: message.as_ref().and_then(|m| m.subject()).map(caption),
                from_name: sender.and_then(|s| s.name.as_deref()).map(caption),
                from_address: sender.and_then(|s| s.address.as_deref()).map(caption),
            });
        }
        Ok(DirectoryPage {
            items,
            next: page.next,
        })
    }
}

const MAX_PREVIEW_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Copy, PartialEq)]
enum PreviewMode {
    Text,
    Blocked,
    Images,
}

pub(super) fn display_text(file: File) -> Result<Option<String>> {
    Ok(extract_preview(file, PreviewMode::Text)?.text)
}

fn extract_preview(file: File, mode: PreviewMode) -> Result<MessagePreview> {
    if file.metadata().map_err(|_| Error::Storage)?.len() > MAX_PREVIEW_BYTES {
        return large_body(file, mode);
    }
    let mut bytes = Vec::new();
    file.take(MAX_PREVIEW_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Storage)?;
    if bytes.len() as u64 > MAX_PREVIEW_BYTES {
        return Err(Error::Size);
    }
    Ok(parse_preview(&bytes, mode))
}

fn parse_preview(raw: &[u8], mode: PreviewMode) -> MessagePreview {
    let Some(message) = MessageParser::default().parse(raw) else {
        return MessagePreview::default();
    };
    let mut link_warnings = Vec::new();
    let mut has_external_images = false;
    let html = if mode != PreviewMode::Text {
        message
            .html_body
            .iter()
            .filter_map(|id| message.parts.get(*id as usize))
            .find_map(|part| match &part.body {
                mail_parser::PartType::Html(source) => {
                    if mode == PreviewMode::Blocked {
                        link_warnings = rmail_markdown::mismatched_link_hosts(source);
                    }
                    let (html, has_images) =
                        rmail_markdown::received_html(source, mode == PreviewMode::Images);
                    has_external_images = has_images;
                    Some(html)
                }
                _ => None,
            })
    } else {
        None
    };
    MessagePreview {
        has_external_images,
        link_warnings,
        text: message.body_text(0).map(|text| text.into_owned()),
        html,
        dkim: None,
        spf: None,
        dmarc: None,
    }
}

// Scan multipart boundaries on disk, then decode only the selected body parts.
fn large_body(mut original: File, mode: PreviewMode) -> Result<MessagePreview> {
    let mut plain = None;
    let mut html = None;
    let mut oversized = false;
    super::mime::visit_sections(&mut original, |_, section| {
        if section.attachment {
            return Ok(());
        }
        let msg = section.message;
        let candidate = if msg.content_type().is_none() || msg.is_content_type("text", "plain") {
            &mut plain
        } else if msg.is_content_type("text", "html") {
            &mut html
        } else {
            return Ok(());
        };
        if candidate.is_none() {
            if section.body.end - section.body.start > MAX_PREVIEW_BYTES {
                oversized = true;
            } else {
                *candidate = Some((section.headers.to_vec(), section.body));
            }
        }
        Ok(())
    })?;
    if plain.is_none() && html.is_none() && oversized {
        return Err(Error::Size);
    }
    let mut read = |(mut raw, range): (Vec<u8>, std::ops::Range<u64>), mode| {
        original
            .seek(SeekFrom::Start(range.start))
            .map_err(|_| Error::Storage)?;
        (&mut original)
            .take(range.end - range.start)
            .read_to_end(&mut raw)
            .map_err(|_| Error::Storage)?;
        Ok::<_, Error>(parse_preview(&raw, mode))
    };
    let mut result = MessagePreview::default();
    if let Some(part) = plain
        && mode != PreviewMode::Images
    {
        result = read(part, PreviewMode::Text)?;
    }
    if let Some(part) = html
        && (mode != PreviewMode::Text || result.text.is_none())
    {
        let formatted = read(part, mode)?;
        result.text = result.text.or(formatted.text);
        result.has_external_images = formatted.has_external_images;
        result.html = formatted.html;
        result.link_warnings = formatted.link_warnings;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn link_warnings_follow_the_displayed_html_for_small_and_large_messages() {
        for padding in [0, MAX_PREVIEW_BYTES + 1] {
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(b"Content-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/html\r\n\r\n<a href='https://target.test/path'>shown.test</a>\r\n--x\r\nContent-Type: text/html\r\nContent-Disposition: attachment; filename=other.html\r\n\r\n<a href='https://other.test'>attachment.test</a>").unwrap();
            io::copy(&mut io::repeat(b' ').take(padding), &mut file).unwrap();
            file.write_all(b"\r\n--x--\r\n").unwrap();
            file.rewind().unwrap();
            let preview = extract_preview(file, PreviewMode::Blocked).unwrap();
            assert_eq!(
                preview.link_warnings,
                [("shown.test".into(), "target.test".into())]
            );
            assert!(!preview.html.unwrap().contains("href"));
        }
    }

    #[test]
    fn large_preview_picks_a_readable_body_and_skips_text_attachments() {
        for (plain, expected) in [(b"caf=E9".as_slice(), "café"), (&[][..], "HTML fallback")] {
            let mut file = tempfile::tempfile().unwrap();
            file.write_all(b"Content-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=private.txt\r\n\r\n").unwrap();
            io::copy(&mut io::repeat(b'x').take(MAX_PREVIEW_BYTES), &mut file).unwrap();
            file.write_all(b"\r\n--x\r\nContent-Type: multipart/alternative; boundary=y\r\n\r\n--y\r\nContent-Type: text/html\r\n\r\n<p>HTML fallback</p>\r\n--y\r\nContent-Type: text/plain; charset=iso-8859-1\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n").unwrap();
            if plain.is_empty() {
                io::copy(&mut io::repeat(b'z').take(MAX_PREVIEW_BYTES + 1), &mut file).unwrap();
            } else {
                file.write_all(plain).unwrap();
            }
            file.write_all(b"\r\n--y--\r\n--x--\r\n").unwrap();
            file.rewind().unwrap();
            let preview = extract_preview(file, PreviewMode::Blocked).unwrap();
            assert_eq!(preview.text.unwrap().trim(), expected);
            assert_eq!(preview.html.unwrap().trim(), "<p>HTML fallback</p>");
        }
    }
}
