CREATE TABLE IF NOT EXISTS domain_ownership (
    domain INTEGER PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
    value TEXT NOT NULL UNIQUE,
    verified_at INTEGER
);
