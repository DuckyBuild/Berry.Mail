use super::{Error, Id, MailCore, Result, SessionToken, Store, mime};
use mail_parser::MimeHeaders;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
};

#[derive(serde::Serialize)]
pub struct Attachment {
    pub id: usize,
    pub name: String,
    #[serde(skip)]
    body: Range<u64>,
    #[serde(skip)]
    encoding: String,
}

pub(super) fn filename(raw: Option<&str>) -> String {
    let leaf = raw.unwrap_or("").rsplit(['/', '\\']).next().unwrap_or("");
    let normalized = crate::normalize_search_text(leaf);
    let name: String = normalized
        .trim_matches([' ', '.'])
        .chars()
        .filter(|c| {
            c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ' | '\u{3099}' | '\u{309a}')
        })
        .collect();
    let name = name.trim_matches([' ', '.']);
    if name.is_empty() {
        return "attachment.bin".into();
    }

    let bounded = bounded_filename(name);
    let stem = bounded
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    let port = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"));
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || port.is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        return bounded_filename(&format!("_{bounded}"));
    }
    bounded
}

fn bounded_filename(name: &str) -> String {
    const MAX_CHARS: usize = 120;
    let max_bytes = super::drafts::MAX_ATTACHMENT_NAME_BYTES;
    if name.len() <= max_bytes && name.chars().count() <= MAX_CHARS {
        return name.to_owned();
    }
    let (stem, suffix) = name.rfind('.').map_or((name, ""), |dot| name.split_at(dot));
    let suffix_chars = suffix.chars().count();
    let (stem, suffix, char_budget) = if suffix_chars < MAX_CHARS
        && stem
            .chars()
            .next()
            .is_some_and(|c| c.len_utf8() + suffix.len() <= max_bytes)
    {
        (stem, suffix, MAX_CHARS - suffix_chars)
    } else {
        (name, "", MAX_CHARS)
    };
    let prefix: String = stem
        .char_indices()
        .take(char_budget)
        .take_while(|(offset, c)| offset + c.len_utf8() <= max_bytes - suffix.len())
        .map(|(_, c)| c)
        .collect();
    format!("{}{suffix}", prefix.trim_end_matches([' ', '.']))
}

fn index(file: &mut File) -> Result<Vec<Attachment>> {
    let mut parts = Vec::new();
    mime::visit_sections(file, |_, section| {
        if section.attachment {
            parts.push(Attachment {
                id: parts.len() + 1,
                name: filename(section.message.attachment_name()),
                body: section.body,
                encoding: section
                    .message
                    .content_transfer_encoding()
                    .unwrap_or("7bit")
                    .to_ascii_uppercase(),
            });
        }
        Ok(())
    })?;
    Ok(parts)
}

impl<S: Store> MailCore<S> {
    pub fn attachments(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
    ) -> Result<Vec<Attachment>> {
        index(&mut self.open(session, folder, uid)?)
    }
    fn open_attachment_part(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
        id: usize,
    ) -> Result<(Attachment, File)> {
        let mut original = self.open(session, folder, uid)?;
        let part = index(&mut original)?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or(Error::Missing)?;
        Ok((part, original))
    }

    /// A bounded reader positioned at the first decoded attachment byte.
    pub fn attachment_reader(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
        id: usize,
    ) -> Result<(String, std::io::Take<File>)> {
        let (part, mut original) = self.open_attachment_part(session, folder, uid, id)?;
        let reader = match part.encoding.as_str() {
            "7BIT" | "8BIT" | "BINARY" => {
                original
                    .seek(SeekFrom::Start(part.body.start))
                    .map_err(|_| Error::Storage)?;
                original.take(part.body.end - part.body.start)
            }
            _ => {
                let (file, size) = decoded_file(&mut original, &part, u64::MAX)?;
                file.take(size)
            }
        };
        Ok((part.name, reader))
    }

    pub fn download_attachment(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
        id: usize,
    ) -> Result<(String, File)> {
        let (part, mut original) = self.open_attachment_part(session, folder, uid, id)?;
        let (file, _) = decoded_file(&mut original, &part, u64::MAX)?;
        Ok((part.name, file))
    }
}

fn decoded_file(original: &mut File, part: &Attachment, limit: u64) -> Result<(File, u64)> {
    original
        .seek(SeekFrom::Start(part.body.start))
        .map_err(|_| Error::Storage)?;
    let mut decoded = tempfile::tempfile().map_err(|_| Error::Storage)?;
    let mut bytes = 0;
    let result = mime::decode(
        original.take(part.body.end - part.body.start),
        &part.encoding,
        &mut |chunk, _| {
            bytes += chunk.len() as u64;
            if bytes > limit {
                return Err(std::io::ErrorKind::FileTooLarge.into());
            }
            decoded.write_all(chunk)
        },
    );
    if bytes > limit {
        return Err(Error::Size);
    }
    result?;
    decoded.rewind().map_err(|_| Error::Storage)?;
    Ok((decoded, bytes))
}

pub(super) fn forward_files(mut original: File) -> Result<Vec<(String, File)>> {
    let parts = index(&mut original)?;
    if parts.len() > crate::MAX_DRAFT_FILES {
        return Err(Error::Size);
    }
    let mut remaining = crate::MAX_DRAFT_FILE_BYTES as u64;
    let mut files = Vec::new();
    for part in parts {
        let (file, size) = decoded_file(
            &mut original,
            &part,
            remaining.min(crate::MAX_ATTACHMENT_BYTES as u64),
        )?;
        remaining -= size;
        files.push((part.name, file));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachment_names_preserve_composed_letters_and_trim_after_filtering() {
        assert_eq!(filename(Some("../Cafe\u{301} 자료.pdf")), "Café 자료.pdf");
        assert_eq!(filename(Some("トゥㇷ゚.pdf")), "トゥㇷ゚.pdf");
        assert_eq!(filename(Some("あ゙.txt")), "あ゙.txt");
        assert_eq!(filename(Some("?#..safe.txt..#!")), "safe.txt");
        assert_eq!(filename(Some("?...!")), "attachment.bin");
    }

    #[test]
    fn attachment_names_can_be_saved_on_windows() {
        for name in [
            "CON",
            "nUl.txt",
            "AuX .log",
            "PRN.tar.gz",
            "LPT9",
            "COM¹.csv",
            "lpt².pdf",
            "COM³",
        ] {
            assert_eq!(filename(Some(name)), format!("_{name}"));
        }
        for name in ["CONtent.txt", "COM10.csv", "LPT0.pdf", "receipt.NUL"] {
            assert_eq!(filename(Some(name)), name);
        }
        let long = format!("NUL.{}", "a".repeat(116));
        let safe = filename(Some(&long));
        assert!(safe.starts_with('_'));
        assert!(safe.len() <= 120);
        // Keeping a long extension can shorten an ordinary stem to a device name.
        let long = format!("CONtent.{}", "a".repeat(116));
        assert!(filename(Some(&long)).starts_with('_'));
    }

    #[test]
    fn long_attachment_names_keep_the_extension_within_both_limits() {
        for (letter, keep) in [("a", 116), ("한", 78)] {
            let original = format!("{}.pdf", letter.repeat(150));
            assert_eq!(
                filename(Some(&original)),
                format!("{}.pdf", letter.repeat(keep))
            );
        }
        assert_eq!(filename(Some(&"한".repeat(100))), "한".repeat(80));
        assert_eq!(
            filename(Some(&format!("a.{}", "b".repeat(140)))),
            format!("a.{}", "b".repeat(118))
        );
    }
}
