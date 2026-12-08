CREATE TABLE IF NOT EXISTS ownership_rechecks (
    domain INTEGER PRIMARY KEY REFERENCES domain_ownership(domain) ON DELETE CASCADE,
    rejected INTEGER NOT NULL DEFAULT 0 CHECK(rejected IN (0,1)),
    due_at INTEGER NOT NULL,
    lease TEXT
);
INSERT OR IGNORE INTO ownership_rechecks(domain, due_at)
SELECT domain, 0 FROM domain_ownership WHERE verified_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS ownership_rechecks_due ON ownership_rechecks(due_at,domain);
