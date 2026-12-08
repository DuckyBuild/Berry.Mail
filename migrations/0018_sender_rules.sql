CREATE TABLE sender_rules (
    domain INTEGER NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    sender TEXT NOT NULL,
    spam INTEGER NOT NULL CHECK(spam IN (0,1)),
    PRIMARY KEY(domain,sender)
) WITHOUT ROWID;
PRAGMA user_version=18;
