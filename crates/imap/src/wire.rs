use super::{Failure, Result};
use encodify::utf7::IMAP;
use imap_codec::imap_types::{
    core::Tag,
    flag::Flag,
    mailbox::{ListMailbox, Mailbox},
    sequence::{SeqOrUid, Sequence, SequenceSet},
};
use std::io::{self, BufRead, Read};

pub fn append_date(date: &chrono::DateTime<chrono::FixedOffset>) -> rmail_core::InternalDate {
    rmail_core::InternalDate {
        timestamp: date.timestamp(),
        offset_minutes: (date.offset().local_minus_utc() / 60) as i16,
    }
}
pub fn internal_date(entry: &rmail_core::Entry) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    let offset = chrono::FixedOffset::east_opt(i32::from(entry.internal_offset_minutes) * 60)?;
    Some(chrono::DateTime::from_timestamp(entry.internal_date, 0)?.with_timezone(&offset))
}

/// Split a tagged extension command not represented by imap-codec 1.x.
pub fn tagged_command(input: &[u8]) -> Option<(&str, &str)> {
    let line = std::str::from_utf8(input.strip_suffix(b"\r\n")?).ok()?;
    let (tag, command) = line.split_once(' ')?;
    Tag::try_from(tag).ok()?;
    Some((tag, command))
}

#[derive(Clone, Copy)]
pub enum StatusExtension {
    AppendLimit,
    Size,
}

/// Decode extension items using a known atom and restore their positions in the reply.
pub fn status_extensions(command: &mut Vec<u8>) -> Vec<(usize, StatusExtension)> {
    if !command
        .split(|&b| b == b' ')
        .nth(1)
        .is_some_and(|verb| verb.eq_ignore_ascii_case(b"STATUS"))
    {
        return Vec::new();
    }
    let Some(prefix) = command.strip_suffix(b")\r\n") else {
        return Vec::new();
    };
    let Some(start) = prefix.windows(2).rposition(|w| w == b" (") else {
        return Vec::new();
    };
    let start = start + 2;
    let mut extensions = Vec::new();
    let mut items = Vec::new();
    for (index, atom) in prefix[start..].split(|&b| b == b' ').enumerate() {
        if index != 0 {
            items.push(b' ');
        }
        let extension = if atom.eq_ignore_ascii_case(b"SIZE") {
            StatusExtension::Size
        } else if atom.eq_ignore_ascii_case(b"APPENDLIMIT") {
            StatusExtension::AppendLimit
        } else {
            items.extend_from_slice(atom);
            continue;
        };
        extensions.push((index, extension));
        items.extend_from_slice(b"MESSAGES");
    }
    if !extensions.is_empty() {
        command.truncate(start);
        command.extend(items);
        command.extend_from_slice(b")\r\n");
    }
    extensions
}

pub fn mailbox(value: &Mailbox<'_>) -> Result<String> {
    match value {
        Mailbox::Inbox => Ok("Inbox".into()),
        Mailbox::Other(s) => IMAP.decode(s.as_ref()).map_err(|_| Failure::Bad),
    }
}
pub fn pattern(value: &ListMailbox<'_>) -> Result<String> {
    IMAP.decode(match value {
        ListMailbox::Token(s) => s.as_ref(),
        ListMailbox::String(s) => s.as_ref(),
    })
    .map_err(|_| Failure::Bad)
}
pub fn quota(out: &mut dyn io::Write, usage: &rmail_core::MailboxQuota) -> io::Result<()> {
    if let Some(limit) = usage.limit {
        let used = usage.used.div_ceil(1024);
        let limit = limit.div_ceil(1024);
        write!(out, "* QUOTA \"\" (STORAGE {used} {limit})\r\n")
    } else {
        out.write_all(b"* QUOTA \"\" ()\r\n")
    }
}

pub fn quoted_name(name: &str) -> String {
    quote_ascii(&IMAP.encode(name))
}

pub fn quote_ascii(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}
/// RFC 6154 attributes on ordinary LIST responses for the server's named folders.
pub fn special_use(name: &str) -> &'static str {
    match name {
        "Spam" => r"\Junk",
        "Trash" => r"\Trash",
        "Drafts" => r"\Drafts",
        "Archive" => r"\Archive",
        "Sent" => r"\Sent",
        _ => "",
    }
}
pub fn list_matches(reference: &str, pattern: &str, name: &str) -> bool {
    if name == "Inbox" {
        return name
            .split_at_checked(reference.len())
            .is_some_and(|(prefix, suffix)| {
                prefix.eq_ignore_ascii_case(reference) && matches(pattern, suffix, true)
            });
    }
    name.strip_prefix(reference)
        .is_some_and(|suffix| matches(pattern, suffix, false))
}

