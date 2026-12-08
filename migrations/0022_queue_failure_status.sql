ALTER TABLE delivery_queue ADD COLUMN failure_status TEXT
    CHECK(failure_status IN ('5.0.0','5.4.7'));
