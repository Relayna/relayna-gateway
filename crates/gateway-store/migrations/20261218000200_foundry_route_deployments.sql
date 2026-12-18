-- Keep a selected deployment pinned across edits and deletes. Its enabled flag
-- remains independently mutable, like the parent connection's enabled flag.
ALTER TABLE service_registrations ADD UNIQUE (name, foundry);
ALTER TABLE provider_route_takeovers
    ADD COLUMN deployment_service text,
    ADD COLUMN deployment_binding jsonb,
    ADD CONSTRAINT pinned_deployment FOREIGN KEY (deployment_service, deployment_binding)
        REFERENCES service_registrations (name, foundry) MATCH FULL ON DELETE RESTRICT,
    ADD CHECK (deployment_binding IS NULL OR
        (deployment_binding->>'mode' = 'model_deployment'
         AND (deployment_binding->>'provider_id')::uuid = provider_id));
