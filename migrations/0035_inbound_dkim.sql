CREATE TABLE IF NOT EXISTS inbound_dkim (
    original TEXT PRIMARY KEY REFERENCES originals(id) ON DELETE CASCADE,
    results TEXT NOT NULL
);
