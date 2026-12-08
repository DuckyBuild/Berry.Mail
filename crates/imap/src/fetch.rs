use super::{Failure, Result, wire};
use imap_codec::imap_types::fetch::{
    MacroOrMessageDataItemNames as Items, MessageDataItemName as Item, Section,
};
use rmail_core::Entry;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

enum Part {
    Whole,
    Header,
    Text,
    Fields(Vec<String>, bool),
    Numbered(Vec<u32>, SectionKind),
}
enum SectionKind {
    Body,
    Mime,
    Header,
    Text,
    Fields(Vec<String>, bool),
}
enum Attribute {
    Structure(bool),
    Envelope,
    Uid,
    Flags,
    Size,
    Date,
    Literal(String, Part, Option<(u32, u32)>),
}
pub struct Request {
    attributes: Vec<Attribute>,
    pub mark_seen: bool,
    flags: bool,
}
impl Request {
    pub fn new(items: &Items<'_>, uid: bool) -> Result<Self> {
        let expanded;
        let items = match items {
            Items::Macro(m) => {
                expanded = m.expand();
                &expanded
            }
            Items::MessageDataItemNames(items) => items,
        };
        let mut request = Self {
            attributes: vec![],
            mark_seen: false,
            flags: false,
        };
        for item in items {
            let attr = match item {
                Item::Body | Item::BodyStructure => {
                    Attribute::Structure(matches!(item, Item::BodyStructure))
                }
                Item::Envelope => Attribute::Envelope,
                Item::Uid => Attribute::Uid,
                Item::InternalDate => Attribute::Date,
                Item::Rfc822Size => Attribute::Size,
                Item::Flags => {
                    request.flags = true;
                    Attribute::Flags
                }
                Item::Rfc822 | Item::Rfc822Text | Item::Rfc822Header => {
                    let (label, part) = match item {
                        Item::Rfc822 => ("RFC822", Part::Whole),
                        Item::Rfc822Text => ("RFC822.TEXT", Part::Text),
                        _ => ("RFC822.HEADER", Part::Header),
                    };
                    request.mark_seen |= !matches!(item, Item::Rfc822Header);
                    Attribute::Literal(label.into(), part, None)
                }
                Item::BodyExt {
                    section,
                    partial,
                    peek,
                } => {
                    let (label, part) = match section {
                        None => (String::new(), Part::Whole),
                        Some(Section::Header(None)) => ("HEADER".into(), Part::Header),
                        Some(Section::Text(None)) => ("TEXT".into(), Part::Text),
                        Some(
                            Section::HeaderFields(path, names)
                            | Section::HeaderFieldsNot(path, names),
                        ) => {
                            let exclude = matches!(section, Some(Section::HeaderFieldsNot(..)));
                            let names = names
                                .as_ref()
                                .iter()
                                .map(|n| {
                                    let s = std::str::from_utf8(n.as_ref())
                                        .map_err(|_| Failure::Bad)?;
                                    if s.is_empty()
                                        || !s.bytes().all(|b| b.is_ascii_graphic() && b != b':')
                                    {
                                        return Err(Failure::Bad);
                                    }
                                    Ok(s.to_ascii_uppercase())
                                })
                                .collect::<Result<Vec<_>>>()?;
                            let label = format!(
                                "HEADER.FIELDS{} ({})",
                                if exclude { ".NOT" } else { "" },
                                names
                                    .iter()
                                    .map(|name| {
                                        if imap_codec::imap_types::core::Atom::try_from(
                                            name.as_str(),
                                        )
                                        .is_ok()
                                        {
                                            name.clone()
                                        } else {
                                            wire::quote_ascii(name)
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" ")
                            );
                            if let Some(path) = path {
                                numbered(path, &label, SectionKind::Fields(names, exclude))
                            } else {
                                (label, Part::Fields(names, exclude))
                            }
                        }
                        Some(Section::Part(path)) => numbered(path, "", SectionKind::Body),
                        Some(Section::Mime(path)) => numbered(path, "MIME", SectionKind::Mime),
                        Some(Section::Text(Some(path))) => {
                            numbered(path, "TEXT", SectionKind::Text)
                        }
                        Some(Section::Header(Some(path))) => {
                            numbered(path, "HEADER", SectionKind::Header)
                        }
                    };
                    request.mark_seen |= !*peek;
                    Attribute::Literal(
                        format!("BODY[{label}]"),
                        part,
                        partial.map(|(start, n)| (start, n.get())),
                    )
                }
            };
            request.attributes.push(attr);
        }
        if uid
            && !request
                .attributes
                .iter()
                .any(|a| matches!(a, Attribute::Uid))
        {
            request.attributes.push(Attribute::Uid);
        }
        Ok(request)
    }
    pub fn write(
        &self,
        out: &mut dyn Write,
        seq: usize,
        entry: &Entry,
        recent: bool,
        flags_changed: bool,
        open: impl Fn() -> rmail_core::Result<File>,
    ) -> Result<()> {
        // Resolve resources and header bounds before starting an untagged response.
        let mut source = if self.attributes.iter().any(|a| {
            matches!(
                a,
                Attribute::Literal(..) | Attribute::Envelope | Attribute::Structure(_)
            )
        }) {
            Some(open()?)
        } else {
            None
        };
        let headers = if self.attributes.iter().any(|a| {
            matches!(
                a,
                Attribute::Envelope
                    | Attribute::Literal(_, Part::Header | Part::Text | Part::Fields(..), _)
            )
        }) {
            super::headers::read(source.as_mut().unwrap())?
        } else {
            Vec::new()
        };
        let indexed = if self.attributes.iter().any(|a| {
            matches!(
                a,
                Attribute::Structure(_) | Attribute::Literal(_, Part::Numbered(..), _)
            )
        }) {
            Some(super::mime::Entity::index(
                source.as_mut().unwrap(),
                entry.bytes,
            )?)
        } else {
            None
        };
        let envelope = self
            .attributes
            .iter()
            .any(|a| matches!(a, Attribute::Envelope))
            .then(|| super::envelope::encode(&headers));
        let date = wire::internal_date(entry).ok_or(Failure::Bad)?;
        write!(out, "* {seq} FETCH (")?;
        let updated_flags = (flags_changed && !self.flags).then_some(Attribute::Flags);
        for (i, attr) in updated_flags.iter().chain(&self.attributes).enumerate() {
            if i > 0 {
                out.write_all(b" ")?;
            }
            match attr {
                Attribute::Structure(extended) => write!(
                    out,
                    "{} {}",
                    if *extended { "BODYSTRUCTURE" } else { "BODY" },
                    indexed.as_ref().unwrap().structure(*extended)
                )?,
                Attribute::Envelope => write!(out, "ENVELOPE {}", envelope.as_ref().unwrap())?,
                Attribute::Flags => write!(out, "FLAGS ({})", wire::flags(entry.flags, recent))?,
                Attribute::Uid => write!(out, "UID {}", entry.uid)?,
                Attribute::Size => write!(out, "RFC822.SIZE {}", entry.bytes)?,
                Attribute::Date => write!(
                    out,
                    "INTERNALDATE \"{}\"",
                    date.format("%d-%b-%Y %H:%M:%S %z")
                )?,
                Attribute::Literal(label, part, partial) => {
                    let mut selected = None;
                    let range = match part {
                        Part::Whole => 0..entry.bytes,
                        Part::Header => 0..headers.len() as u64,
                        Part::Text => headers.len() as u64..entry.bytes,
                        Part::Fields(names, exclude) => {
                            let bytes = filter_headers(&headers, names, *exclude);
                            let len = bytes.len();
                            selected = Some(bytes);
                            0..len as u64
                        }
                        Part::Numbered(path, kind) => {
                            let node = indexed.as_ref().unwrap().section(path);
                            let range = node.and_then(|n| match kind {
                                SectionKind::Body => Some(n.body.clone()),
                                SectionKind::Mime => Some(n.header.clone()),
                                SectionKind::Header => {
                                    n.embedded.as_ref().map(|m| m.header.clone())
                                }
                                SectionKind::Text => n.embedded.as_ref().map(|m| m.body.clone()),
                                SectionKind::Fields(names, exclude) => {
                                    n.embedded.as_ref().map(|m| {
                                        let bytes =
                                            filter_headers(&m.nested_headers, names, *exclude);
                                        let len = bytes.len();
                                        selected = Some(bytes);
                                        0..len as u64
                                    })
                                }
                            });
                            let Some(range) = range else {
                                write!(out, "{label}")?;
                                if let Some((origin, _)) = partial {
                                    write!(out, "<{origin}>")?;
                                }
                                out.write_all(b" NIL")?;
                                continue;
                            };
                            range
                        }
                    };
                    let offset = range.start;
                    let total = range.end - offset;
                    let (start, count) = partial
                        .map(|(s, n)| (u64::from(s).min(total), u64::from(n)))
                        .unwrap_or((0, total));
                    let len = count.min(total - start);
                    write!(out, "{label}")?;
                    if let Some((origin, _)) = partial {
                        write!(out, "<{origin}>")?;
                    }
                    write!(out, " {{{len}}}\r\n")?;
                    if let Some(bytes) = selected {
                        out.write_all(&bytes[start as usize..(start + len) as usize])?;
                    } else {
                        let f = source.as_mut().unwrap();
                        f.seek(SeekFrom::Start(offset + start))?;
                        if io::copy(&mut f.take(len), out)? != len {
                            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                        }
                    }
                }
            }
        }
        out.write_all(b")\r\n")?;
        Ok(())
    }
}
fn filter_headers(raw: &[u8], names: &[String], exclude: bool) -> Vec<u8> {
    let mut result = Vec::new();
    let mut keep = false;
    for line in raw.split_inclusive(|b| *b == b'\n') {
        if line == b"\r\n" || line == b"\n" {
            break;
        }
        if !line.starts_with(b" ") && !line.starts_with(b"\t") {
            keep = line.iter().position(|b| *b == b':').is_some_and(|i| {
                names
                    .iter()
                    .any(|name| line[..i].eq_ignore_ascii_case(name.as_bytes()))
            }) != exclude;
        }
        if keep {
            result.extend_from_slice(line);
        }
    }
    result.extend_from_slice(b"\r\n");
    result
}

fn numbered(
    path: &imap_codec::imap_types::fetch::Part,
    suffix: &str,
    kind: SectionKind,
) -> (String, Part) {
    let numbers: Vec<_> = path.0.as_ref().iter().map(|n| n.get()).collect();
    let mut label = numbers
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".");
    if !suffix.is_empty() {
        label.push('.');
        label.push_str(suffix);
    }
    (label, Part::Numbered(numbers, kind))
}
