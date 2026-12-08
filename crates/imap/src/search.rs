use super::{
    Failure, Result,
    body_search::{Hits, Terms},
    wire,
};
use imap_codec::imap_types::{core::AString, search::SearchKey};
use mail_parser::{HeaderForm, Message};
use rmail_core::Entry;

/// The default SEARCH charset in IMAP4rev1 is US-ASCII.
pub fn ascii_charset(name: Option<&str>) -> bool {
    let name = name.unwrap_or("US-ASCII");
    ["US-ASCII", "ASCII", "ANSI_X3.4-1968", "iso-ir-6", "csASCII"]
        .iter()
        .any(|alias| name.eq_ignore_ascii_case(alias))
}

/// Convert query strings once per command, before matching any messages.
pub fn decoded_criteria<'q, 'a>(
    criteria: &'q SearchKey<'a>,
    charset: Option<&str>,
) -> Result<std::borrow::Cow<'q, SearchKey<'a>>> {
    use encoding_rs::{
        BIG5, EUC_JP, EUC_KR, Encoding, GB18030, GBK, ISO_2022_JP, SHIFT_JIS, UTF_8, WINDOWS_1252,
    };
    let Some(name) = charset else {
        return Ok(std::borrow::Cow::Borrowed(criteria));
    };
    let encoding = Encoding::for_label(name.as_bytes());
    if encoding == Some(UTF_8) || ascii_charset(Some(name)) {
        return Ok(std::borrow::Cow::Borrowed(criteria));
    }
    let encoding = if ["ISO-8859-1", "latin1"]
        .iter()
        .any(|v| name.eq_ignore_ascii_case(v))
    {
        SearchEncoding::Latin1
    } else if ["windows-1252", "cp1252"]
        .iter()
        .any(|v| name.eq_ignore_ascii_case(v))
    {
        SearchEncoding::Codec(WINDOWS_1252)
    } else {
        let codec = encoding
            .filter(|enc| [EUC_KR, SHIFT_JIS, EUC_JP, ISO_2022_JP, GB18030, GBK, BIG5].contains(enc))
            .ok_or(Failure::No(
                "[BADCHARSET (US-ASCII UTF-8 ISO-8859-1 windows-1252 EUC-KR Shift_JIS EUC-JP ISO-2022-JP GB18030 GBK Big5)] Unsupported charset",
            ))?;
        SearchEncoding::Codec(codec)
    };
    Ok(std::borrow::Cow::Owned(transcode(
        criteria.clone(),
        encoding,
    )?))
}

#[derive(Clone, Copy)]
enum SearchEncoding {
    Latin1,
    Codec(&'static encoding_rs::Encoding),
}

fn transcode<'a>(key: SearchKey<'a>, encoding: SearchEncoding) -> Result<SearchKey<'a>> {
    use SearchKey::*;
    let decode = |value: AString<'a>| {
        let text = match encoding {
            SearchEncoding::Latin1 => encoding_rs::mem::decode_latin1(value.as_ref()),
            SearchEncoding::Codec(codec) => codec
                .decode_without_bom_handling_and_without_replacement(value.as_ref())
                .ok_or(Failure::Bad)?,
        };
        AString::try_from(text.into_owned()).map_err(|_| Failure::Bad)
    };
    Ok(match key {
        And(keys) => And(keys
            .into_iter()
            .map(|k| transcode(k, encoding))
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| Failure::Bad)?),
        Not(key) => Not(Box::new(transcode(*key, encoding)?)),
        Or(a, b) => Or(
            Box::new(transcode(*a, encoding)?),
            Box::new(transcode(*b, encoding)?),
        ),
        From(q) => From(decode(q)?),
        To(q) => To(decode(q)?),
        Cc(q) => Cc(decode(q)?),
        Bcc(q) => Bcc(decode(q)?),
        Subject(q) => Subject(decode(q)?),
        Header(name, q) => Header(name, decode(q)?),
        Body(q) => Body(decode(q)?),
        Text(q) => Text(decode(q)?),
        other => other,
    })
}

pub fn requires_headers<'a>(
    key: &'a SearchKey<'_>,
    terms: &mut Terms<'a>,
    count: usize,
) -> Result<bool> {
    use SearchKey::*;
    Ok(match key {
        And(keys) => {
            let mut needed = false;
            for k in keys.as_ref() {
                needed |= requires_headers(k, terms, count)?;
            }
            needed
        }
        Not(k) => requires_headers(k, terms, count)?,
        Or(a, b) => requires_headers(a, terms, count)? | requires_headers(b, terms, count)?,
        From(q) | To(q) | Cc(q) | Bcc(q) | Subject(q) | Header(_, q) => {
            std::str::from_utf8(q.as_ref()).map_err(|_| Failure::Bad)?;
            if let Header(name, _) = key
                && (!name
                    .as_ref()
                    .iter()
                    .all(|b| (33..=126).contains(b) && *b != b':')
                    || name.as_ref().is_empty())
            {
                return Err(Failure::Bad);
            }
            true
        }
        SequenceSet(set) => {
            wire::validate_sequence_numbers(set, count)?;
            false
        }
        SentOn(_) | SentBefore(_) | SentSince(_) => true,
        Body(q) | Text(q) => {
            terms.insert(q.as_ref())?;
            false
        }
        _ => false,
    })
}

