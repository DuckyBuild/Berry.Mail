CREATE TABLE IF NOT EXISTS forward_destinations (
    account INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    verified TEXT,
    pending TEXT,
    digest BLOB,
    requested_at INTEGER NOT NULL
);
