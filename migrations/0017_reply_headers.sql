ALTER TABLE web_drafts ADD COLUMN thread_ids TEXT NOT NULL DEFAULT '';
PRAGMA user_version=17;