/// A linear-space dynamic program avoids recursive wildcard backtracking.
fn matches(pattern: &str, name: &str, ignore_case: bool) -> bool {
    let chars: Vec<_> = name.chars().collect();
    let mut matched = vec![false; chars.len() + 1];
    matched[0] = true;
    for token in pattern.chars() {
        let mut previous = matched[0];
        let wildcard = matches!(token, '*' | '%');
        matched[0] &= wildcard;
        for (i, &ch) in chars.iter().enumerate() {
            let old = matched[i + 1];
            matched[i + 1] = if wildcard {
                old || (matched[i] && (token == '*' || ch != '/'))
            } else {
                previous && (token == ch || (ignore_case && token.eq_ignore_ascii_case(&ch)))
            };
            previous = old;
        }
    }
    matched[chars.len()]
}
pub const FLAGS: &str = "\\Seen \\Answered \\Flagged \\Deleted \\Draft";
pub fn flags(bits: u8, recent: bool) -> String {
    FLAGS
        .split(' ')
        .enumerate()
        .filter_map(|(i, f)| (bits & (1 << i) != 0).then_some(f))
        .chain(recent.then_some("\\Recent"))
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn bits(flags: &[Flag<'_>]) -> Result<u8> {
    flags.iter().try_fold(0, |bits, flag| {
        Ok(bits
            | match flag {
                Flag::Seen => 1,
                Flag::Answered => 2,
                Flag::Flagged => 4,
                Flag::Deleted => 8,
                Flag::Draft => 16,
                _ => return Err(Failure::No("Unsupported flag")),
            })
    })
}
pub fn validate_sequence_numbers(set: &SequenceSet, count: usize) -> Result<()> {
    let valid = |number: &SeqOrUid| match number {
        SeqOrUid::Value(n) => n.get() as usize <= count,
        SeqOrUid::Asterisk => count != 0,
    };
    if set.0.as_ref().iter().all(|item| match item {
        Sequence::Single(n) => valid(n),
        Sequence::Range(first, last) => valid(first) && valid(last),
    }) {
        Ok(())
    } else {
        Err(Failure::Bad)
    }
}

pub fn includes(set: &SequenceSet, number: u32, last: u32) -> bool {
    let resolve = |n: &SeqOrUid| match n {
        SeqOrUid::Value(n) => n.get(),
        SeqOrUid::Asterisk => last,
    };
    set.0.as_ref().iter().any(|range| match range {
        Sequence::Single(n) => resolve(n) == number,
        Sequence::Range(a, b) => {
            let a = resolve(a);
            let b = resolve(b);
            (a.min(b)..=a.max(b)).contains(&number)
        }
    })
}
pub fn read_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>, limit: usize) -> io::Result<()> {
    let start = bytes.len();
    let n = reader
        .take(limit.saturating_sub(start) as u64 + 1)
        .read_until(b'\n', bytes)?;
    if n == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if bytes.len() > limit || !bytes.ends_with(b"\r\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

/// Frame RFC 7888 literals before parsing, including for unknown commands.
pub fn read_command_line<R: Read + io::Write>(
    input: &mut io::BufReader<R>,
    bytes: &mut Vec<u8>,
    limit: usize,
) -> io::Result<()> {
    loop {
        let start = bytes.len();
        read_line(input, bytes, limit)?;
        let Some(prefix) = bytes[start..].strip_suffix(b"+}\r\n") else {
            return Ok(());
        };
        let Some(open) = prefix.iter().rposition(|b| *b == b'{') else {
            return Ok(());
        };
        let digits = &prefix[open + 1..];
        if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
            return Ok(());
        }
        let length = digits.iter().fold(0usize, |n, b| {
            n.saturating_mul(10).saturating_add(usize::from(b - b'0'))
        });
        if length > 4096 || length + 2 > limit.saturating_sub(bytes.len()) {
            input
                .get_mut()
                .write_all(b"* BYE [TOOBIG] Literal exceeds limit\r\n")?;
            input.get_mut().flush()?;
            return Err(io::ErrorKind::InvalidData.into());
        }
        let offset = bytes.len();
        bytes.resize(offset + length, 0);
        input.read_exact(&mut bytes[offset..])?;
    }
}

/// Validate the trailing command CRLF before allowing Mail Core to commit an APPEND.
pub struct Literal<'a, R> {
    pub input: &'a mut R,
    pub remaining: u64,
    pub finished: bool,
}
impl<R: Read> Read for Literal<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.finished {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut end = [0; 2];
            self.input.read_exact(&mut end)?;
            if end != *b"\r\n" {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.finished = true;
            return Ok(0);
        }
        let limit = (out.len() as u64).min(self.remaining) as usize;
        let n = self.input.read(&mut out[..limit])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.remaining -= n as u64;
        Ok(n)
    }
}

pub fn nstring(value: Option<&str>) -> String {
    let Some(s) = value.filter(|s| !s.contains('\0')) else {
        return "NIL".into();
    };
    if s.bytes().all(|b| (32..127).contains(&b)) {
        quote_ascii(s)
    } else {
        format!("{{{}}}\r\n{s}", s.len())
    }
}
