CREATE TABLE IF NOT EXISTS domain_mail_traffic (
    domain INTEGER NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    utc_day INTEGER NOT NULL,
    received INTEGER NOT NULL DEFAULT 0 CHECK(received >= 0),
    submitted INTEGER NOT NULL DEFAULT 0 CHECK(submitted >= 0),
    spam_deliveries INTEGER NOT NULL DEFAULT 0 CHECK(spam_deliveries >= 0),
    PRIMARY KEY(domain, utc_day)
) WITHOUT ROWID;
-- Start each history when measurements become available for that domain.
INSERT OR IGNORE INTO domain_mail_traffic(domain, utc_day) SELECT id, unixepoch()/86400 FROM domains;
CREATE TRIGGER IF NOT EXISTS start_domain_traffic AFTER INSERT ON domains BEGIN
    INSERT INTO domain_mail_traffic(domain, utc_day) VALUES(NEW.id, unixepoch()/86400);
END;
