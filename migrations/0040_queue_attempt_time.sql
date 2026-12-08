ALTER TABLE delivery_queue ADD COLUMN last_attempt_at INTEGER;
PRAGMA user_version=40;
