CREATE TABLE IF NOT EXISTS search_addresses (
    original TEXT PRIMARY KEY REFERENCES originals(id) ON DELETE CASCADE,
    sender TEXT NOT NULL,
    recipient TEXT NOT NULL
) WITHOUT ROWID;
