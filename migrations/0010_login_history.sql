CREATE INDEX sessions_expiry ON sessions(expires);
CREATE TABLE login_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    principal INTEGER NOT NULL REFERENCES principals ON DELETE CASCADE,
    occurred INTEGER NOT NULL DEFAULT(unixepoch()),
    source TEXT NOT NULL CHECK(source IN ('unknown','web','imap','smtp')),
    success INTEGER NOT NULL CHECK(success IN (0,1))
);
CREATE INDEX login_history_principal ON login_history(principal,id);
PRAGMA user_version=10;
