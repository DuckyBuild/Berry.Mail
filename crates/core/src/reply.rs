use super::{
    Draft, DraftContent, Error, Id, MailCore, Result, SessionToken, Store,
    drafts::{MAX_DRAFT_BYTES, valid_message_id},
    normalize_recipient, read_header_block,
};
use mail_parser::{Address, MessageParser};
use std::{collections::HashSet, fs::File, io::Read};

fn recipients(source: Option<&Address<'_>>, seen: &mut HashSet<String>) -> Vec<String> {
    source
        .into_iter()
        .flat_map(Address::iter)
        .filter_map(|address| normalize_recipient(address.address.as_deref()?).ok())
        .filter(|address| seen.insert(address.clone()))
        .collect()
}

fn draft_addresses(source: Option<&Address<'_>>) -> Result<String> {
    let mut result = Vec::new();
    if let Some(addresses) = source {
        if let Address::Group(groups) = addresses {
            for group in groups {
                if group.addresses.is_empty() {
                    if let Some(name) = &group.name {
                        result.push(name.to_string());
                    }
                }
            }
        }
        for addr in addresses.iter() {
            result.push(normalize_recipient(
                addr.address.as_deref().ok_or(Error::Invalid)?,
            )?);
        }
    }
    Ok(result.join(", "))
}

fn save_with_files(
    db: &dyn super::Records,
    account: Id,
    content: DraftContent,
    files: Vec<(String, File)>,
) -> Result<Draft> {
    content.validate()?;
    let mut draft = db.save_draft(account, None, content)?;
    for (name, mut file) in files {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).map_err(|_| Error::Storage)?;
        draft = db.add_attachment(account, draft.id, draft.revision, name, bytes)?;
    }
    Ok(draft)
}

const REPLY_QUOTE_BYTES: usize = 64 * 1024;
const OMITTED: &str = "\n> …";

fn quote_body(text: &str, max_bytes: usize) -> String {
    let mut limit = text.len().min(max_bytes);
    while !text.is_char_boundary(limit) {
        limit -= 1;
    }
    let mut output = String::new();
    for line in text[..limit].lines() {
        output.push_str("\n> ");
        for ch in line.chars() {
            if ch.is_ascii_punctuation() {
                output.push('\\');
            }
            output.push(ch);
        }
    }
    if limit < text.len() {
        output.push_str(OMITTED);
    }
    output
}

// Stop counting as soon as the escaped text cannot fit the draft. A shortened
// quote uses the same input budget as replies, leaving space to edit and address it.
fn forward_quote(text: &str, budget: usize) -> String {
    let mut remaining = budget;
    for line in text.lines() {
        let bytes = 3 + line.len() + line.bytes().filter(u8::is_ascii_punctuation).count();
        let Some(rest) = remaining.checked_sub(bytes) else {
            return quote_body(text, REPLY_QUOTE_BYTES);
        };
        remaining = rest;
    }
    quote_body(text, text.len())
}

fn signed_quote(signature: &str, quoted: &str) -> String {
    let mut markdown = String::from("\n\n");
    if !signature.is_empty() {
        markdown.push_str(signature);
        markdown.push('\n');
    }
    markdown.push_str(quoted);
    markdown
}

