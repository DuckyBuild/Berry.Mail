CREATE TABLE domain_dns(
    domain INTEGER PRIMARY KEY REFERENCES domains(id) ON DELETE CASCADE,
    hostname TEXT NOT NULL,
    ipv4 TEXT,
    ipv6 TEXT,
    ipv6_confirmed INTEGER NOT NULL CHECK(ipv6_confirmed IN (0,1) AND (ipv6_confirmed=0 OR ipv6 IS NOT NULL))
);
PRAGMA user_version=12;
