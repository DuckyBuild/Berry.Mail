//! UIDPLUS response codes and the UID EXPUNGE extension to imap-codec 1.x.
use super::{Failure, Result};
use imap_codec::imap_types::sequence::SequenceSet;
use rmail_core::UidMapping;
use std::fmt::Write;

/// imap-codec provides tag and sequence-set validation but lacks this command variant.
pub fn expunge_command(command: &str) -> Option<Result<SequenceSet>> {
    let mut words = command.splitn(3, ' ');
    if !words.next()?.eq_ignore_ascii_case("UID") || !words.next()?.eq_ignore_ascii_case("EXPUNGE")
    {
        return None;
    }
    let set = words.next().ok_or(Failure::Bad).and_then(|value| {
        if value
            .bytes()
            .any(|b| !matches!(b, b'0'..=b'9' | b',' | b':' | b'*'))
        {
            return Err(Failure::Bad);
        }
        SequenceSet::try_from(value).map_err(|_| Failure::Bad)
    });
    Some(set)
}

pub fn appended(validity: u32, uid: u32) -> String {
    format!("[APPENDUID {validity} {uid}] Appended")
}

pub fn copied(validity: u32, mapping: &[UidMapping]) -> String {
    fn ranges(values: impl Iterator<Item = u32>) -> String {
        let mut values = values.peekable();
        let mut result = String::new();
        while let Some(start) = values.next() {
            let mut end = start;
            while let Some(next) = values.next_if(|&n| end.checked_add(1) == Some(n)) {
                end = next;
            }
            if !result.is_empty() {
                result.push(',');
            }
            write!(result, "{start}").unwrap();
            if end != start {
                write!(result, ":{end}").unwrap();
            }
        }
        result
    }
    let source = ranges(mapping.iter().map(|row| row.source));
    let destination = ranges(mapping.iter().map(|row| row.destination));
    format!("[COPYUID {validity} {source} {destination}]")
}
