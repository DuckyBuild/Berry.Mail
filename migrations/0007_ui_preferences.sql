CREATE TABLE ui_preferences (
    principal INTEGER PRIMARY KEY REFERENCES principals(id) ON DELETE CASCADE,
    locale TEXT NOT NULL
);
PRAGMA user_version=7;
