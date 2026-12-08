ALTER TABLE sessions RENAME TO legacy_sessions;
CREATE TABLE sessions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    digest BLOB NOT NULL UNIQUE,
    principal INTEGER NOT NULL REFERENCES principals,
    expires INTEGER NOT NULL,
    created INTEGER,
    source TEXT NOT NULL CHECK(source IN ('unknown','web','imap','smtp'))
);
INSERT INTO sessions(digest,principal,expires,source)
    SELECT digest,principal,expires,'unknown' FROM legacy_sessions WHERE expires>unixepoch();
DROP TABLE legacy_sessions;
CREATE INDEX sessions_principal ON sessions(principal,id);
PRAGMA user_version=9;
