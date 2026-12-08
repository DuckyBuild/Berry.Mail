CREATE TABLE IF NOT EXISTS admin_events (
    id INTEGER PRIMARY KEY,
    occurred INTEGER NOT NULL DEFAULT (unixepoch()),
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    subject TEXT NOT NULL
);
