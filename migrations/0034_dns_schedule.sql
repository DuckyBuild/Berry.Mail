CREATE TABLE IF NOT EXISTS dns_schedule (
    domain INTEGER PRIMARY KEY REFERENCES domain_dns(domain) ON DELETE CASCADE,
    due_at INTEGER NOT NULL,
    failures INTEGER NOT NULL DEFAULT 0,
    lease TEXT
);
CREATE INDEX IF NOT EXISTS dns_schedule_due ON dns_schedule(due_at);
INSERT OR IGNORE INTO dns_schedule(domain,due_at)
SELECT domain,unixepoch()+60 FROM domain_dns;
CREATE TRIGGER IF NOT EXISTS schedule_new_dns AFTER INSERT ON domain_dns BEGIN
    INSERT INTO dns_schedule(domain,due_at) VALUES(NEW.domain,unixepoch()+60);
END;
CREATE TRIGGER IF NOT EXISTS reschedule_dns AFTER UPDATE ON domain_dns
WHEN OLD.hostname IS NOT NEW.hostname OR OLD.ipv4 IS NOT NEW.ipv4
  OR OLD.ipv6 IS NOT NEW.ipv6 OR OLD.ipv6_confirmed IS NOT NEW.ipv6_confirmed
BEGIN
    UPDATE dns_schedule SET due_at=unixepoch()+60, failures=0, lease=NULL WHERE domain=NEW.domain;
END;
CREATE TRIGGER IF NOT EXISTS reschedule_active_domain AFTER UPDATE OF active ON domains
WHEN OLD.active IS NOT NEW.active BEGIN
    UPDATE dns_schedule SET due_at=unixepoch()+60, failures=0, lease=NULL WHERE domain=NEW.id;
END;
