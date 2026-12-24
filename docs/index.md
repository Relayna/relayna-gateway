<div class="brand-banner">
  <img class="brand-light" src="assets/brand/banners/relayna-gateway-wide-light.svg" alt="relayna Gateway — Route intelligence. Keep control.">
  <img class="brand-dark" src="assets/brand/banners/relayna-gateway-wide-dark.svg" alt="relayna Gateway — Route intelligence. Keep control.">
</div>

# Relayna Gateway

**Route intelligence. Keep control.**

Relayna Gateway is the Rust control plane and proxy for Relayna AI traffic. It gives external clients, SDKs, Studio, and Relayna workers a single governed API surface for model access instead of exposing provider credentials directly.

The gateway validates Relayna virtual keys, enforces policy, forwards OpenAI-compatible traffic to LiteLLM or direct providers, records usage events, and exposes an operator admin portal from the same binary.

[What's new in 1.13.0](releases.md) · [Upgrade safely](deployment.md#upgrade-to-1130) · [Connect a managed identity](operations/management-client.md) · [Review capture settings](operations/request-log.md#set-a-capture-policy)

## Start with a task

These guides follow [Gateway v1.13.0](releases.md).
See the [release benchmarks](benchmarks/v1.13.0.md).
The [console tour](v1.0.0.md) shows the workspaces introduced in 1.0.

| Goal | Guide | Checkpoint |
| --- | --- | --- |
| Explore without credentials | [Run the local preview](operations/investigate-request.md#reproduce-the-example) | The console identifies the data as synthetic. |
| Run the binary | [Start a disposable Gateway](getting-started.md#run-a-disposable-local-gateway) | The control listener returns `ready`. |
| Explain a failed call | [Trace an alert in the console](operations/investigate-request.md#follow-an-alert) or [query the same record](operations/investigate-request.md#check-the-same-record-from-a-terminal) | Identify the client status, failure stage and upstream evidence. |
| Give an application access | [First admin setup](admin-portal.md#first-time-admin-setup-manual) | Test the key's policy before sending traffic. |
| Automate project and key provisioning | [Connect a managed identity](operations/management-client.md) or [import OpenAPI](assets/api/management-v1.yaml) | A permitted service is visible and an unapproved lookup is denied. |
| Delegate access to another app | [Create a management grant](operations/service-management.md) | The approved tenant, client and principal IDs match the workload. |
| Inspect a response | [Request log](operations/request-log.md) | The correct project and time range show the completed call. |
| Change providers for one API | [Assign a route owner](admin-portal.md#give-a-connection-exclusive-ownership-of-an-inference-route) | Verify the owner in Usage with a permitted key and check that a denied key stays blocked. |
| Classify an image | [Send inline assets to Decision 1.1](azure-foundry.md#send-an-image-to-microsoft-decision-11) | The registered service returns the named answer. |
| Run a task | [Register an SDK service](relayna-task-services.md) | Follow an accepted ID to terminal status, result and Gateway usage. |
| Enable Relayna Bridge | [Check the SDK profile and select transports](relayna-task-services.md#configure-bridge-in-the-admin-ui) | The owner can resume a task. Another user with the same key cannot read it. |

Gateway handles access and metering. The [SDK](https://github.com/Relayna/relayna-sdk)
runs the worker and [Studio](https://github.com/Relayna/relayna-studio) helps
you investigate tasks. The [portable services preview](relayna-task-services.md#portable-services-preview)
covers Spooltail and RabbitMQ with Redis. See the [Relayna component map](https://github.com/Relayna/relayna)
for the full local stack.

## What Runs

- Proxy listener for OpenAI-compatible traffic, including `POST /v1/chat/completions` and `POST /v1/responses`.
- Registered service wildcard routes under `/services/<service-name>/*`, with per-service allowed method controls.
- Private control listener for operational and admin APIs under `/admin-ui/*`,
  owner monitoring under `/owner/v1` and provisioning under `/management/v1`.
- PostgreSQL-backed projects, virtual keys, route policies, service links,
  usage records, services, operator tokens, portal members, browser sessions,
  and managed-identity bindings.
- Redis-backed request rate-limit, token rate-limit, budget, and reservation
  state, with budget counters rehydrated from PostgreSQL usage records.
- Embedded Admin UI 4.0 for Monitor, Discover, and Govern workflows across
  project-first keys, services, usage, health, audit, and policy operations.

## Runtime Requirements

- PostgreSQL 14 or newer.
- Redis 6 or newer.
- Registered services, inference providers or both. [LiteLLM is optional](getting-started.md#configure-upstream-access).
- A secure operator workflow for the first bootstrap token, either seeded from
  `GATEWAY_ADMIN_TOKEN` on a fresh database or generated and printed once.

## Documentation Map

- [Architecture](architecture.md) explains the request path, crate ownership, data stores, and trust boundaries.
- [Database](database.md) documents the PostgreSQL schema, required records,
  endpoint-level usage metadata, keys, and operational data.
- [Redis Keys](redis.md) documents rate-limit, budget, and reservation keys used in Redis.
- [Getting Started](getting-started.md) covers local stores, listener addresses, optional upstreams and startup.
- [Authentication Profiles](operations/authentication-profiles.md) provides illustrated setup
  for Entra + key and key-only profiles, searchable key assignments and troubleshooting.
- [Admin Portal](admin-portal.md) covers the embedded operator console.
- The [provisioning client guide](operations/management-client.md) covers application roles,
  token acquisition, project links, key custody and retries.
- [Service management](operations/service-management.md) covers Entra setup
  and administrator grants for provisioning.
- [Request log](operations/request-log.md) covers capture, preview access,
  retention and audited reveal.
- [OpenAPI Service Pricing](openapi-service-pricing.md) explains registered
  service discovery, endpoint billing, multipart selectors, and budget rules.
- [Current Feature Highlights](current-features.md) covers recent changes and
  links to the [historical 1.0 console tour](v1.0.0.md).
- [Entra Portal and Service-owner Monitoring](operations/entra-portal-and-owner-monitoring.md)
  covers browser OIDC, member approval, service assignments, managed
  identities, and local development personas.
- [LiteLLM Passthrough](litellm-passthrough.md) covers wildcard passthrough,
  canonical route modes, credential translation, `/ui` exposure, and browser
  access constraints.
- [WebSocket Transport](websocket-transport.md) explains service and caller-owned
  LiteLLM socket setup, governance boundaries, limits and rollout.
- [Entra ID Auth](entra-id-auth.md) explains the opt-in Microsoft Entra ID
  front-door authorization mode for provider traffic.
- [Entra Authorization Debug Mode](operations/entra-authorization-debug.md)
  explains the temporary structured decision trail for Entra tokens, trusted
  Apigee identity, portal OIDC, and cookie sessions.
- [Apigee Gateway Path](apigee-gateway-path.md) explains the Apigee JWT
  revalidation and trusted signed-header patterns in front of Relayna Gateway.
- [Guardrails](guardrails.md) covers catalog setup, global runtime config, and per-key overrides.
- [Provider Intelligence](provider-intelligence.md) covers routing strategies,
  fallback, circuit breakers, debug bundles, and service import rollback.
- [Deployment](deployment.md) covers Docker and Kubernetes.
- [Operations](operations.md) covers readiness, logs, metrics, secrets, and releases.
