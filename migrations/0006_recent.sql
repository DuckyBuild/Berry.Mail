ALTER TABLE mailboxes ADD COLUMN first_recent_uid INTEGER NOT NULL DEFAULT 1;
-- Earlier versions reported all previously delivered messages as old.
UPDATE mailboxes SET first_recent_uid=next_uid;
PRAGMA user_version=6;
