ALTER TABLE originals ADD COLUMN sha256 BLOB CHECK (sha256 IS NULL OR (typeof(sha256) = 'blob' AND length(sha256) = 32));
PRAGMA user_version=47;
