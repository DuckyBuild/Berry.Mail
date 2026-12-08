//! IMAP ENVELOPE from the stored message's header block.
use mail_parser::{Addr, Address, HeaderName, MessageParser};

use super::wire::nstring;

fn mailbox(addr: &Addr<'_>) -> Option<String> {
    let (local, host) = addr.address.as_deref()?.rsplit_once('@')?;
    Some(format!(
        "({} NIL {} {})",
        nstring(addr.name.as_deref()),
        nstring(Some(local)),
        nstring(Some(host))
    ))
}

fn addresses(value: Option<&Address<'_>>) -> Option<String> {
    let mut items = String::new();
    let mut append = |list: &[Addr<'_>], name: Option<&str>| {
        if name.is_some() {
            items.push_str(&format!("(NIL NIL {} NIL)", nstring(name)));
        }
        for item in list.iter().filter_map(mailbox) {
            items.push_str(&item);
        }
        if name.is_some() {
            items.push_str("(NIL NIL NIL NIL)");
        }
    };
    match value? {
        Address::List(list) => append(list, None),
        Address::Group(groups) => {
            for group in groups {
                append(&group.addresses, group.name.as_deref());
            }
        }
    }
    (!items.is_empty()).then(|| format!("({items})"))
}

pub fn encode(headers: &[u8]) -> String {
    let Some(message) = MessageParser::default().parse_headers(headers) else {
        return "(NIL NIL NIL NIL NIL NIL NIL NIL NIL NIL)".into();
    };
    let field = |name| {
        let unfolded = message
            .header_raw(name)
            .map(|s| s.trim().replace("\r\n", "").replace('\n', ""));
        nstring(unfolded.as_deref())
    };
    let from = addresses(message.from()).unwrap_or_else(|| "NIL".into());
    let sender = addresses(message.sender());
    let reply = addresses(message.reply_to());
    format!(
        "({} {} {} {} {} {} {} {} {} {})",
        field(HeaderName::Date),
        field(HeaderName::Subject),
        from,
        sender.as_deref().unwrap_or(&from),
        reply.as_deref().unwrap_or(&from),
        addresses(message.to()).as_deref().unwrap_or("NIL"),
        addresses(message.cc()).as_deref().unwrap_or("NIL"),
        addresses(message.bcc()).as_deref().unwrap_or("NIL"),
        field(HeaderName::InReplyTo),
        field(HeaderName::MessageId)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_missing_fields_are_distinct() {
        assert_eq!(
            encode(b"Subject:\r\n\r\n"),
            "(NIL \"\" NIL NIL NIL NIL NIL NIL NIL NIL)"
        );
    }

    #[test]
    fn quoting_and_literal_lengths_preserve_framing() {
        assert_eq!(nstring(Some("a\"b\\c")), "\"a\\\"b\\\\c\"");
        assert_eq!(nstring(Some("안녕")), "{6}\r\n안녕");
        assert_eq!(nstring(Some("a\0b")), "NIL");
    }
}
