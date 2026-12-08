ALTER TABLE web_drafts ADD COLUMN plain_text INTEGER NOT NULL DEFAULT 0 CHECK (plain_text IN (0,1));
PRAGMA user_version=16;
