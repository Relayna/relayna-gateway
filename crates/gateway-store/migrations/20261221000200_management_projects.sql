-- A project grant is explicitly provisioned. Existing single-service grants
-- cannot create projects, change links, or acquire additional services.
ALTER TABLE service_management_grants
    ALTER COLUMN service_name DROP NOT NULL,
    ALTER COLUMN project_id DROP NOT NULL,
    ADD COLUMN max_projects integer,
    ADD CONSTRAINT management_grant_kind CHECK (
        (service_name IS NOT NULL AND project_id IS NOT NULL AND max_projects IS NULL)
        OR (service_name IS NULL AND project_id IS NULL AND max_projects IS NOT NULL AND max_projects > 0)
    );

CREATE UNIQUE INDEX management_project_principal
    ON service_management_grants (tenant_id, client_id, object_id) WHERE max_projects IS NOT NULL;

CREATE TABLE management_grant_services (
    grant_id uuid NOT NULL REFERENCES service_management_grants(id) ON DELETE CASCADE,
    service_name text NOT NULL REFERENCES service_registrations(name) ON DELETE CASCADE,
    PRIMARY KEY (grant_id, service_name)
);

ALTER TABLE projects
    ADD COLUMN management_grant_id uuid REFERENCES service_management_grants(id) ON DELETE SET NULL;
CREATE INDEX projects_management_grant_idx ON projects (management_grant_id)
    WHERE management_grant_id IS NOT NULL;

CREATE VIEW management_grant_details AS
SELECT g.*,
    ARRAY(SELECT service_name FROM management_grant_services WHERE grant_id=g.id ORDER BY service_name) AS service_names,
    ARRAY(SELECT id FROM projects WHERE management_grant_id=g.id ORDER BY id) AS project_ids
FROM service_management_grants g;

-- NULL preserves the single-service and ordinary key behavior. An explicit
-- empty set must stay empty even if the last service registration is deleted.
ALTER TABLE api_keys
    ADD COLUMN managed_inherit boolean,
    DROP CONSTRAINT managed_key_boundary,
    ADD CONSTRAINT managed_key_boundary CHECK (
        (management_grant_id IS NULL AND managed_service IS NULL AND managed_inherit IS NULL AND NOT management_disabled)
        OR (num_nonnulls(managed_service, managed_inherit) = 1 AND owner_type = 'project'
            AND expires_at IS NOT NULL AND (management_grant_id IS NOT NULL OR revoked_at IS NOT NULL))
    );

CREATE VIEW management_key_services AS
SELECT k.id AS key_id, s.service_name
FROM api_keys k
JOIN projects p ON p.id = k.project_id AND p.management_grant_id = k.management_grant_id
JOIN project_service_links s ON s.project_id = p.id
JOIN management_grant_services a ON a.grant_id = k.management_grant_id AND a.service_name = s.service_name
WHERE k.managed_inherit
UNION ALL
SELECT k.id, s.service_name
FROM api_keys k
JOIN projects p ON p.id = k.project_id AND p.management_grant_id = k.management_grant_id
JOIN key_service_links s ON s.key_id = k.id
JOIN management_grant_services a ON a.grant_id = k.management_grant_id AND a.service_name = s.service_name
WHERE NOT k.managed_inherit;

CREATE VIEW management_key_details AS
SELECT k.id, k.management_grant_id, k.project_id, k.name, k.key_prefix,
    k.disabled OR k.management_disabled AS disabled, k.expires_at, k.revoked_at,
    k.managed_inherit,
    CASE WHEN k.managed_service IS NOT NULL THEN ARRAY[k.managed_service]
         ELSE ARRAY(SELECT service_name FROM management_key_services
                    WHERE key_id = k.id ORDER BY service_name) END AS service_names
FROM api_keys k WHERE k.management_grant_id IS NOT NULL;

CREATE VIEW management_project_details AS
SELECT p.*, ARRAY(
    SELECT l.service_name FROM project_service_links l
    JOIN management_grant_services a ON a.grant_id=p.management_grant_id AND a.service_name=l.service_name
    WHERE l.project_id=p.id ORDER BY l.service_name
) AS service_names
FROM projects p WHERE p.management_grant_id IS NOT NULL;
