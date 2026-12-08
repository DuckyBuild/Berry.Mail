//! Inbound content inspection and scoped sender rules for local delivery.
use super::{
    DirectoryPage, Error, Id, MailCore, Result, SessionToken, Store, directory, manage,
    normalize_recipient, valid_hostname,
};
use mail_parser::{MessageParser, MimeHeaders};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// Bound decoding work independently of the SMTP message size and recipient count.
const INSPECTION_BYTES: u64 = 128 * 1024;

fn document_extension(name: &str) -> bool {
    let Some((_, suffix)) = name.rsplit_once('.') else {
        return false;
    };
    [
        "pdf", "doc", "docx", "xls", "xlsx", "jpg", "jpeg", "png", "txt", "csv",
    ]
    .iter()
    .any(|ext| suffix.eq_ignore_ascii_case(ext))
}

fn document_name(name: &str) -> bool {
    if document_extension(name) {
        return true;
    }
    let Some((stem, suffix)) = name.rsplit_once('.') else {
        return false;
    };
    ["exe", "scr", "com"]
        .iter()
        .any(|ext| suffix.eq_ignore_ascii_case(ext))
        && document_extension(stem.trim_end())
}

fn has_pe_header(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"MZ") {
        return false;
    }
    let Some(offset) = bytes.get(60..64) else {
        return false;
    };
    let offset = u32::from_le_bytes([offset[0], offset[1], offset[2], offset[3]]) as usize;
    offset >= 64
        && bytes
            .get(offset..)
            .is_some_and(|rest| rest.starts_with(b"PE\0\0"))
}

