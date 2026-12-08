//! Bounded MIME range scanning and transfer decoding for mailbox adapters.
mod sections;
pub(crate) use sections::visit_sections;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    ops::Range,
};
pub const MAX_DEPTH: usize = 24;
pub const HEADER_BUDGET: usize = 2 * 1024 * 1024;
pub const MAX_PARTS: usize = 1024;
#[derive(Debug, thiserror::Error)]
pub enum MimeError {
    #[error("MIME I/O error")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Invalid(&'static str),
}
impl From<MimeError> for crate::Error {
    fn from(err: MimeError) -> Self {
        match err {
            MimeError::Invalid(_) => Self::Invalid,
            MimeError::Io(_) => Self::Storage,
        }
    }
}
type Result<T> = std::result::Result<T, MimeError>;
// MIME delimiters own the preceding CRLF. Keep only enough of each line to
// recognize a delimiter, even when the entire attachment is a single line.
pub fn scan(
    file: &mut File,
    body: Range<u64>,
    boundary: Option<&str>,
) -> Result<(usize, Vec<Range<u64>>)> {
    let marker = boundary.map(|s| format!("--{s}").into_bytes());
    let mut reader = BufReader::new(file.take(body.end - body.start));
    let mut pos = body.start;
    let mut lines = 0;
    let mut parts = Vec::new();
    let mut start = None;
    let mut previous_eol = 0;
    let mut prefix = Vec::with_capacity(76);
    while pos < body.end {
        let line = pos;
        prefix.clear();
        let mut significant = 0;
        let mut previous = 0;
        let mut eol = 0;
        loop {
            let buf = reader.fill_buf()?;
            if buf.is_empty() {
                break;
            }
            let newline = buf.iter().position(|&b| b == b'\n');
            let n = newline.map_or(buf.len(), |i| i + 1);
            let chunk = &buf[..n];
            if marker.is_some() {
                prefix.extend_from_slice(&chunk[..(76 - prefix.len()).min(n)]);
                if let Some(last) = chunk
                    .iter()
                    .rposition(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
                {
                    significant = pos - line + last as u64 + 1;
                }
            }
            if let Some(i) = newline {
                eol = if (if i > 0 { chunk[i - 1] } else { previous }) == b'\r' {
                    2
                } else {
                    1
                };
                lines += 1;
            }
            previous = chunk[n - 1];
            pos += n as u64;
            reader.consume(n);
            if newline.is_some() {
                break;
            }
        }
        if pos == line {
            return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof).into());
        }
        if let Some(marker) = &marker
            && significant <= prefix.len() as u64
        {
            let data = &prefix[..significant as usize];
            if let Some(tail) = data.strip_prefix(marker.as_slice())
                && (tail.is_empty() || tail == b"--")
            {
                if let Some(begin) = start.take() {
                    if parts.len() == MAX_PARTS {
                        return Err(MimeError::Invalid("MIME part limit exceeded"));
                    }
                    parts.push(begin..line.saturating_sub(previous_eol).max(begin));
                }
                if !tail.is_empty() {
                    return Ok((lines, parts));
                }
                start = Some(pos);
            }
        }
        previous_eol = eol;
    }
    if let Some(begin) = start {
        parts.push(begin..body.end);
    }
    Ok((lines, parts))
}

pub fn decode(
    source: impl Read,
    encoding: &str,
    emit: &mut impl FnMut(&[u8], bool) -> io::Result<()>,
) -> Result<()> {
    let mut input = BufReader::new(source);
    let mut output = Vec::new();
    match encoding {
        "BASE64" => {
            let mut decoder = encodify::base64::STANDARD.decoder();
            loop {
                let chunk = input.fill_buf()?;
                if chunk.is_empty() {
                    break;
                }
                let mut rest = chunk;
                while !rest.is_empty() {
                    let used = decoder.decode_symbols(rest, &mut output);
                    rest = &rest[used..];
                    if let Some((&byte, tail)) = rest.split_first() {
                        if byte == b'=' {
                            decoder.pad(&mut output);
                        }
                        rest = tail;
                    }
                }
                emit(&output, false)?;
                output.clear();
                let n = chunk.len();
                input.consume(n);
            }
            decoder.finish(&mut output);
        }
        "QUOTED-PRINTABLE" => {
            let mut line = Vec::new();
            loop {
                line.clear();
                if (&mut input).take(65537).read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                if line.len() > 65536 {
                    return Err(MimeError::Invalid("Quoted-printable line exceeds limit"));
                }
                encodify::qp::BODY
                    .decode_append(&line, &mut output)
                    .map_err(|_| MimeError::Invalid("Invalid quoted-printable body"))?;
                emit(&output, false)?;
                output.clear();
            }
        }
        "7BIT" | "8BIT" | "BINARY" => loop {
            let bytes = input.fill_buf()?;
            if bytes.is_empty() {
                break;
            }
            emit(bytes, false)?;
            let n = bytes.len();
            input.consume(n);
        },
        _ => return Err(MimeError::Invalid("Unsupported text transfer encoding")),
    }
    emit(&output, true)?;
    Ok(())
}
