CREATE TABLE IF NOT EXISTS spam_content_policy (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    threshold INTEGER NOT NULL CHECK(threshold BETWEEN 1 AND 3)
);
INSERT OR IGNORE INTO spam_content_policy(id, threshold) VALUES(1, 1);
