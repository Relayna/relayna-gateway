-- A management grant is independent of owner monitoring and project membership.
CREATE TABLE service_management_grants (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    tenant_id uuid NOT NULL,
    client_id uuid NOT NULL,
    object_id uuid NOT NULL,
    service_name text NOT NULL REFERENCES service_registrations(name) ON DELETE CASCADE,
    project_id uuid NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    limits jsonb,
    UNIQUE (tenant_id, client_id, object_id, service_name)
);

ALTER TABLE api_keys
    ADD COLUMN management_grant_id uuid REFERENCES service_management_grants(id) ON DELETE SET NULL,
    -- Keep the service pinned even for policy lookups racing grant deletion.
    ADD COLUMN managed_service text,
    ADD COLUMN management_disabled boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT managed_key_boundary CHECK (
        (management_grant_id IS NULL AND managed_service IS NULL AND NOT management_disabled)
        OR (managed_service IS NOT NULL AND owner_type = 'project' AND expires_at IS NOT NULL
            AND (management_grant_id IS NOT NULL OR revoked_at IS NOT NULL))
    );

CREATE INDEX api_keys_management_grant_idx ON api_keys (management_grant_id)
    WHERE management_grant_id IS NOT NULL;

-- A deleted grant must never turn its credentials into ordinary project keys.
-- This also covers service deletion, including a later reuse of its name.
CREATE FUNCTION revoke_management_grant_keys() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE api_keys SET disabled = true, revoked_at = now(), updated_at = now()
    WHERE management_grant_id = OLD.id AND revoked_at IS NULL;
    RETURN OLD;
END;
$$;

CREATE TRIGGER revoke_management_grant_keys BEFORE DELETE ON service_management_grants
    FOR EACH ROW EXECUTE FUNCTION revoke_management_grant_keys();

-- Retain the grant identifier and identity snapshot beyond grant deletion.
ALTER TABLE audit_events
    ADD COLUMN actor_management_grant_id uuid,
    DROP CONSTRAINT audit_events_actor_check,
    ADD CONSTRAINT audit_events_actor_check CHECK (
        num_nonnulls(actor_token_id, actor_member_id, actor_management_grant_id) = 1
    );
