CREATE TABLE IF NOT EXISTS backup_schedule (
    id INTEGER PRIMARY KEY CHECK(id=1),
    minute_utc INTEGER NOT NULL CHECK(minute_utc BETWEEN 0 AND 1439),
    retention_days INTEGER CHECK(retention_days BETWEEN 1 AND 4294967295)
) STRICT;
