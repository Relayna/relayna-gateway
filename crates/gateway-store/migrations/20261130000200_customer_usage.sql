ALTER TABLE usage_events ADD COLUMN customer_id text COLLATE "C";

CREATE INDEX usage_events_project_customer_idx
    ON usage_events (project_id, customer_id, created_at)
    WHERE customer_id IS NOT NULL;

CREATE INDEX usage_events_key_customer_idx
    ON usage_events (key_id, customer_id, created_at)
    WHERE customer_id IS NOT NULL;
