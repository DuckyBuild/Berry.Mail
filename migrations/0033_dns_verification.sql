CREATE TABLE IF NOT EXISTS dns_verification (
    domain INTEGER PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
    expected TEXT NOT NULL,
    results TEXT NOT NULL,
    checked_at INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS invalidate_dns_verification AFTER UPDATE ON domain_dns
WHEN OLD.hostname IS NOT NEW.hostname OR OLD.ipv4 IS NOT NEW.ipv4
  OR OLD.ipv6 IS NOT NEW.ipv6 OR OLD.ipv6_confirmed IS NOT NEW.ipv6_confirmed
BEGIN
    DELETE FROM dns_verification WHERE domain = NEW.domain;
END;
