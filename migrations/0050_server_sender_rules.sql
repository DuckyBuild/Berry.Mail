CREATE TABLE IF NOT EXISTS server_sender_rules (
    server INTEGER NOT NULL CHECK(server=1),
    sender TEXT NOT NULL,
    spam INTEGER NOT NULL CHECK(spam IN (0,1)),
    PRIMARY KEY(server,sender)
) WITHOUT ROWID;
