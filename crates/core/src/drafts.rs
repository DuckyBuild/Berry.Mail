use super::{DirectoryPage, Error, Id, MailCore, Result, SessionToken, Store, directory};
use serde::{Deserialize, Serialize};

pub(super) const MAX_DRAFT_BYTES: usize = 1024 * 1024;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DraftContent {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub cc: String,
    #[serde(default)]
    pub bcc: String,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub markdown: String,
    #[serde(default)]
    pub plain_text: bool,
    #[serde(default)]
    pub references: Vec<String>,
}
impl DraftContent {
    pub fn bytes(&self) -> usize {
        self.from.len()
            + self.to.len()
            + self.cc.len()
            + self.bcc.len()
            + self.subject.len()
            + self.markdown.len()
            + self.references.iter().map(String::len).sum::<usize>()
    }
    fn validate_sender(&mut self, db: &dyn super::Records, principal: Id) -> Result<()> {
        self.validate()?;
        if !self.from.is_empty() {
            self.from = super::normalize_recipient(&self.from)?.to_ascii_lowercase();
            super::submission::owned_sender(db, principal, &self.from)?;
        }
        Ok(())
    }
    pub(super) fn validate(&self) -> Result<()> {
        if self.references.len() > 32 || self.references.iter().any(|id| !valid_message_id(id)) {
            return Err(Error::Invalid);
        }
        for s in [&self.to, &self.cc, &self.bcc, &self.subject] {
            if s.contains(['\r', '\n', '\0']) {
                return Err(Error::Invalid);
            }
            if s.len() > 8192 {
                return Err(Error::Size);
            }
        }
        if self.bytes() > MAX_DRAFT_BYTES {
            Err(Error::Size)
        } else {
            Ok(())
        }
    }
}
pub(super) fn valid_message_id(id: &str) -> bool {
    id.len() <= 254
        && id
            .split_once('@')
            .is_some_and(|(lhs, rhs)| !lhs.is_empty() && !rhs.is_empty() && !rhs.contains('@'))
        && id
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'<' | b'>'))
}

#[derive(Serialize)]
pub struct DraftSummary {
    pub id: Id,
    pub revision: i64,
    pub updated: i64,
    pub subject: String,
}
pub(super) const MAX_ATTACHMENT_NAME_BYTES: usize = 240;
pub const MAX_DRAFT_FILES: usize = 16;
pub const MAX_DRAFT_FILE_BYTES: usize = 12 * 1024 * 1024;
pub const MAX_ATTACHMENT_BYTES: usize = 2 * 1024 * 1024;
#[derive(Serialize)]
pub struct DraftAttachment {
    pub id: Id,
    pub name: String,
    pub bytes: i64,
}

#[derive(Serialize)]
pub struct Draft {
    pub attachments: Vec<DraftAttachment>,
    pub id: Id,
    pub revision: i64,
    pub updated: i64,
    pub content: DraftContent,
}

pub trait DraftRecords {
    fn add_attachment(
        &self,
        account: Id,
        draft: Id,
        revision: i64,
        name: String,
        data: Vec<u8>,
    ) -> Result<Draft>;
    fn remove_attachment(
        &self,
        account: Id,
        draft: Id,
        revision: i64,
        attachment: Id,
    ) -> Result<Draft>;
    fn attachment_bytes(
        &self,
        account: Id,
        draft: Id,
        revision: i64,
        attachment: Id,
    ) -> Result<Vec<u8>>;
    fn draft_list(&self, account: Id, before: i64, limit: u16) -> Result<Vec<DraftSummary>>;
    fn draft(&self, account: Id, id: Id) -> Result<Draft>;
    fn save_draft(
        &self,
        account: Id,
        previous: Option<(Id, i64)>,
        data: DraftContent,
    ) -> Result<Draft>;
    fn copy_reply_source(&self, source: Id, target: Id) -> Result<()>;
    fn link_reply_source(&self, draft: Id, mailbox: Id, uid: u32) -> Result<()>;
    fn mark_reply_answered(&self, account: Id, draft: Id) -> Result<()>;
    fn discard_draft(&self, account: Id, id: Id, revision: i64) -> Result<()>;
}