fn source_subject(original: &mail_parser::Message<'_>) -> String {
    original
        .subject()
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn prefixed_subject(subject: String, prefix: &str) -> String {
    if subject
        .get(..prefix.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
    {
        subject
    } else {
        format!("{prefix} {subject}")
    }
}

impl<S: Store> MailCore<S> {
    pub fn admin_reply_target(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
    ) -> Result<(Vec<String>, String)> {
        let id = self.authorized(session, move |db, actor| {
            super::require(db.server_admin(actor)?)?;
            db.original(folder, uid)
        })?;
        let raw = read_header_block(self.0.open_original(&id)?)
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Size)?;
        let original = MessageParser::default()
            .parse_headers(&raw)
            .ok_or(Error::Invalid)?;
        let to = recipients(
            original.reply_to().or_else(|| original.from()),
            &mut HashSet::new(),
        );
        if to.is_empty() {
            return Err(Error::Invalid);
        }
        Ok((to, prefixed_subject(source_subject(&original), "Re:")))
    }
    fn source_headers(&self, session: &SessionToken, folder: Id, uid: u32) -> Result<Vec<u8>> {
        read_header_block(self.open(session, folder, uid)?)
            .map_err(|_| Error::Storage)?
            .ok_or(Error::Size)
    }

    pub fn forward_text(&self, session: &SessionToken, folder: Id, uid: u32) -> Result<Draft> {
        self.forward(session, folder, uid, false)
    }

    pub fn forward(
        &self,
        session: &SessionToken,
        folder: Id,
        uid: u32,
        include_files: bool,
    ) -> Result<Draft> {
        let raw = self.source_headers(session, folder, uid)?;
        let original = MessageParser::default()
            .parse_headers(&raw)
            .ok_or(Error::Invalid)?;
        let body = match super::webmail::display_text(self.open(session, folder, uid)?) {
            Ok(text) => text,
            Err(Error::Size) if include_files => Some("…".into()),
            Err(err) => return Err(err),
        };
        if body.is_none() && !include_files {
            return Err(Error::Size);
        }
        let mut source = String::new();
        for (label, addresses) in [
            ("From", original.from()),
            ("To", original.to()),
            ("Cc", original.cc()),
        ] {
            let values = recipients(addresses, &mut HashSet::new());
            if !values.is_empty() {
                source.push_str(&format!("{label}: {}\n", values.join(", ")));
            }
        }
        if let Some(date) = original.date() {
            source.push_str(&format!("Date: {}\n", date.to_rfc3339()));
        }
        let subject = source_subject(&original);
        source.push_str(&format!("Subject: {subject}\n\n"));
        source.push_str(body.as_deref().unwrap_or_default());
        let files = if include_files {
            super::attachments::forward_files(self.open(session, folder, uid)?)?
        } else {
            Vec::new()
        };
        self.authorized(session, move |db, p| {
            let account = db.owned_account(p)?;
            super::require(db.mailbox_owner(folder)? == p)?;
            db.original(folder, uid)?;
            let subject = prefixed_subject(subject, "Fwd:");
            let mut markdown = signed_quote(&db.signature(account)?, "");
            let budget = MAX_DRAFT_BYTES.saturating_sub(subject.len() + markdown.len());
            markdown.push_str(&forward_quote(&source, budget));
            let content = DraftContent {
                subject,
                markdown,
                ..Default::default()
            };
            save_with_files(db, account, content, files)
        })
    }

    pub fn copy_imap_draft(&self, session: &SessionToken, folder: Id, uid: u32) -> Result<Draft> {
        self.authorized(session, move |db, actor| {
            let account = db.owned_account(actor)?;
            super::require(
                db.named_folder(account, "Drafts")?
                    .is_some_and(|f| f.id == folder),
            )
        })?;
        let raw = self.source_headers(session, folder, uid)?;
        let original = MessageParser::default()
            .parse_headers(&raw)
            .ok_or(Error::Invalid)?;
        let mut content = DraftContent {
            from: draft_addresses(original.from())?,
            to: draft_addresses(original.to())?,
            cc: draft_addresses(original.cc())?,
            bcc: draft_addresses(original.bcc())?,
            subject: source_subject(&original),
            markdown: super::webmail::display_text(self.open(session, folder, uid)?)?
                .unwrap_or_default(),
            plain_text: true,
            ..Default::default()
        };
        let mut seen = HashSet::new();
        content.references = [original.in_reply_to(), original.references()]
            .into_iter()
            .flat_map(|field| field.as_text_list().unwrap_or_default().iter().rev())
            .filter(|id| valid_message_id(id) && seen.insert(id.to_string()))
            .take(32)
            .map(|id| id.to_string())
            .collect();
        content.references.reverse();
        let files = super::attachments::forward_files(self.open(session, folder, uid)?)?;
        self.authorized(session, move |db, actor| {
            let account = db.owned_account(actor)?;
            super::require(db.mailbox_owner(folder)? == actor)?;
            db.original(folder, uid)?;
            if !content.from.is_empty() {
                super::submission::owned_sender(db, actor, &content.from)?;
            }
            save_with_files(db, account, content, files)
        })
    }

    pub fn reply(&self, session: &SessionToken, folder: Id, uid: u32, all: bool) -> Result<Draft> {
        let raw = self.source_headers(session, folder, uid)?;
        let original = MessageParser::default()
            .parse_headers(&raw)
            .ok_or(Error::Invalid)?;
        let subject = prefixed_subject(source_subject(&original), "Re:");
        let mut references = Vec::new();
        if let Some(parent) = original.message_id().filter(|s| valid_message_id(s)) {
            let ancestors = original
                .references()
                .as_text_list()
                .or_else(|| {
                    original
                        .in_reply_to()
                        .as_text_list()
                        .filter(|ids| ids.len() == 1)
                })
                .unwrap_or_default();
            references.extend(
                ancestors
                    .iter()
                    .rev()
                    .filter(|s| valid_message_id(s) && s.as_ref() != parent)
                    .take(31)
                    .map(|id| id.to_string()),
            );
            references.reverse();
            references.push(parent.to_owned());
        }
        let quoted = self
            .message_text(session, folder, uid)?
            .map(|s| quote_body(&s, REPLY_QUOTE_BYTES))
            .unwrap_or_default();
        let authors = recipients(original.from(), &mut HashSet::new());
        let mut to = recipients(
            original.reply_to().or_else(|| original.from()),
            &mut HashSet::new(),
        );
        let mut seen = HashSet::new();
        let mut original_to = recipients(original.to(), &mut seen);
        let mut original_cc = recipients(original.cc(), &mut seen);
        self.authorized(session, move |db, actor| {
            let account = db.owned_account(actor)?;
            super::require(db.mailbox_owner(folder)? == actor)?;
            db.original(folder, uid)?;
            let primary = db.primary_address(account)?;
            let (_, domain) = primary.rsplit_once('@').ok_or(Error::Integrity)?;
            // Header addresses are suggestions. Only explicit local addresses
            // belonging to this mailbox can become its outgoing identity.
            let names = original_to
                .iter()
                .chain(&original_cc)
                .chain(&to)
                .chain(&authors)
                .filter_map(|address| address.rsplit_once('@'))
                .filter(|(_, host)| *host == domain)
                .map(|(local, _)| local.to_ascii_lowercase())
                .collect::<Vec<_>>();
            let owned = db.owned_local_parts(account, &names)?;
            let is_own = |address: &str| {
                address.rsplit_once('@').is_some_and(|(local, host)| {
                    host == domain && owned.contains(&local.to_ascii_lowercase())
                })
            };
            let sent_author = if let [author] = authors.as_slice()
                && is_own(author)
                && db
                    .named_folder(account, "Sent")?
                    .is_some_and(|sent| sent.id == folder)
            {
                Some(author)
            } else {
                None
            };
            let identity =
                sent_author.or_else(|| original_to.iter().chain(&original_cc).find(|a| is_own(a)));
            let from = identity
                .filter(|address| !primary.eq_ignore_ascii_case(address))
                .map(|address| address.to_ascii_lowercase())
                .unwrap_or_default();
            let mut cc = Vec::new();
            if sent_author.is_some() {
                to = std::mem::take(&mut original_to);
            }
            if all {
                to.retain(|address| !is_own(address));
                let mut seen: HashSet<String> = to.iter().cloned().collect();
                let mut keep = |address: &String| !is_own(address) && seen.insert(address.clone());
                original_to.retain(&mut keep);
                original_cc.retain(&mut keep);
                if to.is_empty() {
                    to = original_to;
                } else {
                    cc = original_to;
                }
                cc.extend(original_cc);
            }
            let content = DraftContent {
                from,
                to: to.join(", "),
                cc: cc.join(", "),
                subject,
                markdown: signed_quote(&db.signature(account)?, &quoted),
                references,
                ..Default::default()
            };
            content.validate()?;
            let draft = db.save_draft(account, None, content)?;
            db.link_reply_source(draft.id, folder, uid)?;
            Ok(draft)
        })
    }
}
