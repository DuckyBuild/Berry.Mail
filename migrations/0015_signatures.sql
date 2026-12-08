CREATE TABLE account_signatures (
    account INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    markdown TEXT NOT NULL
);
PRAGMA user_version=15;
