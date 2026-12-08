-- One address namespace per domain for both primary addresses and aliases.
CREATE UNIQUE INDEX accounts_domain_id ON accounts(domain,id);
CREATE TABLE local_addresses (
    domain INTEGER NOT NULL,
    local TEXT NOT NULL,
    account INTEGER NOT NULL,
    PRIMARY KEY(domain,local),
    FOREIGN KEY(domain,account) REFERENCES accounts(domain,id) ON DELETE CASCADE
);
INSERT INTO local_addresses(domain,local,account) SELECT domain,local,id FROM accounts;
CREATE TRIGGER register_primary_address AFTER INSERT ON accounts BEGIN
    INSERT INTO local_addresses(domain,local,account) VALUES(NEW.domain,NEW.local,NEW.id);
END;
PRAGMA user_version=2;