pub(super) fn content_score(source: impl Read) -> Result<u8> {
    let mut prefix = Vec::new();
    source
        .take(INSPECTION_BYTES)
        .read_to_end(&mut prefix)
        .map_err(|_| Error::Storage)?;
    let Some(message) = MessageParser::default().parse(&prefix) else {
        return Ok(0);
    };
    let disguised = message.parts.iter().any(|part| {
        part.attachment_name().is_some_and(document_name) && has_pe_header(part.contents())
    });
    let impersonating_link = message.html_body.iter().any(|id| {
        let part = &message.parts[*id as usize];
        matches!(&part.body, mail_parser::PartType::Html(html) if rmail_markdown::has_impersonating_link(html))
    });
    Ok(2 * u8::from(disguised) + u8::from(impersonating_link))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SenderRule {
    pub sender: String,
    pub spam: bool,
}

#[derive(Clone, Copy)]
pub enum RuleOwner {
    Server,
    Domain(Id),
    Account(Id),
}

pub enum RuleScope {
    Server,
    Domain(Id),
    Personal,
}

impl From<Id> for RuleScope {
    fn from(domain: Id) -> Self {
        Self::Domain(domain)
    }
}

impl From<Option<Id>> for RuleScope {
    fn from(domain: Option<Id>) -> Self {
        domain.map_or(Self::Personal, Self::Domain)
    }
}

fn rule_owner(db: &dyn super::Records, principal: Id, scope: RuleScope) -> Result<RuleOwner> {
    match scope {
        RuleScope::Server => {
            super::require(db.server_admin(principal)?)?;
            Ok(RuleOwner::Server)
        }
        RuleScope::Domain(domain) => {
            manage(db, principal, domain)?;
            db.domain_exists(domain)?;
            Ok(RuleOwner::Domain(domain))
        }
        RuleScope::Personal => Ok(RuleOwner::Account(db.owned_account(principal)?)),
    }
}

pub trait SpamRecords {
    fn content_threshold(&self) -> Result<u8>;
    fn set_content_threshold(&self, threshold: u8) -> Result<()>;

    fn threshold_override(&self, owner: RuleOwner) -> Result<Option<u8>>;
    fn update_threshold_override(&self, owner: RuleOwner, threshold: Option<u8>) -> Result<()>;
    fn sender_rules(&self, owner: RuleOwner, after: &str, limit: u16) -> Result<Vec<SenderRule>>;
    fn update_sender_rule(
        &self,
        owner: RuleOwner,
        sender: &str,
        spam: Option<bool>,
    ) -> Result<bool>;
    fn count_spam_delivery(&self, inbox: Id) -> Result<()>;
    fn filter_inbox(
        &self,
        inbox: Id,
        sender: &str,
        quarantine: bool,
        content_score: u8,
    ) -> Result<Id>;
}

fn pattern(value: &str) -> Result<String> {
    let value = value.trim().to_ascii_lowercase();
    if let Some((_, domain)) = value.rsplit_once('@') {
        if valid_hostname(domain) && value.len() <= 254 {
            return normalize_recipient(&value);
        }
    } else if valid_hostname(&value) {
        return Ok(value);
    }
    Err(Error::Invalid)
}

impl<S: Store> MailCore<S> {
    pub fn content_threshold(&self, session: &SessionToken) -> Result<u8> {
        self.authorized(session, |db, p| {
            super::require(db.server_admin(p)?)?;
            db.content_threshold()
        })
    }

    pub fn set_content_threshold(&self, session: &SessionToken, threshold: u8) -> Result<()> {
        self.authorized(session, move |db, p| {
            super::require(db.server_admin(p)?)?;
            if !(1..=3).contains(&threshold) {
                return Err(Error::Invalid);
            }
            if db.content_threshold()? != threshold {
                db.set_content_threshold(threshold)?;
                db.record_change(p, super::AdminChange::ContentThresholdChanged(threshold))?;
            }
            Ok(())
        })
    }

    pub fn domain_threshold(&self, session: &SessionToken, domain: Id) -> Result<Option<u8>> {
        self.threshold_override(session, Some(domain))
    }

    pub fn threshold_override(
        &self,
        session: &SessionToken,
        domain: Option<Id>,
    ) -> Result<Option<u8>> {
        self.authorized(session, move |db, p| {
            db.threshold_override(rule_owner(db, p, domain.into())?)
        })
    }

    pub fn update_domain_threshold(
        &self,
        session: &SessionToken,
        domain: Id,
        threshold: Option<u8>,
    ) -> Result<()> {
        self.update_threshold_override(session, Some(domain), threshold)
    }

    pub fn update_threshold_override(
        &self,
        session: &SessionToken,
        domain: Option<Id>,
        threshold: Option<u8>,
    ) -> Result<()> {
        self.authorized(session, move |db, p| {
            let owner = rule_owner(db, p, domain.into())?;
            if threshold.is_some_and(|value| !(1..=3).contains(&value)) {
                return Err(Error::Invalid);
            }
            if db.threshold_override(owner)? != threshold {
                db.update_threshold_override(owner, threshold)?;
                if let RuleOwner::Domain(id) = owner {
                    db.record_change(p, super::AdminChange::DomainThresholdChanged(id))?;
                }
            }
            Ok(())
        })
    }

    pub fn sender_rules(
        &self,
        session: &SessionToken,
        scope: impl Into<RuleScope>,
        after: &str,
        limit: u16,
    ) -> Result<DirectoryPage<SenderRule, String>> {
        if !(1..=200).contains(&limit) {
            return Err(Error::Invalid);
        }
        let after = if after.is_empty() {
            String::new()
        } else {
            pattern(after)?
        };
        let scope = scope.into();
        self.authorized(session, move |db, p| {
            let owner = rule_owner(db, p, scope)?;
            Ok(directory::page(
                db.sender_rules(owner, &after, limit + 1)?,
                limit,
                |rule| rule.sender.clone(),
            ))
        })
    }
    pub fn update_sender_rule(
        &self,
        session: &SessionToken,
        scope: impl Into<RuleScope>,
        sender: &str,
        spam: Option<bool>,
    ) -> Result<()> {
        let sender = pattern(sender)?;
        let scope = scope.into();
        self.authorized(session, move |db, p| {
            let owner = rule_owner(db, p, scope)?;
            if db.update_sender_rule(owner, &sender, spam)? {
                let domain = match owner {
                    RuleOwner::Account(_) => return Ok(()),
                    RuleOwner::Domain(id) => Some(id),
                    RuleOwner::Server => None,
                };
                db.record_change(
                    p,
                    super::AdminChange::SenderRuleChanged {
                        domain,
                        sender,
                        spam,
                    },
                )?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_inspection_requires_both_a_document_disguise_and_header_evidence() {
        let mut markers = vec![0; 68];
        markers[..2].copy_from_slice(b"MZ");
        markers[60] = 64;
        markers[64..].copy_from_slice(b"PE\0\0");
        for (name, body, flagged) in [
            ("photo.JPG", markers.as_slice(), true),
            ("tool.exe", markers.as_slice(), false),
            ("photo.JPG", b"ordinary content".as_slice(), false),
            ("receipt.pdf.exe", b"MZ".as_slice(), false),
        ] {
            let mut message = format!("Content-Type: application/octet-stream\r\nContent-Disposition: attachment; filename={name}\r\n\r\n").into_bytes();
            message.extend_from_slice(body);
            assert_eq!(
                content_score(message.as_slice()).unwrap(),
                2 * u8::from(flagged)
            );
        }
        markers[60..64].fill(255);
        assert!(!has_pe_header(&markers));
    }

    #[test]
    fn url_inspection_uses_decoded_html_bodies() {
        let body = concat!(
            "Content-Transfer-Encoding: quoted-printable\r\n\r\n",
            r#"<a href=3D"https://shop%2Etest=40outside.test">shop.test</a>"#
        );
        for (content_type, expected) in [("text/html", true), ("text/plain", false)] {
            let mail = format!("Content-Type: {content_type}\r\n{body}");
            assert_eq!(content_score(mail.as_bytes()).unwrap(), u8::from(expected));
        }
        let attached = format!(
            concat!(
                "Content-Type: multipart/mixed; boundary=b\r\n\r\n",
                "--b\r\nContent-Type: text/plain\r\n\r\nAttached sample.\r\n",
                "--b\r\nContent-Type: text/html\r\nContent-Disposition: attachment; filename=sample.html\r\n",
                "{}\r\n--b--\r\n"
            ),
            body
        );
        assert_eq!(content_score(attached.as_bytes()).unwrap(), 0);
    }

    #[test]
    fn inspection_leaves_the_rest_of_a_large_message_unread() {
        let data = vec![b' '; INSPECTION_BYTES as usize + 200];
        let mut reader = std::io::Cursor::new(data);
        assert_eq!(content_score(&mut reader).unwrap(), 0);
        assert_eq!(reader.position(), INSPECTION_BYTES);
    }
}
