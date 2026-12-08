ALTER TABLE entries ADD COLUMN internal_offset_minutes INTEGER NOT NULL DEFAULT 0
    CHECK(internal_offset_minutes BETWEEN -1439 AND 1439);
