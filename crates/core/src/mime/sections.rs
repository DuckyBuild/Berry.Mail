use super::{HEADER_BUDGET, MAX_DEPTH, MAX_PARTS, scan};
use crate::{Error, Result, read_header_block};
use mail_parser::{MessageParser, MimeHeaders};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

pub(crate) struct MimeSection<'a> {
    pub headers: &'a [u8],
    pub message: &'a mail_parser::Message<'a>,
    pub root: bool,
    pub attachment: bool,
    pub body: Range<u64>,
}

pub(crate) fn visit_sections(
    file: &mut File,
    mut visit: impl FnMut(&mut File, MimeSection<'_>) -> Result<()>,
) -> Result<()> {
    let len = file.metadata().map_err(|_| Error::Storage)?.len();
    let mut pending = vec![(0..len, 0)];
    let mut count = 0;
    let mut headers = 0;
    while let Some((range, depth)) = pending.pop() {
        count += 1;
        if depth > MAX_DEPTH || count > MAX_PARTS {
            return Err(Error::Size);
        }
        file.seek(SeekFrom::Start(range.start))
            .map_err(|_| Error::Storage)?;
        let raw = read_header_block(file.take(range.end - range.start))
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Size)?;
        headers += raw.len();
        if headers > HEADER_BUDGET {
            return Err(Error::Size);
        }
        let Some(message) = MessageParser::default().parse_headers(&raw) else {
            continue;
        };
        let body = range.start + raw.len() as u64..range.end;
        let attachment = message.attachment_name().is_some()
            || message
                .content_disposition()
                .is_some_and(|d| d.ctype().eq_ignore_ascii_case("attachment"))
            || message.is_content_type("message", "rfc822")
            || message.content_type().is_some_and(|ty| {
                ["application", "image", "audio", "video", "font", "model"]
                    .iter()
                    .any(|kind| ty.ctype().eq_ignore_ascii_case(kind))
            });
        visit(
            file,
            MimeSection {
                headers: &raw,
                message: &message,
                root: depth == 0,
                attachment,
                body: body.clone(),
            },
        )?;
        if attachment {
            continue;
        }
        if let Some(ty) = message
            .content_type()
            .filter(|ty| ty.ctype().eq_ignore_ascii_case("multipart"))
        {
            let boundary = ty
                .attribute("boundary")
                .filter(|s| !s.is_empty() && s.len() <= 70)
                .ok_or(Error::Invalid)?;
            file.seek(SeekFrom::Start(body.start))
                .map_err(|_| Error::Storage)?;
            let (_, children) = scan(file, body, Some(boundary))?;
            if children.len() + pending.len() + count > MAX_PARTS {
                return Err(Error::Size);
            }
            pending.extend(children.into_iter().rev().map(|r| (r, depth + 1)));
        }
    }
    Ok(())
}
