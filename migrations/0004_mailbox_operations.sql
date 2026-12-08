ALTER TABLE entries ADD COLUMN internal_date INTEGER NOT NULL DEFAULT 0;
CREATE INDEX entries_original ON entries(original);
CREATE TABLE file_gc(id TEXT PRIMARY KEY);

CREATE TRIGGER release_mailbox_entry AFTER DELETE ON entries BEGIN
    UPDATE accounts SET used=used-(SELECT bytes FROM originals WHERE id=OLD.original)
        WHERE id=(SELECT account FROM mailboxes WHERE id=OLD.mailbox);
    UPDATE domains SET used=used-(SELECT bytes FROM originals WHERE id=OLD.original)
        WHERE id=(SELECT a.domain FROM accounts a JOIN mailboxes m ON m.account=a.id WHERE m.id=OLD.mailbox);
    DELETE FROM originals WHERE id=OLD.original
        AND NOT EXISTS(SELECT 1 FROM entries WHERE original=OLD.original)
        AND NOT EXISTS(SELECT 1 FROM delivery_queue WHERE original=OLD.original);
END;

CREATE TRIGGER schedule_file_removal AFTER DELETE ON originals BEGIN
    INSERT OR IGNORE INTO file_gc(id) VALUES(OLD.id);
END;
PRAGMA user_version=4;
