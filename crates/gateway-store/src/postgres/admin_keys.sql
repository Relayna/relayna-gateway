SELECT
    k.id,
    k.owner_type,
    k.project_id,
    CASE WHEN k.managed_service IS NOT NULL OR k.managed_inherit IS NOT NULL THEN
        jsonb_build_object(
            'id', COALESCE(k.management_grant_id, issuance.actor_management_grant_id),
            'client_id', COALESCE(g.client_id::text, issuance.client_id),
            'service_name', k.managed_service,
            'deleted', k.management_grant_id IS NULL
        )
    END AS issuing_grant,
    k.key_prefix,
    k.name,
    (k.disabled OR k.management_disabled) AS disabled,
    k.revoked_at,
    k.expires_at,
    k.rotation_due_at,
    k.last_used_at,
    k.created_at,
    k.updated_at,
    COALESCE(
        ARRAY(
            SELECT service_name
            FROM key_service_links
            WHERE key_id = k.id
            ORDER BY service_name
        ),
        ARRAY[]::text[]
    ) AS service_names,
    p.allowed_routes,
    p.allowed_models,
    p.allowed_providers,
    p.allowed_services,
    p.deny,
    p.rpm_limit,
    p.tpm_limit,
    p.daily_budget_usd,
    p.monthly_budget_usd,
    p.allow_streaming,
    p.allow_tools,
    p.max_requests_per_day,
    p.max_tokens_per_day,
    p.max_cost_per_request,
    p.max_input_tokens_per_request,
    p.max_output_tokens_per_request,
    p.allowed_hours_utc,
    p.unused_key_auto_disable_after_days,
    p.max_request_body_bytes,
    p.max_response_body_bytes,
    p.max_stream_duration_seconds,
    p.max_sse_event_bytes,
    p.max_tool_call_count,
    p.max_tool_schema_bytes,
    p.policy_version,
    COALESCE(gp.mandatory_guardrails, ARRAY[]::text[]) AS mandatory_guardrails,
    COALESCE(gp.optional_guardrails, ARRAY[]::text[]) AS optional_guardrails,
    COALESCE(gp.forbidden_guardrails, ARRAY[]::text[]) AS forbidden_guardrails,
    COALESCE(gp.guardrail_config_overrides, '{}'::jsonb) AS guardrail_config_overrides
FROM api_keys k
LEFT JOIN key_policies p ON p.key_id = k.id
LEFT JOIN key_guardrail_policies gp ON gp.key_id = k.id
LEFT JOIN service_management_grants g ON g.id = k.management_grant_id
-- Deletion clears the live foreign key. Only consult the indexed creation
-- event for orphaned managed keys, never infer an issuer from project scope.
LEFT JOIN LATERAL (
    SELECT actor_management_grant_id, after_json #>> '{principal,client_id}' AS client_id
    FROM audit_events
    WHERE k.management_grant_id IS NULL
      AND (k.managed_service IS NOT NULL OR k.managed_inherit IS NOT NULL)
      AND target_type = 'key' AND target_id = k.id::text
      AND action = 'management.keys:create' AND actor_management_grant_id IS NOT NULL
    ORDER BY created_at DESC
    LIMIT 1
) issuance ON true
