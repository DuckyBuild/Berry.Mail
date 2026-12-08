CREATE TABLE IF NOT EXISTS daily_mail_traffic (
    utc_day INTEGER PRIMARY KEY,
    received INTEGER NOT NULL DEFAULT 0 CHECK (received >= 0),
    submitted INTEGER NOT NULL DEFAULT 0 CHECK (submitted >= 0)
);
-- The first row marks the beginning of measured traffic on this server.
INSERT OR IGNORE INTO daily_mail_traffic(utc_day) VALUES (unixepoch()/86400);
