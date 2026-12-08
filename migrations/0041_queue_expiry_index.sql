CREATE INDEX IF NOT EXISTS delivery_pending_expiry
    ON delivery_queue(state,expires) WHERE state='pending';
PRAGMA user_version=41;
