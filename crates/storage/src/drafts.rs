use super::{Db, DbResult};
use rmail_core::DraftAttachment;
use rmail_core::{Draft, DraftContent, DraftRecords, DraftSummary, Error, Id, Result};
use rusqlite::params;

impl Db<'_> {
    fn draft_bytes(&self, account: Id, id: Id, expected: i64) -> Result<i64> {
        let (revision, bytes): (i64, i64) = self
            .0
            .query_row(
                "SELECT revision,bytes FROM web_drafts WHERE account=? AND id=?",
                [account, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .db()?;
        if revision != expected {
            return Err(Error::Conflict);
        }
        Ok(bytes)
    }
    fn bump_draft(&self, account: Id, draft: Id) -> Result<Draft> {
        self.0.execute("UPDATE web_drafts SET revision=revision+1,updated=unixepoch() WHERE id=? AND account=?", [draft,account]).db()?;
        self.draft(account, draft)
    }
    fn charge_draft(&self, account: Id, delta: i64) -> Result<()> {
        if delta == 0 {
            return Ok(());
        }
        let domain = self
            .0
            .query_row("SELECT domain FROM accounts WHERE id=?", [account], |r| {
                r.get(0)
            })
            .db()?;
        self.charge_storage(account, domain, delta)
    }
}
impl DraftRecords for Db<'_> {
    fn add_attachment(
        &self,
        account: Id,
        draft: Id,
        revision: i64,
        name: String,
        data: Vec<u8>,
    ) -> Result<Draft> {
        self.draft_bytes(account, draft, revision)?;
        let totals =
            "SELECT count(*),coalesce(sum(length(content)),0) FROM draft_attachments WHERE draft=?";
        let (count, used): (i64, i64) = self
            .0
            .query_row(totals, [draft], |row| Ok((row.get(0)?, row.get(1)?)))
            .db()?;
        if count >= rmail_core::MAX_DRAFT_FILES as i64
            || used + data.len() as i64 > rmail_core::MAX_DRAFT_FILE_BYTES as i64
        {
            return Err(Error::Size);
        }
        self.charge_draft(account, data.len() as i64)?;
        self.0
            .execute(
                "INSERT INTO draft_attachments(draft,name,content) VALUES(?,?,?)",
                params![draft, name, data],
            )
            .db()?;
        self.bump_draft(account, draft)
    }
    fn remove_attachment(
        &self,
        account: Id,
        draft: Id,
        revision: i64,
        attachment: Id,
    ) -> Result<Draft> {
        self.draft_bytes(account, draft, revision)?;
        let bytes: i64 = self
            .0
            .query_row(
                "DELETE FROM draft_attachments WHERE draft=? AND id=? RETURNING length(content)",
                [draft, attachment],
                |r| r.get(0),
            )
            .db()?;
        self.charge_draft(account, -bytes)?;
        self.bump_draft(account, draft)
    }
    fn attachment_bytes(
        &self,
        account: Id,
        draft: Id,
        revision: i64,
        attachment: Id,
    ) -> Result<Vec<u8>> {
        self.draft_bytes(account, draft, revision)?;
        self.0
            .query_row(
                "SELECT content FROM draft_attachments WHERE draft=? AND id=?",
                [draft, attachment],
                |r| r.get(0),
            )
            .db()
    }
    fn draft_list(&self, account: Id, before: i64, limit: u16) -> Result<Vec<DraftSummary>> {
        let sql = "SELECT id,revision,updated,subject FROM web_drafts
                   WHERE account=?1 AND (?2=0 OR id<?2) ORDER BY id DESC LIMIT ?3";
        self.0
            .prepare(sql)
            .db()?
            .query_map(params![account, before, limit], |row| {
                Ok(DraftSummary {
                    id: row.get(0)?,
                    revision: row.get(1)?,
                    updated: row.get(2)?,
                    subject: row.get(3)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()
    }
    fn draft(&self, account: Id, id: Id) -> Result<Draft> {
        let sql = "SELECT revision,updated,recipient,cc,bcc,subject,markdown,plain_text,thread_ids,coalesce(s.address,'')
                   FROM web_drafts d LEFT JOIN draft_senders s ON s.draft=d.id WHERE d.account=? AND d.id=?";
        let mut draft = self
            .0
            .query_row(sql, [account, id], |row| {
                Ok(Draft {
                    attachments: Vec::new(),
                    id,
                    revision: row.get(0)?,
                    updated: row.get(1)?,
                    content: DraftContent {
                        from: row.get(9)?,
                        to: row.get(2)?,
                        cc: row.get(3)?,
                        bcc: row.get(4)?,
                        subject: row.get(5)?,
                        markdown: row.get(6)?,
                        plain_text: row.get(7)?,
                        references: row
                            .get::<_, String>(8)?
                            .split_ascii_whitespace()
                            .map(str::to_owned)
                            .collect(),
                    },
                })
            })
            .db()?;
        draft.attachments = self
            .0
            .prepare(
                "SELECT id,name,length(content) FROM draft_attachments WHERE draft=? ORDER BY id",
            )
            .db()?
            .query_map([id], |r| {
                Ok(DraftAttachment {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    bytes: r.get(2)?,
                })
            })
            .db()?
            .collect::<rusqlite::Result<_>>()
            .db()?;
        Ok(draft)
    }
    fn save_draft(
        &self,
        account: Id,
        previous: Option<(Id, i64)>,
        data: DraftContent,
    ) -> Result<Draft> {
        let bytes = data.bytes() as i64;
        let id = if let Some((id, revision)) = previous {
            let old = self.draft_bytes(account, id, revision)?;
            self.charge_draft(account, bytes - old)?;
            self.0.execute("UPDATE web_drafts SET revision=revision+1,updated=unixepoch(),recipient=?,cc=?,bcc=?,subject=?,markdown=?,plain_text=?,thread_ids=?,bytes=? WHERE account=? AND id=?",
                params![data.to,data.cc,data.bcc,data.subject,data.markdown,data.plain_text,data.references.join(" "),bytes,account,id]).db()?;
            id
        } else {
            self.charge_draft(account, bytes)?;
            self.0.execute("INSERT INTO web_drafts(account,recipient,cc,bcc,subject,markdown,plain_text,thread_ids,bytes) VALUES(?,?,?,?,?,?,?,?,?)",
                params![account,data.to,data.cc,data.bcc,data.subject,data.markdown,data.plain_text,data.references.join(" "),bytes]).db()?;
            self.0.last_insert_rowid()
        };
        if data.from.is_empty() {
            if previous.is_some() {
                self.0
                    .execute("DELETE FROM draft_senders WHERE draft=?", [id])
                    .db()?;
            }
        } else {
            self.0.execute("INSERT INTO draft_senders(draft,address) VALUES(?,?) ON CONFLICT(draft) DO UPDATE SET address=excluded.address", params![id,data.from]).db()?;
        }
        self.draft(account, id)
    }
    fn copy_reply_source(&self, source: Id, target: Id) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO draft_reply_sources(draft,mailbox,uid)
             SELECT ?,mailbox,uid FROM draft_reply_sources WHERE draft=?",
                [target, source],
            )
            .db()?;
        Ok(())
    }
    fn link_reply_source(&self, draft: Id, mailbox: Id, uid: u32) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO draft_reply_sources(draft,mailbox,uid) VALUES(?,?,?)",
                params![draft, mailbox, uid],
            )
            .db()?;
        Ok(())
    }

    fn mark_reply_answered(&self, account: Id, draft: Id) -> Result<()> {
        self.0
            .execute(
                "UPDATE entries SET flags=flags | 2 WHERE (mailbox,uid)=(
                SELECT s.mailbox,s.uid FROM draft_reply_sources s
                JOIN web_drafts d ON d.id=s.draft JOIN mailboxes m ON m.id=s.mailbox
                WHERE s.draft=? AND d.account=? AND m.account=d.account)",
                params![draft, account],
            )
            .db()?;
        Ok(())
    }

    fn discard_draft(&self, account: Id, id: Id, revision: i64) -> Result<()> {
        let bytes = self.draft_bytes(account, id, revision)?;
        let attachments: i64 = self
            .0
            .query_row(
                "SELECT coalesce(sum(length(content)),0) FROM draft_attachments WHERE draft=?",
                [id],
                |r| r.get(0),
            )
            .db()?;
        self.charge_draft(account, -bytes - attachments)?;
        self.0
            .execute(
                "DELETE FROM web_drafts WHERE account=? AND id=?",
                [account, id],
            )
            .db()?;
        Ok(())
    }
}
