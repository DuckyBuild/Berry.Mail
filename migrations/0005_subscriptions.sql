CREATE TABLE subscriptions (
    account INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
    name TEXT NOT NULL,
    PRIMARY KEY (account, name)
);
PRAGMA user_version=5;
