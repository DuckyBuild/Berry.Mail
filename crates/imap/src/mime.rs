//! Index MIME byte ranges without buffering attachment payloads.
use super::{Failure, Result, envelope, headers, wire::nstring};
use mail_parser::{ContentType, HeaderName, MessageParser, MimeHeaders};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    ops::Range,
};

use rmail_core::mime::{HEADER_BUDGET, MAX_DEPTH, MAX_PARTS, scan};

pub struct Entity {
    pub header: Range<u64>,
    pub body: Range<u64>,
    pub(super) kind: String,
    subtype: String,
    params: String,
    pub(super) encoding: String,
    pub(super) charset: Option<String>,
    id: String,
    description: String,
    disposition: String,
    md5: String,
    language: String,
    location: String,
    lines: usize,
    pub(super) children: Vec<Entity>,
    pub embedded: Option<Box<Entity>>,
    envelope: Option<String>,
    pub nested_headers: Vec<u8>,
}

fn params(ty: Option<&ContentType<'_>>) -> String {
    let values: Vec<_> = ty
        .and_then(ContentType::attributes)
        .unwrap_or_default()
        .iter()
        .map(|a| {
            format!(
                "{} {}",
                nstring(Some(&a.name.to_ascii_uppercase())),
                nstring(Some(&a.value))
            )
        })
        .collect();
    if values.is_empty() {
        "NIL".into()
    } else {
        format!("({})", values.join(" "))
    }
}

struct Budget {
    parts: usize,
    headers: usize,
}

