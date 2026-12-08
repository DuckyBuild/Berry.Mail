CREATE TABLE IF NOT EXISTS account_sender_rules (
    account INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    sender TEXT NOT NULL,
    spam INTEGER NOT NULL CHECK(spam IN (0,1)),
    PRIMARY KEY(account,sender)
) WITHOUT ROWID;
