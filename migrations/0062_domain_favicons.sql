CREATE TABLE domain_favicons (
    domain INTEGER PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
    image BLOB NOT NULL CHECK(length(image) <= 262144),
    checked_at INTEGER NOT NULL
);