impl Entity {
    pub fn index(file: &mut File, size: u64) -> Result<Self> {
        Self::parse(
            file,
            0..size,
            0,
            &mut Budget {
                parts: 0,
                headers: 0,
            },
            false,
            false,
        )
    }
    fn parse(
        file: &mut File,
        range: Range<u64>,
        depth: usize,
        budget: &mut Budget,
        digest: bool,
        encapsulated: bool,
    ) -> Result<Self> {
        budget.parts += 1;
        if depth > MAX_DEPTH || budget.parts > MAX_PARTS {
            return Err(Failure::No("MIME nesting or part limit exceeded"));
        }
        file.seek(SeekFrom::Start(range.start))?;
        let raw = headers::read(file.take(range.end - range.start))?;
        budget.headers += raw.len();
        if budget.headers > HEADER_BUDGET {
            return Err(Failure::No("MIME header budget exceeded"));
        }
        let parsed = MessageParser::default().parse_headers(&raw);
        let ty = parsed.as_ref().and_then(MimeHeaders::content_type);
        let (default_type, default_subtype) = if digest {
            ("MESSAGE", "RFC822")
        } else {
            ("TEXT", "PLAIN")
        };
        let kind = ty
            .map_or(default_type, ContentType::ctype)
            .to_ascii_uppercase();
        let subtype = ty
            .and_then(ContentType::subtype)
            .unwrap_or(default_subtype)
            .to_ascii_uppercase();
        let body = range.start + raw.len() as u64..range.end;
        let boundary = ty
            .and_then(|c| c.attribute("boundary"))
            .filter(|b| !b.is_empty() && b.len() <= 70);
        let multipart = kind == "MULTIPART";
        let nested = kind == "MESSAGE" && subtype == "RFC822";
        let encoding = parsed
            .as_ref()
            .and_then(MimeHeaders::content_transfer_encoding)
            .unwrap_or("7BIT")
            .to_ascii_uppercase();
        if nested && !matches!(encoding.as_str(), "7BIT" | "8BIT" | "BINARY") {
            return Err(Failure::No("Encoded embedded message unavailable"));
        }
        file.seek(SeekFrom::Start(body.start))?;
        let (lines, ranges) = if multipart || nested || kind == "TEXT" {
            scan(file, body.clone(), if multipart { boundary } else { None })?
        } else {
            (0, Vec::new())
        };
        let disposition = parsed.as_ref().and_then(MimeHeaders::content_disposition);
        let field = |name| {
            parsed
                .as_ref()
                .and_then(|m| m.header_raw(name))
                .map(str::trim)
        };
        let languages: Vec<_> = field(HeaderName::ContentLanguage)
            .into_iter()
            .flat_map(|v| v.split(','))
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| nstring(Some(l)))
            .collect();
        let mut entity = Self {
            header: range.start..body.start,
            body: body.clone(),
            kind,
            subtype,
            params: if ty.is_none() && !digest {
                r#"("CHARSET" "US-ASCII")"#.into()
            } else {
                params(ty)
            },
            encoding,
            charset: ty.and_then(|t| t.attribute("charset")).map(str::to_owned),
            lines,
            id: nstring(
                parsed
                    .as_ref()
                    .and_then(|m| m.header_raw(HeaderName::ContentId))
                    .map(str::trim),
            ),
            md5: nstring(field(HeaderName::ContentMd5)),
            location: nstring(field(HeaderName::ContentLocation)),
            language: match &languages[..] {
                [] => "NIL".into(),
                [one] => one.clone(),
                many => format!("({})", many.join(" ")),
            },
            description: nstring(parsed.as_ref().and_then(MimeHeaders::content_description)),
            disposition: disposition.map_or_else(
                || "NIL".into(),
                |d| {
                    format!(
                        "({} {})",
                        nstring(Some(&d.ctype().to_ascii_uppercase())),
                        params(Some(d))
                    )
                },
            ),
            children: Vec::new(),
            embedded: None,
            envelope: encapsulated.then(|| envelope::encode(&raw)),
            nested_headers: if encapsulated { raw } else { Vec::new() },
        };
        if multipart {
            if ranges.is_empty() {
                return Err(Failure::No("Invalid multipart boundary"));
            }
            for range in ranges {
                entity.children.push(Self::parse(
                    file,
                    range,
                    depth + 1,
                    budget,
                    entity.subtype == "DIGEST",
                    false,
                )?);
            }
        } else if nested {
            entity.embedded = Some(Box::new(Self::parse(
                file,
                body,
                depth + 1,
                budget,
                false,
                true,
            )?));
        }
        Ok(entity)
    }

    pub fn section(&self, path: &[u32]) -> Option<&Self> {
        let (&first, rest) = path.split_first()?;
        let mut current = if self.children.is_empty() {
            (first == 1).then_some(self)?
        } else {
            self.children.get(first.checked_sub(1)? as usize)?
        };
        for &number in rest {
            if let Some(inside) = &current.embedded {
                current = if inside.children.is_empty() {
                    (number == 1).then_some(inside)?
                } else {
                    inside.children.get(number.checked_sub(1)? as usize)?
                };
            } else {
                current = current.children.get(number.checked_sub(1)? as usize)?;
            }
        }
        Some(current)
    }

    pub fn structure(&self, extended: bool) -> String {
        let kind = nstring(Some(&self.kind));
        let subtype = nstring(Some(&self.subtype));
        let mut fields = if self.children.is_empty() {
            let mut data = format!(
                "{kind} {subtype} {} {} {} {} {}",
                self.params,
                self.id,
                self.description,
                nstring(Some(&self.encoding)),
                self.body.end - self.body.start
            );
            if self.kind == "TEXT" {
                data.push_str(&format!(" {}", self.lines));
            }
            if let Some(inside) = &self.embedded {
                data.push_str(&format!(
                    " {} {} {}",
                    inside.envelope.as_deref().unwrap(),
                    inside.structure(extended),
                    self.lines
                ));
            }
            if extended {
                data.push(' ');
                data.push_str(&self.md5);
            }
            data
        } else {
            let children: String = self
                .children
                .iter()
                .map(|c| c.structure(extended))
                .collect();
            let mut data = format!("{children} {subtype}");
            if extended {
                data.push(' ');
                data.push_str(&self.params);
            }
            data
        };
        if extended {
            fields.push(' ');
            fields.push_str(&self.disposition);
            fields.push(' ');
            fields.push_str(&self.language);
            fields.push(' ');
            fields.push_str(&self.location);
        }
        format!("({fields})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imap_codec::{ResponseCodec, decode::Decoder};
    use std::io::Write;

    fn index(raw: &[u8]) -> Result<Entity> {
        let mut file = tempfile::tempfile()?;
        file.write_all(raw)?;
        Entity::index(&mut file, raw.len() as u64)
    }

    #[test]
    fn structure_is_a_decodable_fetch_response() {
        let raw = b"Content-Type: multipart/digest; boundary=x\r\n\r\n--x\r\n\r\nSubject: nested\r\nContent-Language: en, fr\r\nContent-Location: home\r\n\r\ntext\r\n--x--\r\n";
        let tree = index(raw).unwrap();
        for (name, extended) in [("BODY", false), ("BODYSTRUCTURE", true)] {
            let response = format!("* 1 FETCH ({name} {})\r\n", tree.structure(extended));
            assert!(response.contains("\"MESSAGE\" \"RFC822\""));
            assert_eq!(response.contains("(\"en\" \"fr\") \"home\""), extended);
            assert!(
                matches!(
                    ResponseCodec::default().decode(response.as_bytes()),
                    Ok(([], _))
                ),
                "{response}"
            );
        }
    }

    #[test]
    fn indexing_limits_bound_nested_and_wide_messages() {
        let mut deep = b"Content-Type: message/rfc822\r\n\r\n".repeat(MAX_DEPTH + 1);
        deep.extend_from_slice(b"Subject: end\r\n\r\nbody");
        assert!(matches!(index(&deep), Err(Failure::No(_))));
        let mut wide = b"Content-Type: multipart/mixed; boundary=x\r\n\r\n".to_vec();
        wide.extend(b"--x\r\n\r\ny\r\n".repeat(MAX_PARTS + 2));
        wide.extend_from_slice(b"--x--\r\n");
        assert!(matches!(index(&wide), Err(Failure::No(_))));
    }
}