fn contains(
    message: Option<&Message<'_>>,
    name: &str,
    query: &AString<'_>,
    address_field: bool,
) -> bool {
    let Some(message) = message else {
        return false;
    };
    let query = String::from_utf8_lossy(query.as_ref()).to_lowercase();
    let query = rmail_core::normalize_search_text(&query);
    let matches = |value: &str| {
        rmail_core::normalize_search_text(&value.to_lowercase()).contains(query.as_ref())
    };
    if address_field
        && message
            .header_values(name)
            .filter_map(|v| v.as_address())
            .any(|list| {
                list.iter().any(|addr| {
                    addr.name.as_deref().is_some_and(&matches)
                        || addr.address.as_deref().is_some_and(&matches)
                })
            })
    {
        return true;
    }
    message
        .header_as(name, HeaderForm::Text)
        .iter()
        .any(|value| query.is_empty() || value.as_text().is_some_and(&matches))
}

pub struct Content<'a> {
    pub headers: Option<&'a Message<'a>>,
    pub hits: Hits<'a>,
}

/// Without content, return None only when metadata cannot decide the result.
pub fn matches(
    key: &SearchKey<'_>,
    content: Option<&Content<'_>>,
    e: &Entry,
    seq: usize,
    count: usize,
    max_uid: u32,
    recent: bool,
) -> Option<bool> {
    use SearchKey::*;
    let evaluate = |key: &SearchKey<'_>| matches(key, content, e, seq, count, max_uid, recent);
    Some(match key {
        Body(q) => content?.hits.contains(q.as_ref(), true),
        Text(q) => content?.hits.contains(q.as_ref(), false),
        From(q) => contains(content?.headers, "From", q, true),
        To(q) => contains(content?.headers, "To", q, true),
        Cc(q) => contains(content?.headers, "Cc", q, true),
        Bcc(q) => contains(content?.headers, "Bcc", q, true),
        Subject(q) => contains(content?.headers, "Subject", q, false),
        Header(name, q) => contains(
            content?.headers,
            std::str::from_utf8(name.as_ref()).ok()?,
            q,
            false,
        ),
        SentBefore(d) | SentOn(d) | SentSince(d) => content?
            .headers
            .and_then(Message::date)
            .and_then(|h| {
                chrono::NaiveDate::from_ymd_opt(h.year.into(), h.month.into(), h.day.into())
            })
            .is_some_and(|date| match key {
                SentBefore(_) => date < *d.as_ref(),
                SentOn(_) => date == *d.as_ref(),
                _ => date >= *d.as_ref(),
            }),
        All | Unkeyword(_) => true,
        Old => !recent,
        New => recent && e.flags & 1 == 0,
        Recent => recent,
        Keyword(_) => false,
        Seen => e.flags & 1 != 0,
        Answered => e.flags & 2 != 0,
        Flagged => e.flags & 4 != 0,
        Deleted => e.flags & 8 != 0,
        Draft => e.flags & 16 != 0,
        Unseen => e.flags & 1 == 0,
        Unanswered => e.flags & 2 == 0,
        Unflagged => e.flags & 4 == 0,
        Undeleted => e.flags & 8 == 0,
        Undraft => e.flags & 16 == 0,
        Larger(n) => e.bytes > (*n as u64),
        Smaller(n) => e.bytes < (*n as u64),
        Before(d) | On(d) | Since(d) => wire::internal_date(e).is_some_and(|time| {
            let date = time.date_naive();
            match key {
                Before(_) => date < *d.as_ref(),
                On(_) => date == *d.as_ref(),
                _ => date >= *d.as_ref(),
            }
        }),
        Uid(set) => wire::includes(set, e.uid, max_uid),
        SequenceSet(set) => wire::includes(set, seq as u32, count as u32),
        And(keys) => {
            let mut result = Some(true);
            for key in keys.as_ref() {
                match evaluate(key) {
                    Some(false) => return Some(false),
                    None => result = None,
                    Some(true) => (),
                }
            }
            return result;
        }
        Not(key) => !evaluate(key)?,
        Or(a, b) => match evaluate(a) {
            Some(true) => true,
            Some(false) => evaluate(b)?,
            None => return evaluate(b).filter(|matched| *matched),
        },
    })
}
