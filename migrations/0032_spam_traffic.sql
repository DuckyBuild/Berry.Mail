CREATE TABLE IF NOT EXISTS daily_spam_deliveries (
    utc_day INTEGER PRIMARY KEY,
    deliveries INTEGER NOT NULL DEFAULT 0 CHECK (deliveries >= 0)
);
INSERT OR IGNORE INTO daily_spam_deliveries(utc_day) VALUES (unixepoch()/86400);
