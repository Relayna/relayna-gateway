ALTER TABLE provider_configs
    ADD COLUMN service_name text,
    DROP CONSTRAINT provider_configs_provider_check,
    ADD CONSTRAINT provider_configs_provider_check CHECK (
        provider IN ('litellm', 'internal-service', 'azure-foundry', 'openai-compatible',
            'anthropic', 'vllm', 'sglang', 'ollama')
    ),
    ADD CONSTRAINT provider_configs_service_kind_check CHECK (
        CASE WHEN provider IN ('vllm', 'sglang', 'ollama') THEN service_name IS NOT NULL
             WHEN provider = 'litellm' THEN true
             ELSE service_name IS NULL END
    ),
    ADD CONSTRAINT provider_configs_service_binding_key UNIQUE (id, service_name);

DROP INDEX provider_configs_one_enabled_litellm_idx;
CREATE UNIQUE INDEX provider_configs_one_enabled_litellm_idx ON provider_configs (provider)
    WHERE provider = 'litellm' AND enabled AND service_name IS NULL;

ALTER TABLE service_registrations
    ADD COLUMN provider_config_id uuid UNIQUE,
    ADD CONSTRAINT service_registrations_provider_binding_fkey
        FOREIGN KEY (provider_config_id, name) REFERENCES provider_configs (id, service_name) ON DELETE CASCADE,
    ADD CONSTRAINT service_registrations_provider_route_check
        CHECK (provider_config_id IS NULL OR route_pattern = '/services/' || name || '/*');

CREATE VIEW effective_service_registrations AS
SELECT s.name, s.project_id, s.studio_service_id, s.route_pattern,
    COALESCE(p.base_url, s.upstream_base_url) AS upstream_base_url,
    s.health_check_path, s.health_check_method, COALESCE(p.enabled, s.enabled) AS enabled,
    s.allowed_methods, s.timeout_ms, s.max_body_bytes, s.cost_mode, s.estimated_cost_usd,
    s.pricing_rules, s.openapi_source_path, s.openapi_schema_hash, s.openapi_synced_at,
    s.openapi_endpoints, s.endpoint_pricing_rules,
    COALESCE(p.credential_secret, s.credential_secret) AS credential_secret,
    s.fallback_services, s.source, s.sync_status, s.last_synced_at,
    CASE WHEN p.id IS NULL THEN s.disabled_at WHEN NOT p.enabled THEN p.updated_at END AS disabled_at,
    s.created_at, COALESCE(p.updated_at, s.updated_at) AS updated_at, s.access, s.foundry,
    s.provider_config_id, p.provider AS connection_kind, p.credential_header_mode,
    p.credential_header_name, p.credential_header_value_format
FROM service_registrations s
LEFT JOIN provider_configs p ON p.id = s.provider_config_id;


CREATE FUNCTION ensure_provider_service_namespace_available() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.provider_config_id IS NULL AND EXISTS (
        SELECT 1 FROM service_registrations s
        WHERE s.provider_config_id IS NOT NULL
            AND (NEW.route_pattern = '/services/' || s.name
                OR starts_with(NEW.route_pattern, '/services/' || s.name || '/'))
    ) THEN
        RAISE unique_violation USING MESSAGE = 'service route belongs to a provider';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER service_registrations_provider_namespace
    BEFORE INSERT OR UPDATE OF route_pattern ON service_registrations
    FOR EACH ROW EXECUTE FUNCTION ensure_provider_service_namespace_available();
