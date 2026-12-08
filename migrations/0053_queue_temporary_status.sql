ALTER TABLE delivery_queue RENAME COLUMN failure_status TO previous_failure_status;
ALTER TABLE delivery_queue ADD COLUMN failure_status TEXT CHECK (
    failure_status IS NULL OR (
        failure_status GLOB '[45].[0-9]*.[0-9]*'
        AND failure_status NOT GLOB '*[^0-9.]*'
        AND length(failure_status) - length(replace(failure_status, '.', '')) = 2
        AND length(failure_status) BETWEEN 5 AND 9
    )
);
UPDATE delivery_queue SET failure_status=previous_failure_status WHERE previous_failure_status IS NOT NULL;
ALTER TABLE delivery_queue DROP COLUMN previous_failure_status;
