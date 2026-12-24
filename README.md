<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/banners/relayna-gateway-wide-dark.svg">
  <img src="docs/assets/brand/banners/relayna-gateway-wide-light.svg" alt="relayna Gateway — Route intelligence. Keep control." width="1600">
</picture>

# Relayna Gateway

**Route intelligence. Keep control.**

The Rust proxy and control plane for AI traffic. Authenticate callers, apply policy, route to LiteLLM, direct providers or registered services, and inspect usage and live traffic from one operator console.

Relayna remains the task execution runtime. Gateway provides the governed connection to model and service access, with OpenAI and Anthropic endpoints, HTTP streaming, and opt-in WebSocket transport.

[Get started](docs/getting-started.md) · [Documentation](https://relayna.github.io/relayna-gateway/) · [Admin console](docs/admin-portal.md) · [Deploy](docs/deployment.md) · [Benchmarks](docs/benchmarks/index.md)

## Choose your first task

These workflows target [Gateway v1.13.0](docs/releases.md).
Run repository commands from the root of this checkout.

| I want to… | Start here |
| --- | --- |
| See the console without credentials | [Preview the console](#preview-the-console) |
| Verify a local Gateway | [Start empty stores and check readiness](docs/getting-started.md#run-a-disposable-local-gateway) |
| Provision projects and keys from another application | [Connect a managed identity](docs/operations/management-client.md) or import the [OpenAPI contract](docs/assets/api/management-v1.yaml) |
| Authorize a provisioning workload | [Configure Entra roles and a management grant](docs/operations/service-management.md) |
| Inspect an LLM or service response | [Use Request log and review capture settings](docs/operations/request-log.md) |
| Investigate a failed call | [Follow one 403 in the console and with curl](docs/operations/investigate-request.md) |
| Connect an application | [Choose providers](docs/getting-started.md#configure-upstream-access) and [scope a virtual key](docs/admin-portal.md#first-time-admin-setup-manual) |
| Submit a task through Gateway | [Register an SDK service](docs/relayna-task-services.md) and [read the terminal result](docs/relayna-task-services.md#global-task-api) |
| Restrict task updates to their owner | [Set up Relayna Bridge](docs/relayna-task-services.md#register-a-relayna-bridge) and [test both backends](tests/bridge/README.md) |

## Understand the gateway

```mermaid
flowchart LR
  Clients[Applications · Model SDKs] --> Gateway[Relayna Gateway]
  Gateway --> Models[LiteLLM · Direct providers]
  Gateway --> Services[Registered services]
  Gateway --> State[PostgreSQL · Redis]
  Operators[Admins · Resource owners] --> Console[Operator console]
  Console --> Gateway
  Provisioners[Provisioning apps] --> Management[Private management API]
  Management --> Gateway
```

| Monitor | Discover | Govern |
| --- | --- | --- |
| Live HTTP/SSE requests and WebSocket sessions | Projects and shared services | Virtual keys and authentication profiles |
| Usage, cost and request investigations | Providers, routes and service imports | Policy layers, guardrails and budgets |
| Buffer occupancy, latency and fleet coverage | OpenAPI endpoints and pricing | People, workload identities and audit |

The console uses charts, capacity meters, ranked comparisons and configuration flows. Current observations, recorded history and saved configuration stay distinct; missing or stale data never becomes a healthy zero. Admin and Owner workspaces share the same design while preserving resource scope.

See [gateway monitoring](docs/operations/gateway-monitoring.md), [Traffic](docs/operations/traffic-monitor.md),
[Request log](docs/operations/request-log.md) and [the console guide](docs/admin-portal.md).

## Start locally

Gateway needs PostgreSQL 14+ and Redis 6+. The [disposable startup check](docs/getting-started.md#run-a-disposable-local-gateway) uses Docker, private loopback ports and no upstream. For a development instance you can sign in to, [configure your stores and start Gateway](docs/getting-started.md#start-postgresql). The examples below use these listener addresses.

| Listener | Development URL |
| --- | --- |
| Operator console | `http://127.0.0.1:8081/admin-ui` |
| Readiness | `http://127.0.0.1:8081/admin-ui/readyz` |
| Prometheus metrics | `http://127.0.0.1:8081/admin-ui/metrics` |
| OpenAI-compatible proxy | `http://127.0.0.1:8080/v1/chat/completions` |

On a fresh database, `GATEWAY_ADMIN_TOKEN` can seed a bootstrap operator token. Otherwise Gateway generates and prints one once. Store it securely; later environment changes do not rotate an existing token. Microsoft Entra browser sign-in and exact resource memberships support day-to-day operator access. See [authentication setup](docs/operations/entra-portal-and-owner-monitoring.md).

For the full local development environment with synthetic personas, use [`deploy/local/README.md`](deploy/local/README.md).

### Preview the console

Use Node.js 24.22.1+ on 24.x or 26.12.1+ on 26.x. The loopback-only fixture
serves the checked-in console and synthetic records without a build.

```bash
node tests/fixtures/admin-ui-design-preview.mjs --port 22267
```

Open `http://127.0.0.1:22267/admin-ui`. Look for **Design preview** above
**Overview**. Choose **View reliability** for **catalog-search** and
[trace the failure](docs/operations/investigate-request.md). The fixture is
read-only. Never enter credentials. Press Ctrl+C to stop it.

The fixture accepts only GET requests. Request log search and inspection
use POST. To test them, run a [disposable Gateway](docs/getting-started.md#run-a-disposable-local-gateway)
and send synthetic traffic after reviewing [capture settings](docs/operations/request-log.md#set-a-capture-policy).

[![Gateway v1.9.0 Overview showing the catalog-search alert and View reliability action](docs/assets/screenshots/v1.9.0/overview.png)](docs/operations/investigate-request.md)

*Gateway v1.9.0 with synthetic data. The alert summarizes recorded errors.
Use the running Gateway's readiness endpoint to check its stores.*

## Deploy and operate

Build this source checkout, including its checked-in console assets:

```bash
docker build -t relayna-gateway:local .
```

Use the [Docker and Kubernetes deployment guide](docs/deployment.md) for secrets, database migrations, listener exposure and upgrades. Keep the control listener behind appropriate network and identity controls.

- [Operations](docs/operations.md): readiness, logs, secrets, limits and budget recovery.
- [LiteLLM passthrough](docs/litellm-passthrough.md): canonical route modes, caller credentials and dashboard exposure.
- [WebSocket transport](docs/websocket-transport.md): registered-service and caller-owned sessions, limits and ownership boundaries.
- [OpenAPI pricing](docs/openapi-service-pricing.md): discovery, endpoint billing, body selectors and historical reporting costs.
- [Authentication profiles](docs/operations/authentication-profiles.md): Entra + key and key-only assignments.
- [Azure Foundry](docs/azure-foundry.md) and [Accessa channels](docs/accessa-channels.md): service integrations.

Provider keys, operator tokens, virtual keys, Studio credentials and request prompts must stay out of source control, screenshots and logs.

## Relayna integration

The [Relayna SDK](https://github.com/Relayna/relayna-sdk) publishes tasks
and runs workers. The [portable services preview](docs/relayna-task-services.md#portable-services-preview)
uses the same Gateway API for standard, interactive and conversational
services on [Spooltail](https://github.com/Relayna/relayna-spooltail) or RabbitMQ with Redis.
[Studio](https://github.com/Relayna/relayna-studio) lets operators investigate
task history. For the full stack, see the [Relayna component map](https://github.com/Relayna/relayna)
and [deployment profiles](https://github.com/Relayna/relayna-deploy).

[Register a Relayna task service](docs/relayna-task-services.md) to submit and cancel tasks, retrieve terminal results and usage, and resume SDK event streams through Gateway.

## Repository map

| Path | Responsibility |
| --- | --- |
| `crates/gateway-api` | Axum APIs, readiness, admin console and startup |
| `crates/gateway-core` | Framework-independent authentication, policy, routing, budgets and usage |
| `crates/gateway-proxy` | Pingora forwarding, credentials, streaming and cancellation |
| `crates/gateway-store` | PostgreSQL persistence and Redis state |
| `crates/gateway-telemetry` | Logs, traces, Prometheus and runtime observations |
| `deploy` | Local and Kubernetes deployment examples |
| `docs` | Architecture and operational guides |
| `tests` / `benches` | Integration, UI and release benchmark harnesses |

Read [the architecture](docs/architecture.md) and [contributor guide](AGENTS.md) before changing behavior.

## Verify changes

For documentation, install `mkdocs-material` in a Python virtual environment
and run `make docs-check` and `make metadata-check`. For UI or runtime work,
install UI dependencies with `npm ci` and follow the applicable checks in
[AGENTS.md](AGENTS.md).

```bash
npm run build:admin-ui
npm test
npm run typecheck:admin-ui
npm run test:react:coverage
make verify
make docs-check
make metadata-check
```

The Rust verification helper runs formatting, workspace Clippy/tests and the required dependency/security checks. See [AGENTS.md](AGENTS.md) for database fixtures and the version-bump benchmark requirements.

## Releases and performance evidence

Version **1.13.0** adds [managed identity provisioning](docs/operations/management-client.md)
on the private control listener and [Request log](docs/operations/request-log.md)
for completed LLM and service calls. Redacted previews are enabled by
default. [Review capture settings and upgrade every replica](docs/deployment.md#upgrade-to-1130)
before issuing managed keys. See the [release benchmarks](docs/benchmarks/v1.13.0.md).

Version **1.12.1** stops ordinary service uploads from consuming the token
allowance shared with model requests. [Investigate a 429](docs/operations/traffic-monitor.md#investigate-a-429)
or [choose which services to meter](docs/deployment.md#upgrade-to-1121).
See the [benchmark results](docs/benchmarks/v1.12.1.md).

Version **1.12.0** adds [Relayna Bridge](docs/relayna-task-services.md#register-a-relayna-bridge).
One service can expose portable HTTP tasks, SSE replay, WebSocket updates and
MCP Tasks. Gateway checks the verified user and tenant on every task request.
See the [upgrade steps](docs/deployment.md#upgrade-to-1120) and [benchmark results](docs/benchmarks/v1.12.0.md).

Version **1.11.1** fixes Azure's `no_content_length_header` error on
[Microsoft Decision requests](docs/azure-foundry.md#send-an-image-to-microsoft-decision-11).
Gateway sends the length of the final JSON after guardrail processing.
See the [upgrade steps](docs/deployment.md#upgrade-to-1111) and [benchmark results](docs/benchmarks/v1.11.1.md).

Version **1.11.0** lets administrators [assign a provider per route](docs/admin-portal.md#give-a-connection-exclusive-ownership-of-an-inference-route)
and enable [Responses WebSockets](docs/websocket-transport.md#managed-responses-takeover).
Microsoft Foundry connections now support model aliases and
[Decision 1.1 image requests](docs/azure-foundry.md#send-an-image-to-microsoft-decision-11).
See the [upgrade steps](docs/deployment.md#upgrade-to-1110) and [benchmark results](docs/benchmarks/v1.11.0.md).

Version **1.10.0** routes task interactions, validates conversation commands
on opted-in services and exposes per-revision worker usage. See the
[service guide](docs/relayna-task-services.md), [upgrade steps](docs/deployment.md#upgrade-to-1100)
and [benchmark results](docs/benchmarks/v1.10.0.md).

Version **1.9.1** reduces duplicate policy queries and releases buffered
request data earlier. See the [upgrade guide](docs/deployment.md#upgrade-to-191)
and [benchmark results](docs/benchmarks/v1.9.1.md).

Version **1.9.0** connects Overview alerts to request diagnostics and adds
project shortcuts for key creation and customer reporting. It also checks the
last bytes of guarded streams and restricts how other sites can embed Gateway
Admin. See the [upgrade guide](docs/deployment.md#upgrade-to-190) and
[benchmark results](docs/benchmarks/v1.9.0.md).

Version **1.8.0** adds native OpenAI and Anthropic connections, namespaced
provider routes, Gateway customer usage, and the global task and artifact APIs.
See the [upgrade guide](docs/deployment.md#upgrade-to-180) and
[benchmark results](docs/benchmarks/v1.8.0.md).

Version **1.7.1** makes the [endpoint Entra audience optional](docs/accessa-channels.md#endpoint-specific-entra-requirements).
See the [upgrade guide](docs/deployment.md#upgrade-to-171) and
[benchmark results](docs/benchmarks/v1.7.1.md).

Version **1.7.0** adds [Accessa Phase 1 routing](docs/accessa-channels.md#register-a-channel)
and optional Entra profile audiences. See the [upgrade guide](docs/deployment.md#upgrade-to-170)
and [benchmark results](docs/benchmarks/v1.7.0.md).

Version **1.6.0** adds [LiteLLM audio transcription controls](docs/litellm-passthrough.md#audio-transcriptions)
in the Admin UI. See the [upgrade guide](docs/deployment.md#upgrade-to-160)
and [benchmark results](docs/benchmarks/v1.6.0.md).

Version **1.5.0** adds [bounded waiting for upload bursts](docs/operations.md#waiting-for-upload-capacity)
and corrects HTTP/1.1 framing for buffered requests eligible for guardrail rewrites.
See the [upgrade guide](docs/deployment.md#upgrade-to-150) and
[versioned benchmarks](docs/benchmarks/v1.5.0.md).

Version **1.4.0** adds [Managed Identity project and virtual-key discovery](docs/operations/entra-portal-and-owner-monitoring.md#discover-projects-keys-and-usage-with-a-bearer-token).
Approved apps discover exact authorized projects, list safe current key metadata,
and retrieve usage with returned UUIDs. Portal responses and PostgreSQL/Redis
state stay compatible. The [1.4.0 validation record](docs/benchmarks/v1.4.0.md)
contains 263 audited native resource trials, a controlled comparison and
immutable evidence. Final-head CI and required reviews remain merge gates.

Version **1.3.0** adds [LiteLLM customer usage and costs](docs/litellm-customer-usage.md):
paginated customer IDs, exact lookup and streaming CSV export for mapped
LiteLLM credentials, including Gateway-managed requests. Customer data stays in
LiteLLM and is read on demand. No database or Redis migration is required.
The [1.3.0 validation record](docs/benchmarks/v1.3.0.md) tracks the fresh release
benchmarks; publication remains gated on their completion.

[v1.2.0 validation](docs/benchmarks/v1.2.0.md) · [v1.0.2 validation](docs/benchmarks/v1.0.2.md) · [v1.0.1 validation](docs/benchmarks/v1.0.1.md) · [v1.0.0 validation](docs/benchmarks/v1.0.0.md) · [v0.1.49 baseline](docs/benchmarks/v0.1.49.md) · [Benchmark history](docs/benchmarks/index.md) · [Release notes](docs/releases.md) · [Changelog](CHANGELOG.md) · [Upgrade guide](docs/deployment.md)

Version **1.2.0** adds bounded authentication with reusable secret proofs and
optional size-aware/elastic body admission, alongside request-analysis,
storage and connection reuse. Current key state remains checked per request;
body-byte and upstream limits bound distinct resources. See the
[upgrade guide](docs/deployment.md#upgrade-to-120) for source limits, Linux dump
protection and opt-in configuration. Its fresh release validation must complete
before publication; the earlier PR comparisons cover different runtime commits.

Version **1.0.2** prepares the runtime image remediation for issue #149 with a
digest-pinned Debian 13 Distroless image, runtime-image functional checks and
all-disposition High/Critical image gates. Public contracts and data formats
remain supported. The owner waived benchmark completion for this release;
see the [validation record](docs/benchmarks/v1.0.2.md) and
[upgrade guidance](docs/deployment.md#upgrade-to-102).

Version **1.0.1** refreshes console typography and monitoring readability and updates the proxy/compression dependencies. Its [native amd64 validation](docs/benchmarks/v1.0.1.md) records 212 fresh-pod trials across all six body sizes, audited results and retained evidence. Version **1.0.0** brings scalable all-project Usage, protocol-aware Traffic, live gateway capacity, and an expanded operator console. Follow the [historical 1.0 console tour](docs/v1.0.0.md) and [1.0 upgrade guide](docs/deployment.md#upgrade-to-100) for migrations, PostgreSQL connection sizing, and rollout. The major version preserves the released v0.1.49 proxy and accounting contracts.

New versions require fresh native body-admission benchmarks. Short synthetic UI or protocol checks do not establish production capacity; use the [benchmark methodology](benches/body-admission/README.md) and retain failed as well as completed observations.

The [v1.0.2 owner waiver](docs/benchmarks/v1.0.2.md) is specific to that release
and does not change the default benchmark policy for future versions.
