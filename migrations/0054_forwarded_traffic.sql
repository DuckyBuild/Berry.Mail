CREATE TABLE IF NOT EXISTS domain_forwarded_traffic (
    domain INTEGER NOT NULL REFERENCES domains(id) ON DELETE CASCADE,
    utc_day INTEGER NOT NULL,
    deliveries INTEGER NOT NULL DEFAULT 0 CHECK(deliveries >= 0),
    PRIMARY KEY(domain, utc_day)
) WITHOUT ROWID;
INSERT OR IGNORE INTO domain_forwarded_traffic(domain,utc_day)
    SELECT id,unixepoch()/86400 FROM domains;
CREATE TRIGGER IF NOT EXISTS start_forwarded_traffic AFTER INSERT ON domains BEGIN
    INSERT INTO domain_forwarded_traffic(domain,utc_day) VALUES(NEW.id,unixepoch()/86400);
END;
CREATE TRIGGER IF NOT EXISTS count_forwarded_traffic AFTER INSERT ON forwarded_jobs BEGIN
    INSERT INTO domain_forwarded_traffic(domain,utc_day,deliveries)
        SELECT a.domain,q.created/86400,1 FROM delivery_queue q
        JOIN accounts a ON a.owner=q.owner WHERE q.id=NEW.job
        ON CONFLICT(domain,utc_day) DO UPDATE SET deliveries=deliveries+1;
END;
