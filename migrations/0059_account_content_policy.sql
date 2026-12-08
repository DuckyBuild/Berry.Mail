CREATE TABLE IF NOT EXISTS account_content_policy (
    account INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    threshold INTEGER NOT NULL CHECK(typeof(threshold) = 'integer' AND threshold BETWEEN 1 AND 3)
);
