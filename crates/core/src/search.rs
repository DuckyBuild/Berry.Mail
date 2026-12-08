//! Bounded extraction of searchable MIME text; original bytes remain authoritative.
use crate::{Error, Result, mime::visit_sections};
use mail_parser::{Message, MessageParser, MimeHeaders};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

/// Compose canonically equivalent characters for indexed and protocol searches.
pub fn normalize_search_text(text: &str) -> std::borrow::Cow<'_, str> {
    icu_normalizer::ComposingNormalizer::new_nfc().normalize(text)
}

const SEARCH_TEXT_BYTES: u64 = 1024 * 1024;

fn append(text: &mut String, value: &str) {
    text.push_str(value);
    text.push('\n');
}
fn attachment_name(text: &mut String, raw: Option<&str>) {
    if let Some(name) = raw {
        append(text, name);
    }
    let displayed = crate::attachments::filename(raw);
    if raw != Some(displayed.as_str()) {
        append(text, &displayed);
    }
}
fn envelope(text: &mut String, msg: &Message<'_>) {
    if let Some(subject) = msg.subject() {
        append(text, subject);
    }
    for addresses in [msg.from(), msg.to(), msg.cc(), msg.bcc()]
        .into_iter()
        .flatten()
    {
        append_addresses(text, addresses);
    }
}

fn append_addresses(text: &mut String, addresses: &mail_parser::Address<'_>) {
    for addr in addresses.iter() {
        if let Some(name) = &addr.name {
            append(text, name);
        }
        if let Some(address) = &addr.address {
            append(text, address);
        }
    }
}

pub fn extract_search_addresses(file: File) -> Result<(String, String)> {
    let headers = crate::read_header_block(file).map_err(|_| Error::Storage)?;
    let mut sender = String::new();
    let mut recipient = String::new();
    if let Some(message) = headers
        .as_deref()
        .and_then(|raw| MessageParser::default().parse_headers(raw))
    {
        if let Some(from) = message.from() {
            append_addresses(&mut sender, from);
        }
        for addresses in [message.to(), message.cc(), message.bcc()]
            .into_iter()
            .flatten()
        {
            append_addresses(&mut recipient, addresses);
        }
    }
    Ok((sender.to_lowercase(), recipient.to_lowercase()))
}
fn append_body(text: &mut String, msg: &Message<'_>) {
    for pos in 0..msg.text_body_count() {
        if let Some(body) = msg.body_text(pos) {
            append(text, &body);
        }
    }
}
fn prefix(file: &mut File) -> Result<String> {
    file.rewind().map_err(|_| Error::Storage)?;
    let mut raw = Vec::new();
    file.take(SEARCH_TEXT_BYTES)
        .read_to_end(&mut raw)
        .map_err(|_| Error::Storage)?;
    let mut text = String::new();
    if let Some(msg) = MessageParser::default().parse(&raw) {
        envelope(&mut text, &msg);
        append_body(&mut text, &msg);
        for part in msg.attachments() {
            attachment_name(&mut text, part.attachment_name());
        }
    }
    Ok(text)
}

pub fn extract_search_document(mut file: File) -> Result<String> {
    if file.metadata().map_err(|_| Error::Storage)?.len() <= SEARCH_TEXT_BYTES {
        return Ok(prefix(&mut file)?.to_lowercase());
    }
    let mut text = String::new();
    let mut remaining = SEARCH_TEXT_BYTES;
    let result = visit_sections(&mut file, |file, section| {
        let msg = section.message;
        if section.root {
            envelope(&mut text, msg);
        }
        if section.attachment {
            attachment_name(&mut text, msg.attachment_name());
        } else if remaining > 0
            && msg
                .content_type()
                .is_none_or(|ty| ty.ctype().eq_ignore_ascii_case("text"))
        {
            let count = (section.body.end - section.body.start).min(remaining);
            file.seek(SeekFrom::Start(section.body.start))
                .map_err(|_| Error::Storage)?;
            let mut raw = section.headers.to_vec();
            file.take(count)
                .read_to_end(&mut raw)
                .map_err(|_| Error::Storage)?;
            remaining -= count;
            if let Some(part) = MessageParser::default().parse(&raw) {
                append_body(&mut text, &part);
            }
        }
        Ok(())
    });
    match result {
        Ok(()) => Ok(text.to_lowercase()),
        // A malformed multipart must not make an otherwise deliverable message fail.
        Err(Error::Invalid | Error::Size) => Ok(prefix(&mut file)?.to_lowercase()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Write};

    #[test]
    fn text_budget_leaves_later_filenames_searchable() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"Content-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\n").unwrap();
        io::copy(&mut io::repeat(b'z').take(SEARCH_TEXT_BYTES), &mut file).unwrap();
        file.write_all(b"after-budget\r\n--x\r\nContent-Disposition: attachment; filename=final.pdf\r\nContent-Type: application/pdf\r\n\r\nprivate-payload\r\n--x--\r\n").unwrap();
        let text = extract_search_document(file).unwrap();
        assert!(text.ends_with("final.pdf\n"));
        assert!(!text.contains("after-budget"));
        assert!(!text.contains("private-payload"));
    }

    #[test]
    fn malformed_large_multipart_keeps_searchable_headers() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"Subject: Archived title\r\nContent-Type: multipart/mixed\r\n\r\n")
            .unwrap();
        file.set_len(SEARCH_TEXT_BYTES + 1).unwrap();
        assert!(
            extract_search_document(file)
                .unwrap()
                .contains("archived title")
        );
    }
}
