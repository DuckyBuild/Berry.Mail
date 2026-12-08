CREATE TABLE IF NOT EXISTS inbound_dmarc (
    original TEXT PRIMARY KEY REFERENCES originals(id) ON DELETE CASCADE,
    result TEXT NOT NULL
);
