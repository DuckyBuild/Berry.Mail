CREATE TABLE app_passwords (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    principal INTEGER NOT NULL REFERENCES principals(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    digest BLOB NOT NULL UNIQUE,
    created INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX app_password_owner ON app_passwords(principal);
ALTER TABLE sessions ADD COLUMN app_password INTEGER REFERENCES app_passwords(id) ON DELETE CASCADE;
CREATE INDEX session_app_password ON sessions(app_password) WHERE app_password IS NOT NULL;
