ALTER TABLE domain_dns ADD COLUMN dkim_public BLOB CHECK(dkim_public IS NULL OR length(dkim_public)=32);
PRAGMA user_version=13;
