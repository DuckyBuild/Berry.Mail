CREATE TABLE IF NOT EXISTS queue_temporary_reply (
    job INTEGER PRIMARY KEY REFERENCES delivery_queue(id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (
        status GLOB '4.[0-9]*.[0-9]*' AND status NOT GLOB '*[^0-9.]*'
        AND length(status)-length(replace(status,'.',''))=2
        AND length(status) BETWEEN 5 AND 9
    )
);
INSERT OR IGNORE INTO queue_temporary_reply(job,status)
SELECT id,failure_status FROM delivery_queue WHERE last_code IS NOT NULL AND failure_status LIKE '4.%';