impl<S: Store> MailCore<S> {
    pub fn attach_file(
        &self,
        session: &SessionToken,
        draft: Id,
        revision: i64,
        name: String,
        data: Vec<u8>,
    ) -> Result<Draft> {
        if name.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
            || name.len() > MAX_ATTACHMENT_NAME_BYTES
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
        if data.len() > MAX_ATTACHMENT_BYTES {
            return Err(Error::Size);
        }
        self.authorized(session, move |db, p| {
            db.add_attachment(db.owned_account(p)?, draft, revision, name, data)
        })
    }
    pub fn detach_file(
        &self,
        session: &SessionToken,
        draft: Id,
        revision: i64,
        attachment: Id,
    ) -> Result<Draft> {
        self.authorized(session, move |db, p| {
            db.remove_attachment(db.owned_account(p)?, draft, revision, attachment)
        })
    }
    pub fn compose(&self, session: &SessionToken) -> Result<Draft> {
        self.authorized(session, |db, p| {
            let account = db.owned_account(p)?;
            let signature = db.signature(account)?;
            let markdown = if signature.is_empty() {
                String::new()
            } else {
                format!("\n\n{signature}")
            };
            db.save_draft(
                account,
                None,
                DraftContent {
                    markdown,
                    ..Default::default()
                },
            )
        })
    }
    pub fn preview_markdown(
        &self,
        session: &SessionToken,
        source: &str,
    ) -> Result<(String, String)> {
        self.validate_session(session)?;
        if source.len() > 1024 * 1024 {
            return Err(Error::Size);
        }
        let rendered = rmail_markdown::render(source);
        Ok((rendered.text, rendered.html))
    }

    pub fn drafts(
        &self,
        session: &SessionToken,
        after: Id,
        limit: u16,
    ) -> Result<DirectoryPage<DraftSummary>> {
        directory::validate(after, limit)?;
        self.authorized(session, move |db, p| {
            let items = db.draft_list(db.owned_account(p)?, after, limit + 1)?;
            Ok(directory::page(items, limit, |r| r.id))
        })
    }
    pub fn draft(&self, session: &SessionToken, id: Id) -> Result<Draft> {
        self.authorized(session, move |db, p| db.draft(db.owned_account(p)?, id))
    }
    pub fn save_draft(
        &self,
        session: &SessionToken,
        previous: Option<(Id, i64)>,
        mut content: DraftContent,
    ) -> Result<Draft> {
        self.authorized(session, move |db, p| {
            let account = db.owned_account(p)?;
            content.validate_sender(db, p)?;
            if previous.is_some_and(|(id, revision)| id <= 0 || revision <= 0) {
                return Err(Error::Invalid);
            }
            db.save_draft(account, previous, content)
        })
    }
    pub fn copy_draft(
        &self,
        session: &SessionToken,
        source: Id,
        mut content: DraftContent,
        attachments: Vec<Id>,
    ) -> Result<Draft> {
        if attachments.len() > MAX_DRAFT_FILES {
            return Err(Error::Size);
        }
        self.authorized(session, move |db, p| {
            let account = db.owned_account(p)?;
            let original = db.draft(account, source)?;
            content.validate_sender(db, p)?;
            let mut seen = std::collections::HashSet::new();
            let mut copy = db.save_draft(account, None, content)?;
            for id in attachments {
                if !seen.insert(id) {
                    return Err(Error::Invalid);
                }
                let file = original
                    .attachments
                    .iter()
                    .find(|a| a.id == id)
                    .ok_or(Error::Conflict)?;
                let data = db.attachment_bytes(account, source, original.revision, id)?;
                copy =
                    db.add_attachment(account, copy.id, copy.revision, file.name.clone(), data)?;
            }
            db.copy_reply_source(source, copy.id)?;
            Ok(copy)
        })
    }
    pub fn discard_draft(&self, session: &SessionToken, id: Id, revision: i64) -> Result<()> {
        self.authorized(session, move |db, p| {
            if revision <= 0 {
                return Err(Error::Invalid);
            }
            db.discard_draft(db.owned_account(p)?, id, revision)
        })
    }
}
