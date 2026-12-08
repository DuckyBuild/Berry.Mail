//! Search transfer-decoded MIME text without retaining complete bodies.
use super::{Failure, Result, headers, mime::Entity};
use encoding_rs::{Encoding, UTF_8};
use mail_parser::{MessageParser, parsers::MessageStream};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
};

#[derive(Default)]
pub struct Terms<'a>(BTreeMap<&'a [u8], Term>);

struct Term {
    lowercase: String,
    normalized: String,
}

impl<'a> Terms<'a> {
    pub fn insert(&mut self, query: &'a [u8]) -> Result<()> {
        let text = std::str::from_utf8(query).map_err(|_| Failure::Bad)?;
        self.0.entry(query).or_insert_with(|| {
            let lowercase = text.to_lowercase();
            let normalized = rmail_core::normalize_search_text(&lowercase).into_owned();
            Term {
                lowercase,
                normalized,
            }
        });
        Ok(())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn search(&self, file: &mut File, size: u64) -> Result<Hits<'a>> {
        let root = Entity::index(file, size)?;
        let mut hits = Hits::default();
        self.visit(file, &root, &mut hits, false)?;
        Ok(hits)
    }
    fn visit(
        &self,
        file: &mut File,
        node: &Entity,
        hits: &mut Hits<'a>,
        embedded: bool,
    ) -> Result<()> {
        file.seek(SeekFrom::Start(node.header.start))?;
        let raw = headers::read(file.take(node.header.end - node.header.start))?;
        if let Some(message) = MessageParser::default().parse_headers(&raw) {
            for (name, value) in message.headers_raw() {
                let decoded = MessageStream::new(value.as_bytes()).parse_unstructured();
                let field = format!("{name}: {}", decoded.as_text().unwrap_or("")).to_lowercase();
                let field = rmail_core::normalize_search_text(&field);
                self.record(&field, embedded, hits, |term| &term.normalized);
            }
        }
        if node.kind == "TEXT"
            && let Some(charset) = node
                .charset
                .as_deref()
                .map_or(Some(UTF_8), |name| Encoding::for_label(name.as_bytes()))
        {
            file.seek(SeekFrom::Start(node.body.start))?;
            let mut part_hits = Hits::default();
            let mut decoder = charset.new_decoder_with_bom_removal();
            let max = self
                .0
                .values()
                .map(|term| term.lowercase.len())
                .max()
                .unwrap_or_default();
            let mut overlap = String::new();
            let mut chars = String::new();
            let mut emit = |bytes: &[u8], last| {
                chars.clear();
                chars.reserve(decoder.max_utf8_buffer_length(bytes.len()).unwrap());
                let (result, consumed, _) = decoder.decode_to_string(bytes, &mut chars, last);
                debug_assert_eq!(result, encoding_rs::CoderResult::InputEmpty);
                debug_assert_eq!(consumed, bytes.len());
                overlap.extend(chars.chars().flat_map(char::to_lowercase));
                if !last && overlap.len() < max + max.max(8192) {
                    return Ok(());
                }
                self.record(&overlap, true, &mut part_hits, |term| &term.lowercase);
                let mut split = overlap.len().saturating_sub(max.saturating_sub(1));
                while !overlap.is_char_boundary(split) {
                    split -= 1;
                }
                overlap.drain(..split);
                Ok(())
            };
            match rmail_core::mime::decode(
                file.take(node.body.end - node.body.start),
                &node.encoding,
                &mut emit,
            ) {
                Ok(()) => hits.0.extend(part_hits.0),
                // An unreadable text part must not hide its headers, siblings or other messages.
                Err(rmail_core::mime::MimeError::Invalid(_)) => (),
                Err(error) => return Err(error.into()),
            }
        }
        for child in &node.children {
            self.visit(file, child, hits, embedded)?;
        }
        if let Some(child) = &node.embedded {
            self.visit(file, child, hits, true)?;
        }
        Ok(())
    }
    fn record(&self, text: &str, body: bool, hits: &mut Hits<'a>, needle: impl Fn(&Term) -> &str) {
        for (&key, term) in &self.0 {
            if text.contains(needle(term)) {
                let found_in_body = hits.0.entry(key).or_default();
                *found_in_body |= body;
            }
        }
    }
}

#[derive(Default)]
// A present key matches TEXT. Its value records whether it also matches BODY.
pub struct Hits<'a>(BTreeMap<&'a [u8], bool>);
impl Hits<'_> {
    pub fn contains(&self, query: &[u8], body: bool) -> bool {
        self.0
            .get(query)
            .is_some_and(|found_in_body| !body || *found_in_body)
    }
}
