-- A disabled connection retains ownership. Removing the connection must never
-- implicitly redirect traffic to a different upstream.
CREATE TABLE provider_route_takeovers (
    route text PRIMARY KEY CHECK (route IN
        ('/v1/responses', '/v1/messages', '/v1/chat/completions', '/v1/embeddings')),
    provider_id uuid NOT NULL REFERENCES provider_configs(id) ON DELETE RESTRICT,
    revision uuid NOT NULL,
    fallback_when_disabled boolean NOT NULL DEFAULT false
);
