CREATE TABLE IF NOT EXISTS domain_content_policy (
    domain INTEGER PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
    threshold INTEGER NOT NULL CHECK(typeof(threshold) = 'integer' AND threshold BETWEEN 1 AND 3)
);
