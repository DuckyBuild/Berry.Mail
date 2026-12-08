CREATE TABLE delivery_queue(
    id INTEGER PRIMARY KEY,
    owner INTEGER NOT NULL REFERENCES principals,
    original TEXT NOT NULL REFERENCES originals,
    sender TEXT NOT NULL,
    recipient TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','sending','delivered','failed','cancelled')),
    attempts INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL DEFAULT(unixepoch()),
    expires INTEGER NOT NULL DEFAULT(unixepoch()+432000),
    due INTEGER NOT NULL DEFAULT(unixepoch()),
    last_code INTEGER,
    reported INTEGER NOT NULL DEFAULT 0,
    report_due INTEGER NOT NULL DEFAULT 0,
    UNIQUE(original,recipient)
);
CREATE INDEX delivery_due ON delivery_queue(state,due,id);
PRAGMA user_version=3;
