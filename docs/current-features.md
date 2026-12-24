# Current Feature Highlights

## Managed provisioning and Request log (1.13.0)

A [provisioning application](operations/management-client.md) can discover
approved services, create projects, assign services and issue virtual keys.
Administrators can [edit an existing grant](operations/service-management.md#edit-a-grant-without-revoking-keys)
without replacing credentials. The **Projects** page identifies the creator
and current manager. The **Virtual keys** page shows the issuing grant.

[Request log](operations/request-log.md) shows completed LLM and service
calls in List, Compact and Details views. Review default-on redacted capture
before upgrading. Encrypted originals and audited, time-limited reveal
require explicit configuration.

## Service token limits (1.12.1)

Uploading a document to an ordinary registered HTTP service no longer
uses the virtual key's token allowance by default. You can
[enable token checks by service name](operations.md#budgets-and-rate-limits).
For a [429 response](operations/traffic-monitor.md#investigate-a-429),
use the request ID to check which limit applied and whether the upstream
returned the error.

## Relayna Bridge (1.12.0)

[Register a Bridge](relayna-task-services.md#register-a-relayna-bridge) to
restrict portable tasks to their submitting user. Start with HTTP and SSE.
Enable WebSocket updates for clients that resume from an event ID, or
MCP Tasks for agents that need to start, read and cancel work. Each optional
transport needs its own SDK mount.

In **Discover → Services**, [check the saved profile](relayna-task-services.md#configure-bridge-in-the-admin-ui)
before enabling a transport. In [Traffic](relayna-task-services.md#inspect-bridge-activity),
look for upstream header latency and the last reported approval outcome.
A missing observation appears as `null`.

## Microsoft Decision uploads (1.11.1)

Send [Decision requests with images](azure-foundry.md#send-an-image-to-microsoft-decision-11)
using either fixed-length or chunked uploads. Gateway calculates the
`Content-Length` Azure requires after validating and filtering the JSON.

## Route ownership and Microsoft Foundry (1.11.0)

To move one API to another provider, [assign its owner](admin-portal.md#give-a-connection-exclusive-ownership-of-an-inference-route).
The same owner serves both `/messages` and `/v1/messages`, for example.
[Managed Responses WebSockets](websocket-transport.md#managed-responses-takeover)
let clients reuse a connection while Gateway checks each turn.

Use a [Foundry model alias](azure-foundry.md#2d-register-a-model-deployment)
to keep a stable model name for clients. For classification with images, use
the separate [Decision endpoint](azure-foundry.md#send-an-image-to-microsoft-decision-11).

## Task interactions and revision usage (1.10.0)

[Discover a task service](relayna-task-services.md#discover-the-mode) before
showing controls. Standard workers accept submissions, interactive workers
can request decisions and conversational workers can publish revisions.
Gateway checks both registered and global routes against the same service
grant. [Revision usage](relayna-task-services.md#read-revision-usage) reports
retained worker measurements separately from request costs.

## Buffered requests (1.9.1)

Gateway reduces repeat policy lookups and releases request buffers earlier.
The [release benchmarks](benchmarks/v1.9.1.md) separate capacity under
overload from latency and memory at equal completed work.

## From reliability alerts to individual requests (1.9.0)

When **Gateway attention** flags an elevated rate, choose **View reliability**
to inspect the service or provider in Health. **Failed requests** opens
the matching records in **Usage & cost** with the same project and rolling
time range. Select a request to open its diagnostics. Health labels missing
samples and stale data separately from observed error rates.

From **Projects**, use **Create key** to preselect the project or
**More → Customer usage** to review its report. On **Virtual keys**, **More → Test access**
opens the policy simulator with the selected key.

[Investigate alerts](operations/investigate-request.md) ·
[Reliability thresholds](admin-portal.md#overview-reliability-and-litellm-reported-spend) ·
[Customer reporting](admin-portal.md#customer-usage) ·
[Upgrade guide](deployment.md#upgrade-to-190).

## LiteLLM audio transcription controls (1.6.0)

Operators can set dedicated identity, timeout, and upload and response limits
for LiteLLM transcription in **Discover → Routes**. Enabling the route applies
direct LiteLLM passthrough to `POST /v1/audio/transcriptions` and
`POST /audio/transcriptions`. Relayna keys are subject to model and streaming
policy on multipart uploads. [Operator setup](litellm-passthrough.md#audio-transcriptions).

## Bounded waiting for uploads (1.5.0)

When all upload slots are in use, a pod can hold additional requests at their
headers until an eligible slot opens or the wait deadline expires. Operators
control the queue length and deadline independently. Waiting defaults to
disabled. [Configuration and metrics](operations.md#waiting-for-upload-capacity).

## Managed Identity project and key discovery (1.4.0)

Approved monitoring applications can list authorized projects and their safe
current virtual-key metadata before retrieving usage. Exact project bindings
remain mandatory, unused keys appear in inventory, and historical usage keeps
its original project attribution. See the [configuration and bearer-token flow](operations/entra-portal-and-owner-monitoring.md#discover-projects-keys-and-usage-with-a-bearer-token).

## LiteLLM customer usage and costs (1.3.0)

**Usage & cost** reports cost and request count by customer ID for a Relayna
key's mapped LiteLLM credential, including Gateway-managed requests. Browse
bounded pages, look up an exact customer ID, or stream all registered customers'
matching activity to CSV. Gateway reads customer data directly from LiteLLM;
it does not copy the directory or customer aggregates into its database.
See [setup, pagination and export](litellm-customer-usage.md).

## Monitoring and retained features

Usage opens with a bounded 24-hour range and independently loads summaries,
request pages, and selected breakdowns. Traffic separates retained active HTTP
and WebSocket summaries from recent completions. Health and Traffic expose live
gateway capacity, rolling latency distributions, and explicit per-instance or
partial cluster observations. See [Gateway monitoring and scalable Usage](operations/gateway-monitoring.md).

Monitor → Traffic shows live request timelines, failure reasons and saved history. See [Traffic Monitor](operations/traffic-monitor.md) for operation and retention details.

Version **1.2.0** adds bounded authentication queues, short-lived secret proofs
with current-state reads, shared cold verification and Linux dump protection.
Optional size-aware/elastic body admission packs mixed request sizes into a
working-byte budget; a separate upstream limit bounds open requests/streams.
Request-local analysis/policy reuse, multiplexed Redis and shared guardrail
HTTP connections reduce repeated work. See [architecture](architecture.md),
[mixed-body operation](operations.md#mixed-body-sizes) and the
[1.2.0 upgrade guide](deployment.md#upgrade-to-120).

The [console tour](v1.0.0.md) covers the operational workspaces introduced in
v1.0.0 and retained by the current feature set.

Retained from 0.1.49: build/test tooling requires patched Node.js 24.x/26.x versions
for CVE-2026-111497. Local, test-harness, and benchmark helpers use Node.js
22.23.4. See [tooling setup](getting-started.md#install-tools) and
[upgrade instructions](deployment.md#upgrade-to-0149).

Introduced in 0.1.48: caller-owned LiteLLM WebSocket upgrades preserve the configured
custom credential header and additionally send Bearer Authorization with the
same caller key. This supports LiteLLM custom-header authentication without
changing HTTP/service credentials or model permissions. See
[WebSocket credentials](websocket-transport.md#caller-owned-litellm-passthrough)
and [upgrade instructions](deployment.md#upgrade-to-0148).

Introduced in 0.1.47: request body admission follows the last retained buffer reference,
so completed uploads release slots without waiting for service response headers.
The Debian image fixes glibc's large-allocation threshold to reduce retained
resident memory. Rewritten bodies must fit before budget reservation. Native
amd64 two-pod, 5 MiB validation covers all five limits and a separate burst sweep;
see [buffering guidance](operations.md#configuration) and
[upgrade instructions](deployment.md#upgrade-to-0147).

Introduced in 0.1.46: opt-in WebSockets share the HTTP listener for registered services
and caller-owned LiteLLM Realtime/Responses routes. Admin controls configure
connection, frame/message, idle and session limits. Services retain admission
policy and record transport-only usage; LiteLLM owns caller-key session policy
and spend. Relayna-governed LiteLLM sessions remain deferred. See
[WebSocket transport](websocket-transport.md) for setup and measurement limits.

Introduced in 0.1.45: Accessa registrations can opt into forwarding the verified user
JWT under a configurable header, with spoofed copies and reflected response
headers stripped. New channel presets and bootstrap registrations include PUT,
PATCH and DELETE; existing method policies require an explicit update. See
[Accessa channels](accessa-channels.md#verified-user-token-forwarding) for the
verification boundary and rollout requirements.

Introduced in 0.1.44: Relayna-authenticated canonical direct requests enforce complete
model, feature, token-rate and budget admission. Output caps require explicit
provider maxima before generation, including streams and batch totals. Shared
Anthropic batch lifecycle access is denied; caller-owned credentials retain their
existing delegation. Large passthrough-priced service responses record cost with
bounded memory while preserving chunk delivery. Nested model overrides are
rejected, and batch policy checks reuse each distinct model. See
[LiteLLM admission](litellm-passthrough.md#output-token-admission) and
[upgrade guidance](deployment.md#upgrade-to-0144).

Introduced in 0.1.43: historical named body/endpoint rules require recorded selector
fingerprints. Legacy rule records without proof stay unchanged, even after
new-request-only selector edits. Service prices support at most eight decimal
places (minimum positive USD 0.00000001). Foundry service edits validate their
provider using the same database transaction.

Introduced in 0.1.42: service defaults, body rules and OpenAPI endpoint prices accept
amounts below USD 0.001. Shared ordinary, Studio-imported and Foundry service
editors offer new requests only or explicit historical report-cost recalculation,
with confirmation and changed/unchanged counts. Original budget charges survive
repricing and Redis recovery. See [service pricing](openapi-service-pricing.md#changing-prices-for-recorded-requests)
for safe attribution and [deployment](deployment.md#upgrade-to-0142) for rollout.

Introduced in 0.1.41: complete-body and model governance, atomic budget reservations,
reservation-preserving reconciliation, secure operator cookies, and bounded JWT
refresh/UI collection. See [operations](operations.md) for rollout and recovery.

Introduced in 0.1.40: opt-in LiteLLM caller-key API authentication independent of UI
exposure, and explicit path denies that override wildcard allows. See
[LiteLLM passthrough](litellm-passthrough.md) for scope, precedence and rollout.

Introduced in 0.1.39: **Admin UI 4.0**, route authentication profiles, optional key
names and searchable key selection, corrected live/history Traffic filters, and
automatic refresh of saved gateway Entra settings across replicas. Profiles
require an assigned Relayna key even with direct LiteLLM forwarding. See the
[illustrated profile setup guide](operations/authentication-profiles.md) and
[replica synchronization](entra-id-auth.md#saved-settings-and-multiple-replicas).

Azure Foundry is available through **Providers → Add provider → Azure Foundry**.
Connections support workload, managed and client-secret identities, read-only
connection verification, registered agents, project Responses passthrough and
Microsoft Decision 1.1 with inline images.
See the [illustrated Foundry guide](azure-foundry.md), including API and streaming
limitations.

Accessa supports multiple channel adapters through registered HTTP and WebSocket
routes. Services and built-in routes can select independent Entra audiences,
scopes and roles. Traffic and Usage show session measurements and verified
identity details. See [Accessa channels](accessa-channels.md).

New virtual keys stay visible until explicitly closed. Overview requests only
its displayed usage aggregates and supports bounded 30-second analytics reads.
Virtual keys and key-filtered Usage & cost show LiteLLM-reported spend with
mapping scope and retrieval time, keeping shared/resettable counters separate
from Gateway estimates and budgets. See [spend and reliability details](admin-portal.md#overview-reliability-and-litellm-reported-spend).

Gateway-managed requests support opt-in **Require unverified bearer
(troubleshooting)** in Admin Settings. It keeps both client headers and validates
the Relayna key while pausing Entra verification; the bearer establishes no
identity. Clearing the option restores saved Entra verification. See [setup and
restoration](entra-id-auth.md#temporarily-pause-verification-while-keeping-both-headers).

The Admin UI includes shared request investigation with exact internal
request correlation, per-attempt network/response timing, and recorded routing
mode labels. LiteLLM passthrough values explicitly indicate when Gateway does not
meter tokens or cost. Field explanations, accessible help, reversible display
filters and aligned actions improve day-to-day operation. See
[Traffic Monitor](operations/traffic-monitor.md) for measurement definitions and
retention limits, and [Admin Portal](admin-portal.md) for interaction details.

The screenshots show **Admin UI 4.0** in light mode with synthetic data.
Follow the [v1.9.0 walkthrough](operations/investigate-request.md) to explore
the same console locally.

## Admin UI 4.0

The embedded console places inventories and monitoring results first. Creation
and editing use contextual drawers; project scope follows Usage drilldowns and
survives refresh. Request investigation keeps sanitized diagnostics beside the
current workflow. Readiness, recorded reliability and key lifecycle states are
separate, and failed sources offer explicit unavailable/stale states and retry.

Administrator navigation is grouped by task:

- Monitor: Overview, Traffic, Usage & cost, Health.
- Discover: Projects, Services, Providers, Routes.
- Govern: Virtual keys, Policies & guardrails, People & identities, Audit log,
  Settings. Workload identities are a tab under People & identities.

![Overview showing request volume and services that need attention](assets/screenshots/v1.9.0/overview.png)

The redesign adds reusable design-system tokens and components, command
navigation, hash-backed deep links, accessible modal focus handling, compact
panels, progressive disclosure for long forms, wide-table scrolling,
responsive drawer navigation, and floating message boxes for async action
results. The Rust binary still embeds generated assets, so production
deployments do not need a separate frontend service.

![Responsive Admin UI navigation drawer](assets/screenshots/admin-ui/mobile-navigation.png)

The React/TypeScript/Vite source remains in `crates/gateway-api/admin-ui`. Existing
`/admin-ui`, `/admin-ui/app.js`, `/admin-ui/app.css`, admin and owner APIs,
authorization defaults and existing persisted data remain compatible.

## Entra Portal and Resource Ownership

Administrators and registered service or project owners can sign in with Microsoft Entra
through a confidential-client OIDC BFF flow. Entra identity tokens stay on the
server; the browser receives an opaque HttpOnly session and uses a
session-bound CSRF token for mutations. First-time users remain pending until
an administrator approves them. On first deployment, the ConfigMap may
bootstrap administrators only when the verified tenant, immutable Entra object
ID, and email match configured allowlists. The confidential client signs PS256
`private_key_jwt` assertions with a mounted certificate instead of using a
client secret. The same Entra application is also the API resource: v2 workload
tokens use its application ID as the exact audience, while managed identities
request `api://<application-id>/.default` and receive only `gateway.invoke` or
`gateway.monitor.read` according to their service-to-service boundary.

Administrators can assign exact service or project Owner and Viewer access from
**People & identities** and can register managed identities for workload monitoring. Owners
see only assigned resources in **My services**, **Service dashboard**, **My
projects**, and **Project dashboard**. Project views include scoped usage,
failures, sanitized request logs, service/endpoint/provider/model breakdowns,
and exports. Server-side membership and workload-binding checks enforce the
same boundary for `/owner/v1/services/{service_name}/*` and
`/owner/v1/projects/{project_id}/*` APIs.

Managed identities reuse `gateway.monitor.read` for both resource types. The
Entra role grants only the coarse read-only capability; an enabled exact
Relayna service or project binding determines what the token can read. Project
queries use persisted usage-event project attribution rather than service
links, preventing shared services from crossing project boundaries.

The service dashboard charts error rate and P95 latency, marks validated
service-version transitions at the time Gateway first observes them, and keeps
a usage table fallback. Owners can choose 6-hour, 24-hour, or 7-day windows;
filter All, Success, or Failure outcomes and exact HTTP status codes; page
through results; and open sanitized request details. Details include an
optional redacted debug bundle and remain useful when no bundle was captured.

Existing operator tokens remain available under **Emergency operator access**
for first-administrator bootstrap and recovery. Pending or blocked members can
also sign out and switch accounts without clearing browser cookies manually.
See [Entra Portal and Service-owner Monitoring](operations/entra-portal-and-owner-monitoring.md)
for deployment configuration and local personas, and
[Entra Integration Requirements](operations/entra-integration-requirements.md)
for the DevOps application, role, identity, and certificate handoff.

### Entra authorization incident diagnostics

Release `v0.1.29` adds the opt-in `ENTRA_AUTH_DEBUG` structured decision trail
for direct access tokens, trusted Apigee identities, portal OIDC and cookie
sessions, and owner managed identities. It identifies the first rejected
discovery, JWKS, signature, claim, role, Relayna binding, database-session,
cookie-emission, browser-return, or CSRF phase. Decoded claims are available
only while the sensitive mode is explicitly enabled; OAuth transaction claims
are redacted, and compact tokens, codes, PKCE material, cookie values/hashes,
and raw Relayna keys are never logged. See
[Entra Authorization Debug Mode](operations/entra-authorization-debug.md).

The Usage export panel can apply an exact export-only start and end timestamp,
or inherit the active Usage time filter. **All rows (download)** requires a
bounded window and uses the additive server-streaming export path with ordered
1,000-row cursor batches. Existing one-page API contracts and CSV escaping are
preserved; preview or copied-request actions stay limited to one request.

Registered services can preview and sync OpenAPI 3.x JSON from a same-origin
relative path such as `/openapi.json`. The service editor displays the durable
endpoint catalog and lets operators assign `none`, `fixed`, or `passthrough`
billing per method/path operation. Relayna runtime, status, events, DLQ,
failed-task, execution, and health endpoints default to `none`, while billable
service endpoints inherit the service default and retain body selector
overrides. Discovery is an audited control-plane workflow with no redirects,
credential forwarding, external reference fetching, or request-path
dependency.

See [OpenAPI Service Import and Endpoint Pricing](openapi-service-pricing.md)
for preview/sync API examples, cost precedence, multipart OCR selectors,
budget ceilings, drift handling, and security requirements.

## Operator Governance

Operator tokens now carry roles and scopes. Bootstrap and rotated owner tokens
keep the existing `op_live_` token format, use role `owner`, and receive
wildcard scope `*`. Narrower tokens can be limited to capability strings such
as `keys:create`, `keys:disable`, `policies:update`, `usage:read`,
`usage:export`, `providers:update`, `services:update`, `settings:update`,
`operators:manage`, and `audit:read`.

Admin APIs fail closed with `insufficient_operator_scope` when a valid token
lacks the required scope. Mutating admin operations write append-only audit
events that include actor token ID, action, target, request metadata, and
redacted before/after snapshots.

![Audit log with action counts, filters and recent events](assets/screenshots/admin-ui/audit.png)

## Policy Governance

Virtual-key governance now includes safer key creation presets, lifecycle
metadata, policy versioning, policy simulation, and inherited policy layers.
Operators can dry-run route, model, provider, streaming, tools, request-size,
and response-size inputs before issuing or changing a key.

Policy simulation also accepts explicit registered-service context
so operators can dry-run `/services/<service-name>/*` access against stored keys
and service allowlists before issuing or editing credentials. The Admin UI
requires concrete paths that match the selected service route pattern, such as
`/translation` or `/services/service-name/test`, and blocks mismatched service
selections before running a simulation.

![Virtual key inventory and lifecycle summary](assets/screenshots/admin-ui/keys.png)

Effective policy is resolved from global, project, team, key, route, and model
layers when context is available. Layers use neutral defaults so an empty layer
does not accidentally narrow access. Explicit deny wins, allowlists intersect,
and lower-level limits can only become stricter. Request and response byte
limits return stable `request_body_too_large` and `response_body_too_large`
error codes with HTTP 413.

## Provider Intelligence

Provider intelligence adds framework-agnostic routing decisions, health state,
circuit breaker state, fallback traces, and debug bundles. Supported routing
strategies include priority, weighted, least-latency, least-cost, health-aware,
budget-aware, region-affinity, and capability-aware selection.

![Current availability, circuit state and cooldown controls](assets/screenshots/admin-first-time-setup/12-health-usage-audit-verification.png)

Fallback remains conservative. Gateway retries only configured safe HTTP status
classes and timeout classes, strips client credentials before upstream calls,
and fails closed when provider state is ambiguous. Debug bundles are keyed by
request ID and store route, provider, policy, guardrail, latency, fallback, and
bounded request/response hash data without raw prompts, raw responses, bearer
tokens, provider credentials, or LiteLLM credentials.

Service import workflows now support preview, activation, version history, and
rollback. Gateway preserves local runtime-owned settings such as credentials,
enabled state, route overrides, limits, fallback services, project links, and
cost settings when Studio metadata is re-imported.

Service health checks can target a service-specific path and method
when the upstream root is not a valid health endpoint. The previous root probe
remains the default for services without explicit health-check settings.

Registered service rows in Routes now expose the persisted service timeout
inline. Operators with `services:update` can save values from 1 through 600000
milliseconds through the existing service PATCH API, and the same value is
shown in Services and preserved across Studio re-imports. A timeout before
response headers are committed returns the stable JSON `upstream_timeout`
error with HTTP 504. A timeout after a stream commits leaves the original
response status intact and records terminal timeout evidence in the request
debug bundle.

Service cost overrides now use structured pricing-rule rows instead of raw JSON
textareas. Operators can configure a rule name, JSON Pointer selector, match
value, cost mode, and optional estimated cost in the Services form. The stored
API payload still uses `pricing_rules` with `json_pointer` fields; a top-level
request key such as `model` is selected as `/model`, while nested request data
such as `payload.page_count` is selected as `/payload/page_count`.

The same rules support `multipart/form-data` service requests. Non-file UTF-8
form fields are exposed as top-level string selectors, so `/engine` matches an
`engine=docint` form field while uploaded files remain excluded from pricing
metadata. Preflight cost policy and budget reservation use the highest fixed
service or rule estimate and final accounting reconciles to the matched rule.

![Service registration summary and inventory with protocol and identity settings](assets/screenshots/admin-ui/services.png)

See [Provider Intelligence](provider-intelligence.md) for the deeper routing,
fallback, health, debug bundle, and import rollback reference.

## Entra ID Front-Door Auth

Release `0.1.7` includes opt-in Microsoft Entra ID authorization before Relayna
virtual-key authentication on provider traffic. Existing virtual-key-only
clients continue using `Authorization: Bearer rk_live_...` when
`ENTRA_AUTH_ENABLED=false`. When Entra mode is enabled, `Authorization` carries
the Entra access token and the Relayna virtual key moves to the configured
Relayna key header, defaulting to `X-Relayna-Key`.

Gateway validates OIDC metadata, JWKS, token signature, `kid`, accepted
algorithm, issuer, audience, tenant, token version, timestamps, required
scope, required role, and allowed groups before virtual-key lookup. Group
overage and ambiguous authorization fail closed. Client tokens and Relayna keys
are stripped before upstream forwarding.

Apigee deployments can either forward the original JWT for Gateway
revalidation or use the trusted signed-header path with
`APIGEE_TRUSTED_HEADER_ENABLED=true` and an HMAC proof. Unsigned or tampered
Apigee identity headers are rejected.

The Admin portal Settings page can now manage the same Entra ID and Apigee
front-door controls that can be supplied by deployment environment variables:
enablement, tenant, audience, issuer, OIDC discovery, scope, role, group
allowlist, accepted algorithms, JWKS cache TTL, clock skew, Relayna key header,
and write-only Apigee secret management.

See [Entra ID Auth](entra-id-auth.md) and
[Apigee Gateway Path](apigee-gateway-path.md) for the detailed operator
contracts.

## LiteLLM OpenAI-Compatible And Wildcard Passthrough

Release `0.1.39` lets Gateway sit in front of LiteLLM as the single ingress
target while preserving Relayna-owned identity, policy, and credential
translation for governed traffic. Relayna-owned routes such as `/services/*`,
control-plane routes under `/admin-ui/*`, health, readiness, metrics, and
canonical OpenAI-compatible and Anthropic-compatible routes keep explicit
precedence before wildcard passthrough.
Only unmatched paths that pass the configured LiteLLM passthrough allowlist are
forwarded to LiteLLM.

Canonical OpenAI-compatible routes are still first-class Gateway routes. The
chat-completions, responses, and embeddings aliases share their canonical `/v1/...` policy
and route settings while preserving the requested path upstream:

- `POST /chat/completions`
- `POST /v1/chat/completions`
- `POST /responses`
- `POST /v1/responses`
- `POST /embeddings`
- `POST /v1/embeddings`

LiteLLM reranking is also a first-class governed route. One canonical
`/v1/rerank` policy and route setting covers all supported aliases while the
original request path is preserved upstream:

- `POST /rerank`
- `POST /v1/rerank`
- `POST /v2/rerank`

Canonical Anthropic-compatible routes are also first-class Gateway routes for
Claude and Claude Code clients:

- `POST /v1/messages`
- `POST /v1/messages/count_tokens`
- `GET` and `POST /v1/messages/batches`
- `GET /v1/messages/batches/*`
- `GET /v1/messages/batches/*/results`
- `POST /v1/messages/batches/*/cancel`
- `GET /v1/models`

Relayna keys may create batches but cannot list, retrieve, read results or cancel
them while upstream ownership is unknown. This restriction also applies to
direct mode and shared project/key credential mappings. See
[batch isolation and output-token admission](litellm-passthrough.md#anthropic-batch-isolation)
for caller-owned delegation and explicit generation maxima required by output caps.

Each canonical route has a mode in the Routes page under its OpenAI or
Anthropic section, plus timeout, request payload, and response payload limits:

| Mode | Behavior |
| --- | --- |
| `managed_by_gateway` | Current governed behavior. Gateway authenticates the Relayna key, evaluates route/model/provider policy, checks request and token rate limits, checks/reserves budgets, runs configured guardrails, forwards to LiteLLM or direct providers, and records full usage when response accounting data is available. |
| `direct_litellm_passthrough` | Relayna `rk_live_...` bearer keys keep the Gateway-authenticated path: route enablement, policy, model/provider allowlists, rate limits, budgets, credential stripping/injection, and status-only usage. Without authentication profiles, non-Relayna `Authorization: Bearer ...` credentials can be delegated to LiteLLM. Saved profiles always require an assigned Relayna key and enforce their selected Entra/key-only type. Guardrail body rewriting and token accounting are bypassed. |

Route limits default to `timeout_ms = 120000`,
`max_request_body_bytes = 1048576`, and
`max_response_body_bytes = 1048576`. Operators can raise them for long-context
direct passthrough traffic such as Codex `/v1/responses`, while virtual-key and
policy-layer request/response byte limits can remain stricter for individual
keys.

Configure wildcard LiteLLM passthrough from a LiteLLM connection in Providers. It is disabled by
default. When enabled, the safe default allowlist is `/v1/*` for `GET` and
`POST`, which covers LiteLLM-compatible API endpoints such as `/v1/models`
without opening Relayna service/control routes. Gateway preserves the original
LiteLLM path and query string for wildcard traffic. Wildcard passthrough also
has timeout, request byte, and response byte settings with the same defaults
and upper bounds as canonical direct passthrough routes.

Sensitive LiteLLM paths require explicit exposure decisions:

| Exposure value | Meaning |
| --- | --- |
| `disabled` | `/ui` or admin-like LiteLLM paths are blocked even if they appear in `allowed_paths`. This is the default. |
| `operator_only` | The path can be allowlisted, but the proxy request must already have passed the Gateway Entra or trusted Apigee identity layer plus Relayna virtual-key auth. This is intended for identity-aware operator ingress. |
| `explicitly_exposed` | The path can be allowlisted for authenticated Relayna virtual-key clients. Use only behind a deliberate ingress/auth design. |
| `trusted_ingress` | `/ui` support paths can be served to trusted ingress front doors without Relayna credentials for browser workflows. Dashboard/admin API passthrough is allowed only when `ui_exposure` is `trusted_ingress`, `admin_api_exposure` is `explicitly_exposed`, passthrough is enabled, and method/path allowlists match. Other non-ui passthrough paths keep normal Relayna auth requirements. |

Gateway client credentials remain Relayna credentials for governed traffic. When
Entra is disabled, clients use `Authorization: Bearer rk_live_...`. When Entra
is enabled, clients use `Authorization: Bearer <Entra JWT>` plus the configured
Relayna key header. Gateway never forwards those client credentials to LiteLLM.
The direct-mode non-Relayna bearer exception applies only without authentication
profiles. See the [illustrated profile guide](operations/authentication-profiles.md)
for credentials and assignment rules on opted-in routes.

Operators can manage LiteLLM upstream authentication from Admin portal
Providers. The provider default credential remains write-only, and the
credential header mode can stay on `authorization_bearer` or switch to a
custom header such as `x-litellm-api-key`. Custom headers default to raw
credential values, and operators can set `credential_header_value_format` to
`bearer` for LiteLLM deployments that require `x-litellm-key: Bearer <key>`.

![LiteLLM connection with a custom credential header and raw value format](assets/screenshots/litellm-credential-mapping/01-provider-header-and-key-mapping.png)

LiteLLM virtual-key mappings can be scoped to a Relayna key or a project.
Gateway resolves LiteLLM credentials by Relayna key mapping, then project
mapping, then active provider default credential, and finally the
`LITELLM_SERVICE_KEY` startup fallback when no active provider config overrides
it. Secrets are write-only in Admin API responses, audit snapshots, and the
portal.

The real LiteLLM verification harness under
`tests/e2e/litellm-real-passthrough` exercises canonical managed
and direct route modes, Anthropic `/v1/messages` direct passthrough, wildcard
`/v1/models?source=wildcard`, path/query preservation, sensitive `/ui` blocking
by default, client credential stripping, LiteLLM custom-header injection,
direct LiteLLM bearer delegation, and trusted-ingress dashboard/admin
passthrough against a real `litellm/litellm` container.

## Memory-Safe Body Processing

Release `0.1.39` retains bounds on complete request and response buffering with one
process-wide admission controller. By default, at most eight managed requests
or post-call responses may retain complete bodies, and their aggregate
serialized reservations may not exceed 512 MiB. Operators can tune these
limits with `GATEWAY_MAX_BUFFERED_REQUESTS` and
`GATEWAY_MAX_INFLIGHT_BUFFER_BYTES`; admission exhaustion returns the stable,
retryable `503 gateway_overloaded` response before forwarding begins or
downstream response headers are committed.

Operators can also enable [bounded in-proxy waiting](operations.md#waiting-for-upload-capacity)
to absorb upload bursts. Requests can wait at their headers for a configurable
time before the proxy starts reading their bodies.

From release `0.1.47`, request admission follows the final forwarded buffer reference, including
clones queued behind upstream writes. Once Pingora consumes the upload, waiting
for upstream response headers no longer holds a body slot. Complete-body policy
and guardrail checks remain in place, and expanded request bodies must fit the
aggregate byte budget.

Managed JSON analysis now reads only the top-level routing, policy, and usage
metadata it needs instead of repeatedly materializing ignored payload fields.
When guardrails require a JSON document, Gateway reuses the existing parsed
value. Unchanged buffered bodies are moved into Pingora without another
full-body copy.

Registered non-JSON service requests stream directly when neither pricing nor
effective pre-call guardrails depend on the complete body. Route byte limits
remain enforced incrementally, and requests that require complete inspection
continue through bounded buffering. Prometheus metrics report current buffered
requests and bytes plus admission rejections without high-cardinality labels.

## Observability Analytics

Usage analytics now expose richer filters, breakdowns, timeseries rows, unused
key detection, task drilldowns, and JSON/CSV export paths. Registered-service
requests record uppercase HTTP method, query-free concrete path, and the
most-specific synced OpenAPI template independently of pricing. The endpoint
breakdown groups rows as `METHOD /path`, using the template when matched and
the concrete path otherwise; historical rows without endpoint metadata and
non-service traffic are excluded. Recent requests,
Timeseries, and Service timeseries each page independently so operators can
inspect large usage logs without rendering every row at once. Filters include
time range, project, key, route, provider, service, HTTP method, effective
endpoint, numeric status code, task ID, run ID, model, status, trace ID, and
minimum cost.

The Usage view also exposes the selected top consumption combinations as an
expandable Project → Virtual key → Service hierarchy. Each service row reports
exact request, success, failure, token, average-latency, and estimated-cost
aggregates after applying the active filters. Project IDs and key IDs resolve
to operator-friendly project names and safe key prefixes; raw virtual keys are
never returned or rendered.

![Usage and cost summary with request volume and cost over time](assets/screenshots/admin-ui/usage.png)

Every authenticated routed status of 400 or greater counts as an endpoint
failure regardless of whether Gateway enforcement or the upstream produced it.
Usage events and debug bundles can store W3C trace IDs so operators can move
from Studio analytics to gateway logs or provider traces without exposing raw
keys or prompts. Endpoint metadata never contains query strings, credentials,
bodies, or prompt data. CSV exports neutralize spreadsheet formula prefixes
before escaping cells.

Prometheus output also gained bounded operational labels and metrics for
request dimensions, upstream latency, first-token latency, denials, provider
fallbacks, active streams, and circuit breaker state. Metrics intentionally do
not use request IDs, trace IDs, raw keys, prompt text, raw paths, or unbounded
model/user values as labels.

## Supply Chain and Deployment Hardening

The `v0.1.39` release retains CI and release workflow hardening with strict
dependency, secret, static-analysis, filesystem, and image checks. Release
images publish with SBOM, signature, and provenance artifacts, and release
metadata validation guards tag, workspace version, and changelog alignment.

The Kubernetes example now defaults to restricted pod security settings:
non-root UID/GID `10001`, read-only root filesystem, default seccomp profile,
no privilege escalation, and all Linux capabilities dropped. Proxy and control
plane Services remain separate, and the control plane should stay private or
protected by identity-aware access.

Release checks cover public routes, admin route inventory, error codes, config
names, migrations, Redis key formats, release metadata, and Admin UI endpoint
assumptions.

## Azure Foundry

Use an Azure Foundry connection for a registered agent, project Responses
passthrough or Microsoft Decision 1.1. Each service applies Relayna caller
authentication and policy. The [Foundry guide](azure-foundry.md) covers Azure
identity setup, API boundaries and an image request using Decision assets.
