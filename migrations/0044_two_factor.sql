CREATE TABLE IF NOT EXISTS two_factor (
    principal INTEGER PRIMARY KEY REFERENCES principals(id) ON DELETE CASCADE,
    secret TEXT NOT NULL,
    last_counter INTEGER NOT NULL CHECK(last_counter >= 0)
);
