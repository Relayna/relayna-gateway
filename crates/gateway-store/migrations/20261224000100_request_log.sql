-- No change to Traffic/Usage, no backfill from untrusted correlation IDs.
CREATE TABLE request_log_settings (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    revision bigint NOT NULL DEFAULT 1 CHECK (revision > 0),
    visible_from bigint NOT NULL DEFAULT 1 CHECK (visible_from <= revision),
    settings jsonb CHECK (settings IS NOT NULL OR revision = 1),
    updated_at timestamptz NOT NULL DEFAULT now()
);
INSERT INTO request_log_settings DEFAULT VALUES;

-- The two halves expire and are authorized independently. Expiry retains
-- only availability metadata until the parent Traffic record is removed.
CREATE TABLE request_log_parts (
    traffic_id uuid NOT NULL REFERENCES request_traffic(id) ON DELETE CASCADE,
    side text NOT NULL CHECK (side IN ('request','response')),
    revision bigint NOT NULL,
    format text NOT NULL CHECK (format IN ('json','text','sse','binary')),
    source_bytes bigint NOT NULL CHECK (source_bytes >= 0),
    state text NOT NULL CHECK (state IN ('disabled','not_captured','unavailable','redacted','partial','expired')),
    reason text,
    summary jsonb,
    preview jsonb,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (traffic_id,side),
    CHECK ((preview IS NOT NULL) = (state IN ('redacted','partial')))
);
CREATE INDEX request_log_expiry_idx ON request_log_parts (expires_at) WHERE preview IS NOT NULL;

-- A preview query never needs to read this table's ciphertext column. The
-- decryption keys are mounted separately, never stored with the database.
CREATE TABLE request_log_originals (
    traffic_id uuid NOT NULL,
    side text NOT NULL,
    key_id text NOT NULL,
    ciphertext bytea NOT NULL,
    expires_at timestamptz NOT NULL,
    PRIMARY KEY (traffic_id,side),
    FOREIGN KEY (traffic_id,side) REFERENCES request_log_parts(traffic_id,side) ON DELETE CASCADE
);
CREATE INDEX request_log_originals_expiry_idx ON request_log_originals(expires_at);
