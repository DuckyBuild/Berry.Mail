CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE domains(id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, active INTEGER NOT NULL DEFAULT 1,
    quota INTEGER NOT NULL CHECK(quota>=0), used INTEGER NOT NULL DEFAULT 0 CHECK(used>=0));
CREATE TABLE principals(id INTEGER PRIMARY KEY, login TEXT NOT NULL UNIQUE, verifier TEXT NOT NULL, server_admin INTEGER NOT NULL DEFAULT 0);
CREATE TABLE domain_admins(principal INTEGER NOT NULL REFERENCES principals, domain INTEGER NOT NULL REFERENCES domains, PRIMARY KEY(principal,domain));
CREATE TABLE accounts(id INTEGER PRIMARY KEY, domain INTEGER NOT NULL REFERENCES domains, owner INTEGER NOT NULL REFERENCES principals,
    local TEXT NOT NULL, active INTEGER NOT NULL DEFAULT 1, quota INTEGER NOT NULL CHECK(quota>=0), used INTEGER NOT NULL DEFAULT 0 CHECK(used>=0), UNIQUE(domain,local));
CREATE TABLE sessions(digest BLOB PRIMARY KEY, principal INTEGER NOT NULL REFERENCES principals, expires INTEGER NOT NULL);
CREATE TABLE mailboxes(id INTEGER PRIMARY KEY AUTOINCREMENT CHECK(id BETWEEN 1 AND 4294967295), account INTEGER NOT NULL REFERENCES accounts,
    name TEXT NOT NULL, next_uid INTEGER NOT NULL DEFAULT 1, UNIQUE(account,name));
-- Immutable mailbox id doubles as UIDVALIDITY. AUTOINCREMENT prevents reuse after deletion.
CREATE TABLE originals(id TEXT PRIMARY KEY, bytes INTEGER NOT NULL CHECK(bytes>=0));
CREATE TABLE entries(mailbox INTEGER NOT NULL REFERENCES mailboxes, uid INTEGER NOT NULL CHECK(uid BETWEEN 1 AND 4294967295),
    original TEXT NOT NULL REFERENCES originals, flags INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(mailbox,uid));
CREATE VIEW active_principals AS
SELECT p.* FROM principals p LEFT JOIN accounts a ON a.owner=p.id LEFT JOIN domains d ON d.id=a.domain
WHERE a.id IS NULL OR (a.active=1 AND d.active=1);
CREATE UNIQUE INDEX accounts_owner ON accounts(owner);
CREATE INDEX sessions_principal ON sessions(principal);
CREATE INDEX mailboxes_account ON mailboxes(account);
PRAGMA user_version=1;
