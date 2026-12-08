CREATE TABLE IF NOT EXISTS draft_reply_sources (
    draft INTEGER PRIMARY KEY REFERENCES web_drafts(id) ON DELETE CASCADE,
    mailbox INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    FOREIGN KEY (mailbox, uid) REFERENCES entries(mailbox, uid) ON UPDATE CASCADE ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS draft_reply_entry ON draft_reply_sources(mailbox, uid);
