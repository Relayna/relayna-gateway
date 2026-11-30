ALTER TABLE provider_configs
    DROP CONSTRAINT provider_configs_provider_check,
    ADD CONSTRAINT provider_configs_provider_check
        CHECK (provider IN ('litellm', 'internal-service', 'azure-foundry', 'openai-compatible', 'anthropic')),
    ADD CONSTRAINT provider_configs_native_credential_check
        CHECK (provider NOT IN ('openai-compatible', 'anthropic') OR
            (credential_secret IS NOT NULL AND length(trim(credential_secret)) > 0));

CREATE UNIQUE INDEX provider_configs_one_enabled_native_kind_idx
    ON provider_configs (provider)
    WHERE enabled AND provider IN ('openai-compatible', 'anthropic');
