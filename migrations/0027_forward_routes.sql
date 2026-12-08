CREATE TABLE IF NOT EXISTS forward_routes (
    account INTEGER PRIMARY KEY REFERENCES forward_destinations(account) ON DELETE CASCADE,
    destination TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS forwarded_jobs (
    job INTEGER PRIMARY KEY REFERENCES delivery_queue(id) ON DELETE CASCADE,
    original_sender TEXT NOT NULL
);
