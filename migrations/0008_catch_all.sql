CREATE TABLE catch_all (
    domain INTEGER PRIMARY KEY,
    account INTEGER NOT NULL,
    FOREIGN KEY(domain,account) REFERENCES accounts(domain,id) ON DELETE CASCADE
);
PRAGMA user_version=8;
