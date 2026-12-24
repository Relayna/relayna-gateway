-- Creation is historical metadata, independent of the current delegation.
-- Neither ID is a foreign key: revoking the grant must preserve attribution.
ALTER TABLE projects
    ADD COLUMN created_by_grant_id uuid,
    ADD COLUMN created_by_client_id uuid;

-- An existing project can be delegated later. Only creation proves origin.
UPDATE projects p
SET created_by_grant_id = a.actor_management_grant_id,
    created_by_client_id = (a.after_json #>> '{principal,client_id}')::uuid
FROM audit_events a
WHERE a.target_type = 'project' AND a.target_id = p.id::text
  AND a.action = 'management.projects:create'
  AND a.actor_management_grant_id IS NOT NULL;
