CREATE TABLE web_drafts(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL DEFAULT 1,
    updated INTEGER NOT NULL DEFAULT (unixepoch()),
    recipient TEXT NOT NULL, cc TEXT NOT NULL, bcc TEXT NOT NULL,
    subject TEXT NOT NULL, markdown TEXT NOT NULL,
    bytes INTEGER NOT NULL CHECK(bytes>=0)
);
CREATE INDEX web_drafts_account ON web_drafts(account,id);
PRAGMA user_version=14;
