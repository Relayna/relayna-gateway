# Admin Portal

Monitor → Traffic shows live request timelines, failure reasons and saved history. See [Traffic Monitor](operations/traffic-monitor.md) for operation and retention details.

The admin portal is a static operator console embedded in `gateway-api`. It is served from the control listener at `/admin-ui` and calls the same `/admin-ui/admin/*` APIs used by automation.

For v1.9.0 screenshots, [follow an alert to a request](operations/investigate-request.md)
or [inspect a task result](relayna-task-services.md#inspect-a-task-in-the-admin-portal).
The [console tour](v1.0.0.md) illustrates the workspaces introduced in v1.0.0.
[Current Feature Highlights](current-features.md)
covers governance, provider intelligence, usage and supply-chain features.

## Console layout and accessibility

Admin and Owner pages share consistent navigation, table spacing, field labels
and semantic status colors.

The console and this guide use **Manrope** for interface text, code examples
and aligned numeric figures. Other scripts use system fallbacks.

The sidebar uses elevated selected items and subtle lift-and-shadow
feedback on actionable controls. Keyboard focus remains visible, and reduced
motion preferences remove movement. Read-only charts stay stable while their
measurements update.

Metric values share aligned rows when captions wrap. On narrow screens,
headings and action groups stack, while status messages keep their own space
above the measurements. Wide result tables retain horizontal scrolling.
Recorded reliability uses flat summary metrics aligned with the panel content
in both themes. Creation drawers place their action row below the fields across
the full form width, including on narrow screens.
Icon-only table and navigation buttons use square controls with centered icons.

Choose **Light**, **Dark** or **System** under **Theme** in the sidebar footer or
on the sign-in screen. System follows the device appearance. The browser saves
an explicit preference locally and applies it before the console paints. Dark
mode uses Ink and plum surfaces with Blossom actions; charts, status badges,
forms and investigation dialogs follow the selected mode. Switching appearance
keeps the current page, filters and unsaved form values.

Every workspace leads with visual context. Catalogs compare service links,
provider setup, transport capability and routing configuration. Governance pages
show key lifecycle, safeguard stages, exact access bindings and sampled audit
actions. Owner catalogs and dashboards use the same visual language within
their assigned resources. Configuration coverage does not imply a healthy
connection; returned-page counts do not imply lifetime totals. Missing data
remains unknown, independently of a measured zero.

Information icons reveal secondary definitions on hover, keyboard focus or tap.
Detailed configuration, sanitized snapshots and request investigations remain
available through disclosures and drawers. Essential field labels, units,
credential handling and confirmation steps remain beside their controls.

Action drawers share icon-led headings and compact section navigation. Choose
a section button or use **Section** on narrow screens to open it and move focus
to its heading. Switching sections preserves the original form and its draft.
Essential units, blank values and zero-limit behavior remain visible, with
fuller definitions in
contextual help. Provider, Foundry and route-identity editors use the same visual
language, while request drawers lead with recorded signals and expandable detail.

Under **Virtual keys → Inherited policy layers**, review the saved layer scopes
and expand **Rules & safeguards** for their constraints and last update. Choose
**Create or replace layer** to open the layer editor. The scope diagram describes
saved configuration; applicable layers combine with direct key policy and retain
stricter constraints. Use the policy simulator to inspect an exact request.

React owns the shell, authentication and route-assignment editors, and provider
creation and Foundry dialogs. Existing operational controllers
continue to own their page content and API workflows through explicit DOM
boundaries; this is not a wholesale rewrite of those controllers into JSX.
Native React controls use shared shadcn-style components backed by Radix, with
Tailwind tokens in `src/theme.css`. Identity policy changes preserve inactive
field drafts, and key selection is isolated until Apply. An empty key search
shows no results; selected keys remain visible.

Run `npm run typecheck:admin-ui` for strict checks of the React components and
`npm run test:react:coverage` for mounted interaction coverage, alongside
`npm test` for existing operational regressions. CI checks both suites.

For a local tour, [start the read-only preview](operations/investigate-request.md#reproduce-the-example).
It serves the checked-in console without a Gateway, build or credentials.
The Admin and Owner workspaces use synthetic data frozen at startup.
`/fixture` lists session controls and limitations. Writes return 405.

## Configure authentication profiles

Open **Routes → Edit identity → Route authentication mode → Use authentication
profiles**. The route mode chooses how the route determines authentication;
**Profile authentication** inside each profile chooses **Entra + Relayna key**
or **Relayna key only**. Direct LiteLLM forwarding still requires an assigned
Relayna key when profiles are enabled.

Use the [illustrated profile guide](operations/authentication-profiles.md) for
both setup paths, generated profile IDs, named-key search, Apply/Save behavior,
profile removal and actionable error recovery. A profile can have multiple keys;
each key belongs to at most one profile on a given route.

## Serving the console behind a reverse proxy

Preserve the response headers and HTML that Gateway serves at `/admin-ui` and
`/admin-ui/index.html`. The console's Content Security Policy allows scripts
from the same origin and the inline theme script bundled with the page.
Gateway computes the theme script's SHA-256 hash from the embedded HTML.
Rewriting that script, even its whitespace, can prevent it from running.
The policy also blocks object embeds and base URL overrides. Only pages on
the same origin can frame the console.

The console and its static assets send `X-Content-Type-Options: nosniff` and
`Referrer-Policy: no-referrer`. Keep the original JavaScript and CSS content
types when proxying these assets. These header changes apply only to the
static console, leaving the Admin API and proxy responses unchanged.

## Frontend Source

Admin UI 4.0 source files live in
`crates/gateway-api/admin-ui`. Use Node.js 24.22.1 or newer on the 24.x line,
or 26.12.1 or newer on the 26.x line. These minimums include the
[CVE-2026-111497 fix](https://nodejs.org/en/blog/vulnerability/october-2026-security-releases).
The root npm configuration enforces the supported versions during installation.
Build the React/TypeScript/Vite source into the static assets embedded by
`gateway-api` from the repository root with:

```bash
npm ci
npm run build:admin-ui
```

The production build minifies JavaScript and CSS. The generated files
remain checked in under
`crates/gateway-api/src/static/admin-ui` so the Rust control-plane binary can
serve `/admin-ui`, `/admin-ui/app.js`, and `/admin-ui/app.css` without a
separate frontend deployment.

The Admin UI 4.0 shell organizes navigation into Monitor, Discover,
and Govern. Monitor contains Overview, Traffic, Request log, Usage & cost and Health.
Discover contains Projects, Services, Providers and Routes; Govern contains
Virtual keys, Policies & guardrails, People & identities, Audit log and Settings.
Workload identity registration is available from People & identities → Workload
identities. To grant service discovery, project provisioning or virtual key
management to a workload, open **People & identities → Management grants**.
Choose **Created projects** to see which projects a project grant created
and whether it still manages them.
Choose **View keys** on a grant to find the keys it issued, their projects,
service assignments, status and expiration dates.
In **Virtual keys**, select **Project grant** or **Service grant** under a
key prefix. Choose **View grant** to open Management grants filtered to the
issuer. **View policy** shows the key’s policy summary and rotation details.

Under **Discover → Projects**, compare **Managing grant** and **Creator grant**.
**Same grant** means the manager also created the project. **Not delegated**
means no project grant currently manages it. Select a short grant ID to open
**Grant details**, copy the full grant or client ID, or choose **View grant**.
Deleted grants retain their recorded IDs. Both inventories support searches
by full grant and client ID within the selected project scope.

[Manage grants in the Admin UI](operations/service-management.md#manage-grants-in-the-admin-ui)
explains how to edit access and issuance limits while keeping issued keys.
Give the application team the [managed identity client guide](operations/management-client.md),
the private control origin, the Gateway application ID and the approved
service names, projects and limits. Keep operator credentials private.

On **Projects**, **Services**, and **Virtual keys**, use **More** beside the
main action for additional commands on that row. On a narrow screen, the
virtual key actions appear below each key. Press Escape to close the menu
and return to **More**.

Inventories precede creation forms. Create and edit actions open contextual
drawers or dialogs. Some existing creation drawers retain drafts on that page;
provider creation dialogs discard their draft when cancelled. Leaving or
refreshing a page with unsaved input requires a discard confirmation. Canceling
also preserves the current workspace and project scope. Navigation waits for an
in-flight write to finish.

In **Monitor → Request log**, select List, Compact or Details, then filter
or group completed LLM and service calls. Inspect the exchange, timing and
diagnostics for one call. **Settings → Request logging** controls capture
across the gateway. Previews default to seven days. See the
[request log guide](operations/request-log.md) before enabling encrypted
originals or granting audited reveal access.

The project selector scopes Overview, Traffic, Request log, Usage, Projects and Virtual keys.
Usage drilldowns carry the selected project/key, and changing projects clears
incompatible key filters. Scope and Usage filters survive refresh in the URL.
Readiness, current provider availability, gateway inventory and audit samples
remain gateway-wide where labeled. Unknown project URLs stay exact; deleting a
selected project returns its inventory to All projects.

Overview separates current readiness from historical reliability. Reliability
requires at least 20 requests, highlights rates from 5%, and marks rates from
10% as high, choosing the strongest timeout/error/fallback signal. Expired,
disabled and revoked keys do not count as active. Independent source failures
show unavailable data or explicitly timestamped cached data; Retry refreshes
those sources. Usage failures offer their own retry action.

Usage breakdown buttons focus one section. Select the highlighted button again
to show all breakdowns. On narrow screens, use **Breakdown** to pick a section
or **All breakdowns**. This choice survives refreshes and resizing without
changing the applied filters. Buttons support Enter and Space.
Request investigation drawers retain access to scoped results, exports and
sanitized debug bundles. Traffic keeps its separate live
instance stream and saved history. Hash navigation and the `/admin-ui` asset
contract remain stable, including responsive navigation and keyboard focus
restoration after dialogs close.

The owner workspace includes service and project dashboards with incident charts for error rate and P95
latency, bounded upstream service-version observations, all-request outcome and
status-code filters, offset pagination, and an accessible request-details
drawer. Owner details remain exact-resource scoped and contain only sanitized
usage metadata plus an optional redacted debug bundle. Project dashboards scope
usage by persisted project attribution and add service-level breakdowns.

On narrow screens, the same Monitor, Discover, and Govern structure moves into
an accessible drawer without removing operator workflows. The identity form
stacks its fields and keeps Save/Cancel visible; key selection uses a separate
scrollable dialog.

## Authentication

Normal human access can use Microsoft Entra through the portal's confidential
OIDC BFF flow. Entra tokens stay server-side and the browser receives an opaque
HttpOnly session cookie. Relayna portal roles plus exact service and project
memberships determine whether the user sees the administrator console or only
assigned owner dashboards. Cookie-authenticated mutations require the
session-bound CSRF token returned by the portal session API.

The operator token seeded by `GATEWAY_ADMIN_TOKEN`, or the generated token
printed when no env token was set, remains available from **Emergency operator
access** and is sent as:

```http
Authorization: Bearer <operator-token>
```

Use this break-glass path to approve the first Entra administrator or recover
when the identity provider is unavailable. Rotate the token from the portal
after bootstrap or whenever access changes. Rotation returns the new raw token
once.

Operator tokens are bound to roles and scopes in PostgreSQL. Bootstrap and
rotated owner tokens keep the existing `op_live_` token format and receive role
`owner` with wildcard scope `*`. Scoped operators may be limited to capability
strings such as `keys:create`, `keys:disable`, `policies:update`,
`guardrails:update`, `usage:read`, `usage:export`, `providers:update`,
`services:update`, `settings:update`, `operators:manage`, and `audit:read`.
Admin APIs return `insufficient_operator_scope` when a valid token lacks the
required scope.

Request log metadata uses `usage:read`. The `gateway.logs.content.read`,
`gateway.logs.manage` and `gateway.logs.content.reveal` scopes control preview
access, policy changes and sensitive access. Reveals also require an explicitly
listed active human administrator. See [Access and audit](operations/request-log.md#access-and-audit).

For OIDC configuration, member approval, service assignment, workload
identities, and local development personas, see
[Entra Portal and Service-owner Monitoring](operations/entra-portal-and-owner-monitoring.md).

## First-Time Admin Setup Manual

Use this walkthrough after Relayna Gateway is installed, PostgreSQL and Redis
are reachable, and the control listener is serving `/admin-ui`. It shows the
recommended first setup order for an admin who needs to make the portal usable
for one application or team.

The screenshots show Gateway v1.9.0 in light mode with synthetic data.
Keep provider keys, service credentials, operator tokens and raw virtual keys
out of screenshots, tickets and shared documents.

### 1. Sign in to the Admin portal

Open the control-plane URL in a browser:

```text
http://127.0.0.1:8081/admin-ui
```

Sign in with Microsoft Entra when an administrator membership already exists.
For the first administrator, expand **Emergency operator access** and enter the
bootstrap token from `GATEWAY_ADMIN_TOKEN` or the token printed on first
startup. Use **People & identities** to approve the Entra identity and grant the Admin role,
then return to Entra for normal access.

![Admin portal sign-in form](assets/screenshots/admin-first-time-setup/01-admin-ui-sign-in.png)

What to check: the URL is the control-plane `/admin-ui` path, Microsoft sign-in
is the primary action when configured, and the operator-token field stays
collapsed under emergency access. Keep the operator token private.

### 2. Check Overview and readiness

After sign-in, start on Overview. Confirm `Readiness` is `ready`, OpenAI routes
are enabled as expected, and the active key/service counts match a fresh or
existing installation.

![Overview readiness dashboard](assets/screenshots/v1.9.0/overview.png)

What to check: readiness must be healthy before setup. If it is not ready,
verify the database, Redis, and deployment configuration before creating
providers, services, projects, or keys.

### 3. Configure the Studio connection when imports are used

Open Settings. If Relayna Studio will provide service catalog entries, set the
Studio backend base URL and optional bearer token. Use the backend URL, not the
Studio frontend URL.

![Studio connection settings](assets/screenshots/admin-first-time-setup/03-settings-studio-connection.png)

What to check: the token field is write-only. Save the connection, then use
`Test connection` to confirm the gateway can read Studio services. If your
deployment does not use Studio imports, leave these fields unset and create
services manually.

### 4. Create the provider configuration

Open **Providers → Add provider** and select your upstream. The page lists saved
connections. The add drawer shows the selected provider's setup. For
**OpenAI** or **Anthropic**, enter an upstream origin and a write-only
API key. Gateway adds the API route path and manages the provider's authentication
header. The connection's **Configure** drawer links to **Routes**.

Close the drawer or press Escape to keep a draft on the current Providers page.
Choose **Add provider** again to resume. Re-enter credentials after closing.
The draft omits endpoints containing user information, a query or a fragment.
Choose **Discard draft** and confirm to start over. Changing provider type
also resets the fields.

![Add provider drawer with OpenAI selected and the API key field empty](assets/screenshots/admin-first-time-setup/04-provider-create.png)

What to check: after saving, the provider row should show `enabled` and
`configured`. The portal should never show the credential value again.

#### vLLM, SGLang, Ollama, and LiteLLM service routes

Choose a provider, enter its upstream origin, and set a service name. Gateway
previews the wildcard route and registers it automatically when you save.

| Provider | Default route | Example request path |
| --- | --- | --- |
| vLLM | `/services/vllm/*` | `/services/vllm/v1/responses` |
| SGLang | `/services/sglang/*` | `/services/sglang/generate` |
| Ollama | `/services/ollama/*` | `/services/ollama/api/chat` |
| LiteLLM | `/services/litellm/*` | `/services/litellm/v1/chat/completions` |

Choose a distinct service name for each deployment. The upstream origin uses
HTTP or HTTPS and includes the port when needed. Gateway removes the
`/services/<name>` prefix and forwards the path and query string unchanged.
The deployment decides which endpoints, API versions, and models it serves.
Gateway supports GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS, and bounded
WebSocket connections where the upstream and key policy support them.

For a compatible OpenAI SDK, point the SDK at
`https://gateway.example.com/services/vllm/v1` and supply a Relayna virtual
key. For native Ollama, send POST
`https://gateway.example.com/services/ollama/api/chat` with the same form of
Gateway credential. Grant access to the deployment in **Virtual keys → Create virtual key →
Provider access**. The picker derives the service grant and routing policy.
The provider's optional write-only credential is injected upstream when
configured. A service grant can reach upstream management APIs, so reserve
it for trusted callers.

Provider-managed routes appear in **Services** and **Routes**. Change their
upstream, credential, and enablement from **Providers**. Deleting the provider
removes its service registration. Creating or changing a linked connection
requires both provider-update and service-update permission.

Existing saved LiteLLM connections can be moved from their **Configure**
drawer using **Move to service routes**. Move clients to the new path and
grant their keys access for the switch. Gateway then stops selecting that
saved connection for its legacy inference and fallback routes. Separate
deployment-configured legacy routing remains available. See
[LiteLLM passthrough](litellm-passthrough.md#litellm-service-routes) for sensitive
path and credential behavior.

#### LiteLLM custom header and virtual-key mapping

LiteLLM provider rows also control how Gateway authenticates to LiteLLM.
Choose **Configure** on a LiteLLM row to edit its connection settings. Leave
`Credential mode` as `authorization_bearer` when LiteLLM expects
`Authorization: Bearer <key>`. Choose `custom_header` when production LiteLLM
or an API gateway in front of LiteLLM expects a different header, such as
`x-litellm-api-key`.

When `custom_header` is selected, enter the header name in `Custom header` and
choose how Gateway formats the header value. Use `raw` for headers such as
`x-litellm-api-key: <key>`. Use `bearer` for LiteLLM deployments that require
`x-litellm-key: Bearer <key>`. Gateway sends only that configured header to
LiteLLM for the selected internal credential; it does not send `Authorization`
in custom-header mode. Header names are validated as HTTP header names and
reject sensitive or conflicting names such as `host`, `content-length`,
`authorization`, Relayna key headers, Apigee proof headers, and proxy auth
headers.

Choose **Open LiteLLM routing → Credential mappings** when different Relayna
keys or projects should use different LiteLLM virtual keys:

1. Choose `key` scope to map one Relayna virtual key to one LiteLLM virtual
   key, or choose `project` scope to map all Relayna keys in a project to one
   LiteLLM virtual key.
2. Select the target key or project.
3. Paste the LiteLLM virtual key into the write-only `LiteLLM virtual key`
   field.
4. Keep `Enabled` checked and save the mapping.

![LiteLLM project mapping control](assets/screenshots/litellm-credential-mapping/02-project-mapping-control.png)

Runtime precedence is key mapping, then project mapping, then the active
LiteLLM provider default credential. If no active provider config exists,
Gateway uses the `LITELLM_SERVICE_KEY` startup fallback. Disabled mappings are
skipped and fall back to the next level. The portal shows mapping state and
whether a credential is configured, but never renders LiteLLM virtual-key
secret values after save.

#### LiteLLM wildcard passthrough settings

In **Providers**, choose **Configure** on a LiteLLM connection and then
**Open LiteLLM routing → Wildcard passthrough**. For deployment-configured
LiteLLM, use **Add provider → LiteLLM → Open LiteLLM routing**. These settings
apply Gateway-wide to traffic routed through LiteLLM, including compatible
endpoints beyond the canonical generation routes.

Fields:

| Field | Meaning |
| --- | --- |
| Enable wildcard passthrough | Turns on fallback routing for unmatched LiteLLM-bound paths. Relayna-owned service/control routes and canonical OpenAI route matching still take precedence. |
| API authentication | `gateway` preserves existing authentication. `litellm_bearer` forwards only the caller’s LiteLLM bearer key for LiteLLM to validate, independent of UI exposure. Mandatory Gateway identity requirements conflict and fail closed. |
| Blocked paths | Comma-separated exact paths or trailing `*` prefixes. Denies override allows, including canonical direct LiteLLM routes. Blank means no explicit denies. |
| Allowed paths | Comma-separated allowlist such as `/v1/*`. Add sensitive paths like `/ui` and `/ui/*` only when you have chosen an exposure mode and ingress auth pattern intentionally. |
| Allowed methods | Comma-separated methods, usually `GET,POST`. |
| Timeout ms | Upstream timeout for wildcard LiteLLM passthrough. Default `120000`, maximum `600000`. |
| Max request bytes | Request payload cap for wildcard passthrough. Default `1048576`, maximum `104857600`. |
| Max response bytes | Response payload cap for wildcard passthrough. Default `1048576`, maximum `104857600`. |
| LiteLLM UI exposure | Controls `/ui` and `/ui/*`. Default `disabled` blocks those paths even if allowlisted. |
| LiteLLM admin API exposure | Controls admin-like LiteLLM paths such as key, user/team, config, spend, budget, customer, organization, and global endpoints. Default `disabled` blocks them even if allowlisted. |

Exposure values:

- `disabled`: sensitive paths are rejected before forwarding.
- `operator_only`: sensitive paths require the Gateway Entra or trusted Apigee
  identity layer plus Relayna virtual-key auth on the proxy request.
- `explicitly_exposed`: sensitive paths can be reached by authenticated
  Relayna virtual-key clients when path and method allowlists also match. In
  explicit `litellm_bearer` mode, LiteLLM validates the caller key instead.
- `trusted_ingress`: browser-safe LiteLLM UI access is allowed for trusted
  identity-aware ingress when accessing `/ui` and support endpoints such as
  `/user/info`, `/models`, `/login`, `/logout`, `/litellm/.well-known/litellm-ui-config`,
  and `/get_image`.
  This option applies only to `ui_exposure`; `admin_api_exposure` remains
  limited to `disabled`, `operator_only`, and `explicitly_exposed`.

The portal shows an exposure-risk warning because LiteLLM `/ui` and admin
endpoints can expose key management, spend, config, user, team, and other
operator data. Prefer `operator_only` behind identity-aware ingress for browser
access. A normal browser cannot attach Gateway proxy auth headers by typing the
URL alone.

### 5. Create or import services

Open Services. Use `Import from Studio` when Studio is connected, or create a
local service by entering:

- `Name`: stable lowercase service name, such as `invoice-agent`.
- `Route pattern`: usually `/services/<service-name>/*`.
- `Upstream URL`: the service backend reachable by the gateway.
- `Credential`: write-only service credential when the upstream needs one.
- `Methods`: the HTTP methods the gateway may forward.
- `Timeout`, `Max body bytes`, `Cost mode`, and `Estimated cost`: operational
  limits and usage accounting defaults. Service timeouts accept `1..=600000`
  milliseconds.
- `Pricing rules`: optional JSON rules that override the service default cost
  for matching request bodies. Each rule uses `json_pointer`, which must be a
  JSON Pointer path starting with `/`, not a bare key name. For a top-level
  request field such as `"model"`, use `"/model"`. For nested fields, separate
  object levels with `/`, such as `"/payload/page_count"`.

For an SDK service with user-owned tasks, follow
[Configure Bridge in the Admin UI](relayna-task-services.md#configure-bridge-in-the-admin-ui).
**Check saved capabilities** uses the saved URL and credential. It requires
service update permission and leaves transport selection to the operator.

Service monetary inputs accept nonnegative prices below USD 0.001, such as
`0.0002`. Fixed mode requires an estimate; zero is a valid no-charge estimate.

When editing an existing ordinary, Studio-imported or Foundry service, open
**Usage pricing → Apply pricing changes to**. **New requests only** is the
default. **Recorded costs and new requests** requires confirmation and updates
eligible historical reporting costs, with changed/unchanged counts after saving.
Budget enforcement keeps the original charges, including after Redis recovery.
Upstream-reported costs and records without safe endpoint or named-rule
attribution stay unchanged. Request bodies are not replayed. Upgrade every
replica before enabling this option; see [deployment](deployment.md#upgrade-to-0142)
and [historical pricing](openapi-service-pricing.md#changing-prices-for-recorded-requests).

Example pricing rules:

```json
[
  {
    "name": "ocr-doc-int",
    "json_pointer": "/model",
    "equals": "doct-int",
    "cost_mode": "fixed",
    "estimated_cost_usd": 0.08
  },
  {
    "name": "long-doc",
    "json_pointer": "/payload/page_count",
    "equals": "25",
    "cost_mode": "fixed",
    "estimated_cost_usd": 0.12
  }
]
```

These examples match request bodies like `{"model":"doct-int"}` and
`{"payload":{"page_count":"25"}}`. The request body keeps normal key names; the
pricing rule uses `/...` only because Gateway resolves the selector as a JSON
Pointer.

For `multipart/form-data` requests, Gateway exposes each non-file UTF-8 form
field as a top-level string in the same selector document. A form field named
`engine` with value `docint` therefore matches `json_pointer: "/engine"` and
`equals: "docint"`. File parts are never selector values. Multipart pricing
metadata is bounded to 128 fields, 256 bytes per field name, 16 KiB per field
value, and 64 KiB in total; fields outside those bounds do not match rules.

Gateway cannot know a JSON or multipart body selector before receiving the
request body. For preflight policy and budget enforcement, it therefore uses
the highest configured fixed estimate across the service default and its
pricing rules, then reconciles the reservation to the actual matching rule.
This fail-closed behavior means `max_cost_per_request` must permit the most
expensive fixed variant that the key is allowed to submit.

For services that publish OpenAPI 3.x JSON, edit the service and use **Preview
OpenAPI** with a relative source path such as `/openapi.json`. Preview is
read-only. It lists added and removed method/path operations before the operator
chooses **Sync endpoint pricing**. Sync persists a durable endpoint snapshot;
Gateway never downloads OpenAPI while proxying a client request.

Newly discovered Relayna runtime and operations endpoints default to cost mode
`none`, including `/events/*`, `/status/*`, `/history`, `/dlq/*`,
`/broker/dlq/*`, `/failed-tasks/*`, `/relayna/*`, `/executions/*`, and
`/health`. Other endpoints inherit the service default. Existing explicit
endpoint prices are preserved during later syncs, and operators can change any
endpoint between `none`, `fixed`, and `passthrough` before saving the service.
A matched `none` endpoint does not reserve the maximum price of unrelated body
rules. For a billable endpoint such as `POST /ocr`, the endpoint price becomes
the base and a body selector such as `engine=docint` may still override it.
Because body selectors remain service-wide for compatibility, every billable
endpoint conservatively reserves the service's highest fixed selector price at
preflight; set `max_cost_per_request` high enough for that ceiling or move
selectors to a more narrowly registered service.

OpenAPI discovery is restricted to the registered upstream origin. The source
must be a relative absolute path, redirects are disabled, service credentials
are not forwarded, only bounded JSON documents are accepted, and external
references are not fetched. The action requires `services:update` and sync is
audited. Endpoint billing does not grant endpoint access: virtual-key service
policy and the service method allowlist still apply, so operational DLQ and
failed-task actions should only be enabled for appropriately governed keys.

For the complete UI and Admin API workflow, cost precedence table, OCR
`engine=docint` example, budget guidance, drift behavior, and discovery
security limits, see
[OpenAPI Service Import and Endpoint Pricing](openapi-service-pricing.md).

![Service creation and import controls](assets/screenshots/admin-first-time-setup/05-service-create-or-import.png)

What to check: the saved service should be enabled, have the intended route
pattern, and show credential `configured` when a credential is required. For
Studio imports, preview changes before importing or syncing.

### 6. Confirm exposed routes

Open **Routes** to review registered service routes, including provider-managed
routes, and inference routes grouped
by their configured upstream provider. On a fresh Gateway, **Provider routes**
prompts you to open **Providers**. Saved inference route settings become
visible here when Gateway can select a native, LiteLLM or assigned upstream for them.
Route enablement controls whether requests are accepted, while the provider
group identifies where eligible requests are forwarded.

![Routes showing forwarding modes, precedence and registered services](assets/screenshots/admin-first-time-setup/06-routes-confirmation.png)

What to check: `/v1/chat/completions`, `/v1/responses`, and the canonical
`/v1/rerank` setting should be enabled when clients need OpenAI-compatible or
rerank traffic. The rerank setting also governs `/rerank` and `/v2/rerank`.
`/v1/messages`,
`/v1/messages/count_tokens`, and `/v1/messages/batches` should be enabled when
clients need Claude or Claude Code traffic. Registered service routes should
show the expected route pattern, allowed methods, upstream, and credential
state.

Each registered service row also shows its effective `Timeout ms`. Operators
with service-update permission can edit that value inline for independently
registered services. Routes and Services both edit the same persisted `service_registrations.timeout_ms`
field, so reloading either view shows the saved value. The accepted range is
`1..=600000` milliseconds, and Studio re-import or sync preserves this
Gateway-owned runtime override.

When the configured upstream timeout is exhausted before response headers are
committed, Gateway returns HTTP 504 with `Content-Type: application/json` and
the stable `upstream_timeout` error envelope containing the request ID. If a
stream has already committed headers, Gateway terminates the stream instead of
trying to replace the committed response. Increasing a service timeout can
accommodate an upstream operation that is expected to take longer, but it does
not provide upstream backpressure and does not replace asynchronous task
submission for work whose completion should outlive the client request.

Each canonical OpenAI-compatible and Anthropic-compatible route also has a mode
selector and direct-passthrough runtime limits:

- `managed_by_gateway` keeps the full Gateway path: Relayna auth, route/model
  and provider policy, RPM/TPM, budgets, guardrails, provider forwarding, and
  full usage when provider accounting is available.
- `direct_litellm_passthrough` keeps Relayna auth, route enablement, policy,
  RPM/TPM, budgets, and LiteLLM credential translation, but forwards directly
  to LiteLLM without Gateway guardrail rewriting or token accounting. Usage is
  reduced to status/latency/request metadata.
- `Timeout ms`, `Max request bytes`, and `Max response bytes` set route-level
  proxy limits. Defaults are `120000`, `1048576`, and `1048576`. Virtual-key
  policy fields with the same request/response semantics can still be stricter
  for selected keys or policy layers.

Use direct mode only for canonical OpenAI or Anthropic routes that should
behave closest to LiteLLM while still preserving Gateway governance and
credential isolation.

For audio transcription, find `/v1/audio/transcriptions` under **Discover →
Routes**. **Configure** sets the timeout and the request and response byte
limits. The request limit includes the audio file and multipart form overhead.
Use **Edit identity** to set the endpoint's authentication requirements, then
select **Enable** to apply the dedicated route. The row initially shows
**Uses wildcard settings**, so existing callers continue through wildcard
passthrough until you enable it. After activation, **Disable** blocks both
`/v1/audio/transcriptions` and `/audio/transcriptions`. See the
[transcription setup and request example](litellm-passthrough.md#audio-transcriptions).

#### Configure a Microsoft Foundry deployment

In **Providers → Configure → Configure deployment**, choose a unique service
name, the API exposed by the deployment, its Azure deployment name, and the
model alias callers send. Use one registration per API. For example, a
Responses deployment named `blue-01` can accept `model: "public-model"`
through the service `blue`. Test it at `POST /services/blue/responses`.
Manage existing registrations under **Services**.

| Deployment API | Service suffix | Azure resource path |
| --- | --- | --- |
| Responses | `responses` | `/openai/v1/responses` |
| Anthropic Messages | `messages` | `/anthropic/v1/messages` |
| Chat completions | `chat/completions` | `/openai/v1/chat/completions` |
| Embeddings | `embeddings` | `/openai/v1/embeddings` |

Choose the API supported by your deployment, including compatible DeepSeek,
Mistral or Llama chat models. Gateway derives the resource host from the saved
project endpoint and obtains an Entra token with that connection's identity.
Policies and usage use the client alias. Only the configured alias is accepted.
Responses uses inline input with storage disabled. Agent, project passthrough
and Microsoft Decision bindings cannot own canonical routes.

For takeover, leave service authentication at gateway defaults. Canonical
requests retain the route's identity and limits and require an explicit grant
for the deployment service. Restore the route or assign a different owner
before changing the deployment binding or deleting the service. Disabling
either the service or the provider activates the chosen disabled-owner behavior.
For API automation, set `foundry` on the service to
`{"mode":"model_deployment","provider_id":"<uuid>","api":"responses","deployment":"blue-01","model_alias":"public-model"}`.
Use `responses`, `messages`, `chat_completions` or `embeddings` for `api`. Supply
the service name as `deployment_service` alongside `provider_id` on assignment.

#### Give a connection exclusive ownership of an inference route

In **Routes → Route ownership**, choose **Take over route**. You can also start
from **Providers → Configure → Take over route** for an enabled connection.
The following table describes which choices Gateway offers.

| Route ID | Canonical POST path | Eligible saved connections |
| --- | --- | --- |
| `responses` | `/v1/responses` | vLLM, Ollama, LiteLLM, matching Foundry deployment |
| `messages` | `/v1/messages` | vLLM, SGLang, Ollama, LiteLLM, matching Foundry deployment |
| `chat-completions` | `/v1/chat/completions` | vLLM, SGLang, Ollama, LiteLLM, matching Foundry deployment |
| `embeddings` | `/v1/embeddings` | vLLM, SGLang, Ollama, LiteLLM, matching Foundry deployment |

1. Verify the deployed model supports the exact path and wire format, including
   streaming and any tools your callers use. Foundry uses the resource paths and model mapping above. Other connections receive the canonical path and query with the original model name. It does not
   probe the deployment. Registered services still take precedence on
   unversioned aliases such as `/embeddings`. Otherwise `/responses`,
   `/messages`, `/chat/completions` and `/embeddings` share their canonical owner.
2. Check **Virtual keys → Provider access**. The canonical route must be
   enabled. Service-backed connections require the route, `internal-service`
   and an explicit grant for the linked service. Link that service to the
   project or individual key. Existing service links also grant their usual
   service paths under Gateway policy. A legacy LiteLLM connection requires
   the route and `litellm`. Routing changes never expand an existing key's grants.
3. Select the new owner, confirm compatibility, and save. Only this route
   changes by default. For example, taking over Messages leaves Anthropic
   token counting and batches alone. The separate **Also disable** option
   turns off the saved native connection for all routes. Deployment-provided
   connections can still participate in default routing.
4. Send a test request and check **Usage** and **Audit log**. Takeovers use
   Gateway-managed HTTP, including SSE. Direct LiteLLM bearer passthrough
   is suspended. For a compatible Responses owner, optionally select
   [Enable managed Responses WebSocket](websocket-transport.md#managed-responses-takeover).
   This requires a Relayna key and checks each generation separately.

A disabled owner blocks requests unless you selected **Use default routing
when this connection is disabled**. That option runs normal provider
selection and authorization until the owner is re-enabled. Gateway never
replays an upstream failure to a second provider. Choose **Restore default**
to remove the assignment before deleting the owner or moving a legacy
LiteLLM owner to service routes. Re-enable any globally disabled connection
separately in **Providers**.

For automation, read `GET /admin-ui/admin/provider-routes` with `usage:read`.
Use `connections[].id` and `connections[].routes` to choose an enabled
connection. Send the following JSON to
`POST /admin-ui/admin/provider-routes/responses/takeover` with
`policies:update`, `providers:update` and `services:update`, replacing the
example ID with your connection ID.

```json
{
  "action": "assign",
  "provider_id": "00000000-0000-4000-8000-000000000001",
  "confirmed_path": "/v1/responses",
  "fallback_when_disabled": false
}
```

For a replacement, include `expected_revision` from
`owners["/v1/responses"].revision`. The optional `disable_native_id` must
identify the matching enabled native connection. To restore, send
`{"action":"restore","expected_revision":"<current revision>"}` to the same
URL. On HTTP 409, reload the inventory and review the new state before retrying.

### 7. Create the project

From **Providers**, choose **Open Routes** and review the operations you
intend to expose. Choose **Open Projects** on Routes. Create a project for
the application, team, or environment that will own the first virtual key.

![Project creation form](assets/screenshots/admin-first-time-setup/07-project-create.png)

What to check: use a name admins can recognize later in usage, audit, and key
ownership views. Projects are the easiest way to share service access across
multiple keys for the same application.

### 8. Link services to the project

In the project row, select the count under **Services** and choose
**Select services**. Choose the services the project may call, apply the
selection, then choose **Save services**.

![Project service selection modal](assets/screenshots/admin-first-time-setup/08-project-link-services.png)

What to check: only link services that this project should be allowed to use.
Project-owned keys inherit these service links, so avoid adding broad access
for temporary testing.

### 9. Configure policy before issuing the key

Open **Virtual keys → Create virtual key → Provider access**. Individual keys
can select a deployment or registered service by name. For project keys,
**Include linked project services** applies to the project's service links as
they change. Manage those links on **Projects**. OpenAI and Anthropic are
listed by Gateway API, with the request path under each operation. Disabled
operations are unavailable for selection.

The form derives route and provider allowlists from the selection and shows
which endpoints are blocked by inherited policy. Review **Inherited policy
layers** if necessary. A fresh Gateway's built-in policy allows only LiteLLM
inference. To use provider service routes, the applicable policies must
permit `/services/*` and `internal-service`. Use the simulator after issuing
the key to check model-specific limits and other request-specific policy.

Use **Advanced routing → Use manual routing policy** to enter raw route
policy values or configure legacy LiteLLM access. The Providers field shows
configured routing options. **Service routes** permits the shared service
adapter, and **Provider access** grants individual deployments. An adapter
already saved on a policy remains visible and can be removed. Use **Access and limits**
and **Guardrail policy** to configure model restrictions, rate and budget
limits, streaming, tool access, and guardrails.

![Provider access for a project key with linked services and individual API operations](assets/screenshots/admin-first-time-setup/09-policy-layer-or-key-policy.png)

What to check: choose the narrowest route, model, provider, and service access
that still supports the application. Set budgets and rate limits before handing
the key to clients.

### 10. Create the project-owned virtual key

Choose **Create key** in the project row to open **Create virtual key** with
that project selected. Review the linked services and access before submitting.

If you start in **Virtual keys**, keep **Owner** set to **Project**. Under
**All projects**, choose a project explicitly. When scoped to a known project,
the form preselects it. Check the linked services after changing projects, set an
expiration or select **No expiration** intentionally, then create the key.
The raw virtual key is shown once.

![Create virtual key drawer showing project ownership and expiration settings](assets/screenshots/admin-first-time-setup/10-key-create.png)

What to check: store the raw key immediately in your secret manager. After the
modal is closed, the portal only shows the key prefix. Do not paste raw
`rk_live_` values into screenshots, chat, issue trackers, or logs.

### 11. Simulate policy before sending traffic

Choose **More → Test access** in the key row to open the **Policy simulator** with
that key selected. Enter the route, model, provider, request size, response
size, streaming and tools settings that the application will use. Choose
**Simulate** to check policy without sending traffic to the provider.

![Policy simulator with a key selected and fields for a test request](assets/screenshots/admin-first-time-setup/11-policy-simulator.png)

What to check: the result should allow the request and show the expected route
match, provider, policy version, guardrail plan, rate-limit projection, and
budget projection. Fix denials before distributing the key.

### 12. Verify health, usage, and audit

After setup, open Health, Usage, and Audit. Health confirms provider and service
status, Usage confirms traffic and cost reporting once requests start, and
Audit confirms setup actions were recorded without exposing secrets.

![Current availability and circuit state for registered services](assets/screenshots/admin-first-time-setup/12-health-usage-audit-verification.png)

What to check: providers and services should be healthy or intentionally
disabled, usage filters should show the project/key/service once requests run,
and audit rows should include provider, service, project, policy, and key
changes with redacted snapshots.

First-time setup is complete when:

- Provider configuration is enabled and credential status is configured.
- Required services are enabled and reachable by the gateway.
- The project is linked to only the services it needs.
- The virtual key is project-owned and stored in a secret manager.
- Policy simulation allows the intended route, model, provider, and service.
- Health, Usage, and Audit show the expected operational state.

## Views

- Overview shows readiness, request count, active keys, enabled OpenAI routes, enabled services, failures, cost, and provider health.
- Projects creates and lists project UUIDs used to link services and
  project-owned virtual keys. Use `Select services` to open the service picker
  modal and manage a project's linked services.
- Keys creates, edits, disables, enables, revokes, and inspects virtual keys.
  Set **Key name (optional)** when creating or editing a key to give it a
  searchable alias, such as `Production automation`. In a route's authentication
  profile, **Select keys** searches names, prefixes, UUIDs, projects and services.
  Names may repeat; the picker shows the UUID to distinguish keys. Clearing the
  field removes the name. Renaming preserves the credential and profile bindings.
  Names are limited to 120 characters, cannot contain control characters, and
  are visible in administration responses and audit history; do not put secrets
  in them.
  Project-owned keys inherit service access from their selected project.
  Individual keys use `Select services` to open the service picker modal and
  choose services directly. Use `No expiration` for service keys whose rotation
  is managed outside Gateway. The key form includes safe presets for developer,
  production worker, read-only service, external partner, and temporary
  debugging keys; presets seed conservative policy limits and can be tightened
  before creation. Lifecycle fields show rotation due dates and last-used
  metadata when available.

  The key create API accepts an optional `name`. PATCH requests can set
  `{"name":"Production automation"}` or clear it with `{"name":null}` (a blank
  string also clears it). Omitting `name` from a PATCH preserves the saved value.
  List, get, create and update responses include the nullable `name` field.
  Metadata updates require the existing `policies:update` operator scope.
- The Keys view also includes a policy simulator. Operators can dry-run a route,
  model, provider, stream/tools flags, and request/response byte projections
  against a stored key or the default policy before issuing or changing access.
  For registered service traffic, choose an `internal-service` provider or a
  path matching the registered service route pattern, then select the service
  name so service allowlists are evaluated with the same route context used by
  the proxy. Built-in service route patterns such as `/translation` and
  wildcard paths such as `/services/<service-name>/...` are both valid. The
  simulator blocks incomplete paths such as `/services/` and selected-service
  mismatches before sending the dry run.
  Simulator output reports auth source, route match, applied inherited policy
  layers, final intersected allowlists, guardrail plan, rate/budget projections,
  and final decision. When a route, provider, model, or service allowlist
  excludes the simulated request, the result warns which effective allowlist is
  restrictive.
- Inherited policy layers can be managed from the Keys view. Global layers use
  no scope. Project, team, route, and model layers use a scope value such as a
  project UUID, team identifier, route string like `/v1/chat/completions`, or
  model name. These layers are additive governance overlays on top of key
  policy and use neutral defaults unless an operator sets a field.
- Providers configures LiteLLM and internal-service endpoints with write-only credentials.
- Routes configures the canonical LiteLLM APIs, including `/v1/chat/completions`, `/v1/responses`, and `/v1/audio/transcriptions`, and lists registered service routes with their allowed methods and credential status.
- Services creates, imports from Relayna Studio, syncs selected Studio catalog
  entries, previews added/changed/removed/invalid import diffs, edits,
  sync-checks, disables, enables, and deletes service registrations. Method
  selection uses explicit checkboxes for `GET`, `POST`, `PUT`, `PATCH`, and
  `DELETE`. Health path and method fields let operators point active checks at
  a service-specific endpoint when the upstream root is not a valid health
  target.
- Usage filters usage by project, virtual key, service, route, provider, HTTP
  method, effective endpoint, numeric status code, model, task ID, run ID,
  trace ID, status, and minimum cost. It groups the selected top combinations
  as expandable Project → Virtual key → Service disclosures, resolving only
  safe key prefixes and showing request, success, failure, token, latency, and
  cost totals for each service. It also shows endpoint request/success/failure
  breakdowns grouped as `METHOD /path`, plus method, effective endpoint, and
  numeric status in recent rows alongside the existing cost, error, fallback,
  guardrail, timeseries, unused-key, task-drilldown, and export views.
- Guardrails shows the gateway guardrail catalog, recent sanitized execution
  events, and execution summaries. Key create/edit forms can set mandatory,
  optional, and forbidden guardrails.
- Audit shows read-only operator audit events with filters for action, target
  type, target ID, operator token ID, and limit. Rows include timestamp, actor,
  request ID, IP/user-agent metadata, target, action, and redacted before/after
  snapshots.
- Health shows provider and service request, error, timeout, fallback, and
  latency status. Provider health state also exposes active check status,
  passive success/failure counters, circuit state, cooldown, and last error
  metadata. Operators with provider update scope can write explicit provider
  health state for degraded, open-circuit, cooldown, and last-error situations.
- Settings includes Studio connection controls, Entra ID and Apigee front-door
  auth controls, and static release/security posture references for v0.1.7
  freeze boundaries and supply-chain exception guidance.

## Entra ID and Apigee Front-Door Settings

Open **Settings → Shared Entra trust and legacy defaults**. Expand **Gateway
headers** for Relayna and Apigee settings or **Microsoft Entra ID** for token
verification settings. These controls update the
same runtime configuration that can also be supplied by deployment environment
variables in [Entra ID Auth](entra-id-auth.md) and
[Apigee Gateway Path](apigee-gateway-path.md).

The panel shows the current auth source in the Settings summary:

- `unset`: no Entra, Apigee, or unverified-bearer mode is active.
- `environment`: Gateway is using deployment environment variables.
- `persisted`: Gateway is using Admin API settings saved from the portal.

![Settings showing the Entra verification and Apigee trust status above the shared defaults](assets/screenshots/admin-auth-settings/01-settings-auth-panel-context.png)

Saved Admin portal settings apply immediately to new proxy requests on the pod
handling the save. Other pods sharing PostgreSQL refresh every five seconds;
no rollout is needed for these saved settings. Failed or timed-out refreshes
retain the last valid configuration and retry. Propagation is eventual, so
verify each replica for urgent policy changes. See [replica synchronization and
deployment-only settings](entra-id-auth.md#temporarily-pause-verification-while-keeping-both-headers).
These controls do not change Admin UI sign-in or owner-monitoring authentication.
Existing secret values are write-only and are never rendered back into the browser.

### Enablement and Relayna key header

![Gateway headers with troubleshooting mode, Relayna key header and Apigee controls](assets/screenshots/admin-auth-settings/03-enable-and-key-header.png)

Choose which authentication path is active and which header carries the
Relayna virtual key. Enable Entra verification under **Microsoft Entra ID**.

| UI option | Environment variable | What it does | How to set it |
| --- | --- | --- | --- |
| `Require unverified bearer (troubleshooting)` | `GATEWAY_UNVERIFIED_BEARER_ENABLED` | Requires both headers on managed routes while suspending Entra verification. No bearer claims establish identity. | Disable trusted Apigee headers first. Keep Entra enabled/configured; clear this option to restore verification with the same headers. The active mode shows a warning. Direct LiteLLM passthrough is unchanged. See [setup and trust semantics](entra-id-auth.md#temporarily-pause-verification-while-keeping-both-headers). |
| `Enable Entra ID` | `ENTRA_AUTH_ENABLED` | Requires proxy clients to send `Authorization: Bearer <Entra access token>` before Gateway authenticates the Relayna virtual key. | Check it only after tenant, audience, issuer, and OIDC discovery URL are filled. Clear it to return direct proxy traffic to Relayna virtual-key auth unless Apigee trusted headers or unverified-bearer mode remain enabled. |
| `Enable Apigee trusted headers` | `APIGEE_TRUSTED_HEADER_ENABLED` | Allows Apigee to send a sanitized identity header and HMAC signature instead of forwarding the original Entra JWT. | Check it only after `Apigee secret` is configured. Clear it to disable trusted-header verification. |
| `Relayna key header` | `ENTRA_RELAYNA_KEY_HEADER` | Names the HTTP header that carries the Relayna `rk_live_...` key when Entra or Apigee front-door auth is used. | Keep `X-Relayna-Key` unless clients and Apigee policies are already updated to a different valid HTTP header name. Gateway strips this header before upstream forwarding. |

When Entra is enabled, clients send:

```http
Authorization: Bearer <Entra access token>
X-Relayna-Key: rk_live_...
```

When Apigee trusted headers are enabled, Gateway expects Apigee to send:

```http
X-Apigee-Entra-Identity: <base64url-json>
X-Apigee-Entra-Signature: <base64url-hmac-sha256>
X-Relayna-Key: rk_live_...
```

### Entra issuer and discovery settings

![Entra tenant, audience, issuer, and discovery controls](assets/screenshots/admin-auth-settings/04-entra-issuer-and-discovery.png)

These fields identify the Entra tenant and the API registration Gateway should
trust. They are required when `Enable Entra ID` is checked.

| UI option | Environment variable | What it does | How to set it |
| --- | --- | --- | --- |
| `Tenant ID` | `ENTRA_TENANT_ID` | Matches the token `tid` claim. | Use the tenant GUID or tenant identifier that appears in issued access tokens. |
| `Application ID / token audience` | `ENTRA_APPLICATION_ID` at startup; persisted `audience` at runtime | Matches the token `aud` claim for the shared Relayna Gateway application. | For Microsoft identity platform v2 tokens, use the application ID GUID. Managed identities request `api://<application-id>/.default`, but the issued token's `aud` is the GUID. |
| `Trusted issuer` | `ENTRA_ISSUER` | Matches the token `iss` claim and the OIDC metadata issuer. | For Microsoft identity platform v2 tokens, use `https://login.microsoftonline.com/<tenant-id>/v2.0`. |
| `OIDC discovery URL` | `ENTRA_OIDC_DISCOVERY_URL` | Lets Gateway fetch OIDC metadata and find the JWKS URI used for JWT signature validation. | Use the tenant's `.well-known/openid-configuration` URL. For v2 tokens, it normally ends with `/v2.0/.well-known/openid-configuration`. |

Saving with Entra enabled and any required field empty is rejected. Saving an
empty field while Entra is disabled clears that persisted field.

### Authorization requirements

![Scope, role, and group allowlist controls](assets/screenshots/admin-auth-settings/05-authorization-requirements.png)

These options are optional authorization gates layered on top of tenant,
issuer, audience, and signature validation. If more than one is set, the token
or trusted Apigee identity must satisfy each configured requirement.

| UI option | Environment variable | What it does | How to set it |
| --- | --- | --- | --- |
| `Required scope` | `ENTRA_REQUIRED_SCOPE` | Requires the delegated scope to appear in the Entra `scp` claim. Apigee trusted-header mode checks the same value against the signed identity scopes. | Use a single scope value such as `gateway.invoke`. Leave blank when only app roles or groups are used. |
| `Required role` | `ENTRA_REQUIRED_ROLE` | Requires an app role to appear in the Entra `roles` claim. Apigee trusted-header mode checks the same value against the signed identity roles. Startup configuration defaults to `gateway.invoke`. | Use `gateway.invoke` for governed request-plane callers. Override it only when the shared application defines a reviewed equivalent role. |
| `Allowed groups` | `ENTRA_ALLOWED_GROUPS` | Requires at least one configured group to appear in the Entra `groups` claim or signed Apigee identity groups. | Enter a comma-separated list of group IDs. Leave blank to skip group authorization. Entra group-overage tokens fail closed. |

### JWT validation, cache, and clock settings

![JWT algorithm, JWKS cache, and clock skew controls](assets/screenshots/admin-auth-settings/06-validation-cache-and-skew.png)

These options control how Gateway validates Entra JWTs after it resolves OIDC
metadata and JWKS keys.

| UI option | Environment variable | What it does | How to set it |
| --- | --- | --- | --- |
| `Accepted algorithms` | `ENTRA_ACCEPTED_ALGORITHMS` | Limits accepted JWT signing algorithms. Gateway currently validates RSA JWKS keys. | Enter a comma-separated list. Use `RS256` unless your Entra setup intentionally issues another supported RSA algorithm. Empty values fall back to `RS256`. |
| `JWKS cache TTL` | `ENTRA_JWKS_CACHE_TTL_SECONDS` | Sets how long Gateway caches fetched JWKS keys. Unknown `kid` values trigger a refresh before the request fails. | Enter seconds. The default is `300`. Use shorter values during key-rotation testing and longer values only when rotation policy allows it. |
| `Clock skew seconds` | `ENTRA_CLOCK_SKEW_SECONDS` | Allows bounded skew when validating `exp`, `nbf`, and `iat` claims. | Enter seconds. The default is `60`. Set to `0` only when all callers and Gateway hosts have tightly synchronized clocks. |

### Apigee secret and actions

![Apigee secret and save controls](assets/screenshots/admin-auth-settings/07-apigee-secret-actions.png)

Use the Apigee secret when `Enable Apigee trusted headers` is checked. Gateway
uses it to verify `X-Apigee-Entra-Signature`, which must be the unpadded
base64url HMAC-SHA256 of the exact `X-Apigee-Entra-Identity` header value.

| UI option | Environment variable | What it does | How to set it |
| --- | --- | --- | --- |
| `Apigee secret` | `APIGEE_TRUSTED_HEADER_SECRET` | Shared HMAC secret used to verify signed Apigee identity headers. | Paste a high-entropy secret when enabling or rotating trusted-header mode. Leave the field blank to keep the current persisted secret. The current secret is never displayed. |
| `Save auth settings` | Admin API `PATCH /admin-ui/admin/auth/front-door` | Persists the current form and applies it to the runtime auth snapshot. | Save after changing toggles, Entra fields, Relayna key header, authorization requirements, validation settings, or the Apigee secret. |
| `Clear Apigee secret` | Admin API `PATCH /admin-ui/admin/auth/front-door` | Clears the persisted Apigee secret and disables trusted-header mode. | Use before decommissioning Apigee trusted-header mode or after a suspected secret exposure. Re-enter a new secret before enabling trusted headers again. |

For Apigee signed-header mode, Apigee must remove any inbound user-supplied
`X-Apigee-Entra-Identity`, `X-Apigee-Entra-Signature`, and Relayna key headers
before setting its own values. Gateway strips the Apigee proof headers and the
configured Relayna key header before forwarding traffic to LiteLLM, direct
providers, or registered services.

## Security Notes

- The portal never receives provider credentials or LiteLLM service keys.
- Raw virtual keys and operator tokens are shown once.
- Provider and service credentials can be configured, replaced, or cleared, but existing secret values are not displayed.
- Studio import reads catalog metadata only. Gateway preserves local credentials, enabled state, route overrides, limits, fallback services, project links, and cost settings on re-import.
- Disabling an OpenAI route is global and affects every virtual key until the route is enabled again.
- Service wildcard routes can accept `GET` only when the service registration includes `GET` in its allowed methods.
- Guardrail execution records never include raw request bodies, response bodies,
  provider credentials, bearer tokens, or PII mappings.
- Debug bundles are keyed by request ID and contain route, selection, policy,
  guardrail, latency, fallback, and request/response hash data only. They do not
  contain raw prompts, raw responses, bearer tokens, provider credentials, or
  LiteLLM credentials.
- The control listener should be protected by network policy, ingress rules, or private access controls in production.

## Audit Events

Admin mutations write append-only audit events with the operator token ID,
action, target type, target ID when available, before/after JSON snapshots when
safe, request ID, IP, user agent, and timestamp. Audit rows are available to
operators with `audit:read`:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  "http://127.0.0.1:8081/admin-ui/admin/audit-events?limit=100"
```

Audit snapshots must not contain raw virtual keys, operator tokens, provider
credentials, LiteLLM credentials, internal service tokens, prompts, or full
provider responses.

## Usage Export

Operators can export usage rows through admin-token-protected endpoints:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  "http://127.0.0.1:8081/admin-ui/admin/usage/export.json?status=success&limit=1000"

curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  "http://127.0.0.1:8081/admin-ui/admin/usage/export.csv?status=failure&limit=1000"
```

Supported filters match the usage dashboard query model: `from`, `to`,
`project_id`, `key_id`, `route`, `provider`, `service`, `task_id`, `run_id`,
`method`, `endpoint`, `status_code`, `model`, `status`, `trace_id`, and
`min_cost_usd`. Export rows are ordered by creation time, request ID, and the
internal unique usage-event ID so paginated exports have a total order. `limit` defaults to `1000`, is clamped to
`10000`, and `offset` can be used for pagination.

The Admin UI export panel accepts an exact **Export from** and **Export to**
window. When either value is set, the export-specific values replace the Usage
page time window; when both are blank, the active Usage time filter is reused.
Timestamps entered in the browser are sent as ISO 8601 instants, and the end of
the interval is exclusive.

Selecting **All rows (download)** downloads every matching row in ordered
10,000-row batches. A bounded start and end time is required. This mode is
available only for downloads because Preview, Copy URL, and Copy curl each
represent one bounded API request. The server-side maximum remains 10,000 rows
per request; direct API clients should continue paginating with `offset`.

JSON exports include a `summary` object plus `rows`. CSV exports include the row
fields directly and neutralize spreadsheet formula prefixes before escaping
cells. Summary responses include request, success, failure, token, cost,
latency, fallback, denial, guardrail block, expensive request, and fallback-rate
fields. Row responses include request, key, project, route, model, provider,
status, latency, token, cost, service, HTTP method, concrete endpoint path,
matched endpoint template, task ID, run ID, trace ID, fallback, guardrail action
count, and creation timestamp fields. The three endpoint columns are appended
to CSV output so existing column positions remain stable.

Unused keys are available at:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  "http://127.0.0.1:8081/admin-ui/admin/usage/unused-keys?limit=100"
```

Usage reads require `usage:read`. JSON and CSV exports require `usage:export`.

## Guardrails

Gateway guardrails are configured by operators and enforced by virtual-key
policy. `pii-redact` is seeded as an opt-in built-in guardrail. Add it to a
key's `mandatory_guardrails` to apply it even when clients omit the
`guardrails` request field, or add it to `optional_guardrails` to let callers
request it explicitly.

The Guardrails view manages the global catalog. Use `New guardrail` to add a
custom HTTP guardrail, or select an existing row to open the detail drawer.
Built-ins such as `pii-redact` allow safe edits to enabled state, modes, failure
policy, schema, and runtime config. Built-ins do not expose endpoint, token, or
delete controls. Custom HTTP guardrails expose endpoint URL, timeout, and
write-only bearer token controls.

Catalog config has two fields with different jobs:

- `config_schema` documents the expected JSON shape for operators.
- `runtime_config` is the actual global default config passed to the guardrail
  when it executes.

For `pii-redact`, `runtime_config` can include `restore_output`. When true,
post-call guardrails restore request-local placeholders before redacting any new
PII generated by the provider. When false, placeholders remain redacted in the
final response.

Key create and edit forms configure how the catalog applies to each virtual
key:

- Mandatory guardrails always run for that key.
- Optional guardrails are allowed for client-requested use.
- Forbidden guardrails are hidden from client discovery and rejected if
  requested.
- Guardrail config overrides tune selected guardrails only for that key.

The Admin portal shows per-key override editors only after a guardrail is
selected as mandatory or optional. This keeps unselected catalog entries out of
the key form and makes the execution rule explicit: an override is dormant until
that guardrail is actually applied.

Example key policy with per-key config:

```json
{
  "guardrail_policy": {
    "mandatory_guardrails": ["pii-redact"],
    "optional_guardrails": ["custom-check"],
    "forbidden_guardrails": [],
    "guardrail_config_overrides": {
      "pii-redact": {
        "restore_output": false
      },
      "custom-check": {
        "threshold": 0.85
      }
    }
  }
}
```

Effective config is a shallow JSON object merge:

```text
effective_config = catalog runtime_config + key guardrail_config_overrides[name]
```

Unknown override guardrails, forbidden override guardrails, and non-object
override values are rejected with stable guardrail error envelopes. HTTP
guardrail endpoint URL, timeout, and bearer token remain catalog-level provider
settings; per-key overrides only tune runtime config.

## Policy and Size Limits

Virtual-key policy is evaluated as an effective policy. Global and project
 layers combine with team, key, route, and model layers when the relevant
 context is present. They use the same deterministic rules:

- Explicit deny wins.
- Route, model, provider, service, and allowed-hour lists intersect. A disjoint
  intersection denies the request.
- Lower-level rate, budget, cost, token, and byte limits can only become
  stricter.
- Streaming and tool permissions are only allowed when every applied layer
  allows them.
- Mandatory guardrails are additive. Forbidden guardrails remove optional
  requests.

Use the policy simulator after saving global or project layers. If a global
layer is intended only for internal services, it will also restrict
OpenAI-compatible LiteLLM keys unless the final intersected route and provider
allowlists still include `/v1/chat/completions` and `litellm`.

Request body limits return `request_body_too_large`. Response body limits return
`response_body_too_large`. Both use the standard structured error envelope and
HTTP 413 status.

Policy layer APIs:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  http://127.0.0.1:8081/admin-ui/admin/policy-layers

curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -X POST http://127.0.0.1:8081/admin-ui/admin/policy-layers \
  -d '{
    "kind": "route",
    "scope_id": "/v1/chat/completions",
    "policy": {
      "max_response_body_bytes": 1048576,
      "allow_streaming": true,
      "allow_tools": true
    }
  }'
```

Operator APIs:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  http://127.0.0.1:8081/admin-ui/admin/guardrails

curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  "http://127.0.0.1:8081/admin-ui/admin/guardrails/executions?limit=50"

curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  http://127.0.0.1:8081/admin-ui/admin/guardrails/summary
```

Client discovery and test APIs use Relayna virtual keys:

```bash
curl -sS \
  -H "Authorization: Bearer rk_live_xxx" \
  http://127.0.0.1:8081/admin-ui/v1/guardrails

curl -sS \
  -H "Authorization: Bearer rk_live_xxx" \
  -H "Content-Type: application/json" \
  -X POST http://127.0.0.1:8081/admin-ui/v1/guardrails/test \
  -d '{"guardrails":["pii-redact"],"mode":"pre_call","input":{"messages":[{"role":"user","content":"email alice@example.com"}]}}'
```

Custom HTTP guardrails can be added through the admin API. Gateway sends a
sanitized JSON payload with `request_id`, `guardrail`, `mode`, `context`,
`config`, and one of `request` or `response`. The provider returns `action`,
optional modified `request` or `response`, optional `reason`, and sanitized
`metadata`.

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -X POST http://127.0.0.1:8081/admin-ui/admin/guardrails \
  -d '{
    "name": "custom-check",
    "description": "Company policy check",
    "endpoint_url": "https://guardrails.example/check",
    "modes": ["pre_call", "post_call", "during_call"],
    "failure_policy": "fail_open",
    "timeout_ms": 1500,
    "bearer_token": "secret-token"
  }'
```

Streaming requests with guarded responses require selected response guardrails
to support `during_call`. `pii-redact` redacts common PII in streaming chunks
with a small holdback window for values split across chunks. If a required
guardrail cannot run during streaming, Gateway fails closed with
`guardrail_unavailable`.

## Import From Studio

Relayna Studio owns the operator-facing service catalog. Relayna Gateway owns
public traffic authentication, policy, route matching, upstream credential
injection, usage, costs, budgets, and fail-closed routing. The import flow copies
Studio catalog metadata into Gateway service registrations; it does not copy
provider credentials or allow Studio metadata to bypass Gateway policy.

Configure the Studio backend in Admin portal Settings, or set
`RELAYNA_STUDIO_BASE_URL` as a deployment fallback. Use the Studio backend base
URL, not the frontend URL. Gateway appends `/studio/gateway/services` when it
fetches the catalog. Admin-saved settings override environment settings until
the persisted base URL is cleared, at which point the environment fallback is
effective again.

Local example:

```bash
export RELAYNA_STUDIO_BASE_URL="http://127.0.0.1:8000"
```

Docker on macOS or Windows when Studio runs on the host:

```bash
export RELAYNA_STUDIO_BASE_URL="http://host.docker.internal:8000"
```

Kubernetes example when Studio is another Service in the same namespace:

```bash
export RELAYNA_STUDIO_BASE_URL="http://relayna-studio-backend:8000"
```

If Studio protects the Gateway export endpoint, set the optional bearer token in
Admin portal Settings or with `RELAYNA_STUDIO_TOKEN`. Gateway sends it as:

```http
Authorization: Bearer <RELAYNA_STUDIO_TOKEN>
```

Gateway expects `GET /studio/gateway/services` to return JSON with a top-level
`services` array. Each row should include `studio_service_id` or `service_id`, a
gateway-safe `name` or `gateway_service_name`, optional `display_name`,
`base_url`, `environment`, `status`, `tags`, optional `allowed_methods`, optional
`default_route_pattern`, and optional pricing hints. A minimal response looks
like this:

```json
{
  "services": [
    {
      "studio_service_id": "payments-api",
      "name": "payments-api",
      "display_name": "Payments API",
      "base_url": "https://payments.example.test",
      "environment": "prod",
      "tags": ["core", "billing"],
      "status": "healthy",
      "default_route_pattern": "/services/payments-api/*"
    }
  ]
}
```

Before opening the Gateway Admin portal, test Studio directly:

```bash
curl -sS "$RELAYNA_STUDIO_BASE_URL/studio/gateway/services"
```

Then test the Gateway-to-Studio connection through Admin portal Settings or the
protected Gateway admin route:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -X POST \
  http://127.0.0.1:8081/admin-ui/admin/studio/connection/test

curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  http://127.0.0.1:8081/admin-ui/admin/studio/services
```

The test route returns `ok` and `service_count` when the catalog is reachable.
The services route returns the mapped import preview used by the portal. It
should show `studio_service_id`, `name`, `route_pattern`, and an
`import_request` for each service. If Studio is unreachable, stalls, returns
non-JSON, or returns an invalid service shape, Gateway returns
`studio_unavailable`.

Operator flow:

1. Start Studio backend and verify `/studio/gateway/services`.
2. Start Gateway with optional `RELAYNA_STUDIO_BASE_URL` and
   `RELAYNA_STUDIO_TOKEN`, or configure the connection in Admin Settings.
3. Open `/admin-ui`, sign in with the Gateway operator token, and go to
   Settings.
4. Save or test the Studio connection. Token values are write-only and are never
   returned by the API.
5. Go to Services and click `Import from Studio`.
6. Select one or more services and click `Import selected`.
7. Configure Gateway-owned runtime fields such as credentials, enabled state,
   route overrides, limits, fallback services, project links, and cost mode.

Imported services are created with `source = studio`. They remain disabled or
incomplete until Gateway-owned runtime fields are configured. Re-importing by
`studio_service_id` is idempotent and preserves Gateway-owned fields by default.

For routed traffic, wildcard service aliases subtract the matched prefix before
forwarding upstream. For example:

```text
Gateway route pattern: /services/payments-api/*
Client request:        POST /services/payments-api/charges?trace=1
Upstream receives:     POST /charges?trace=1
```

Exact route patterns do not subtract a prefix. A route pattern of `/charges`
forwards `/charges` as `/charges`.

## Non-Expiring Virtual Keys

Virtual keys can be created or edited with no expiration date. In the Admin
portal, open Keys and select `No expiration` in the create or edit form. Through
the Admin API, send `expires_at: null`. Project-owned keys specify
`owner_type: "project"` and a `project_id`:

```bash
curl -sS -X POST http://127.0.0.1:8081/admin-ui/admin/keys \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "owner_type": "project",
    "project_id": "<project-id>",
    "expires_at": null,
    "policy": {
      "allowed_routes": ["/services/*"],
      "allowed_providers": ["internal-service"]
    }
  }'
```

Individual keys specify `owner_type: "individual"` and direct `service_names`:

```bash
curl -sS -X POST http://127.0.0.1:8081/admin-ui/admin/keys \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "owner_type": "individual",
    "service_names": ["payments-api"],
    "expires_at": null,
    "policy": {
      "allowed_routes": ["/services/*"],
      "allowed_providers": ["internal-service"]
    }
  }'
```

To clear expiration on an existing key:

```bash
curl -sS -X PATCH http://127.0.0.1:8081/admin-ui/admin/keys/<key-id> \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"expires_at": null}'
```

To set an expiration again:

```bash
curl -sS -X PATCH http://127.0.0.1:8081/admin-ui/admin/keys/<key-id> \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"expires_at": "2030-01-01T00:00:00Z"}'
```

Warning: non-expiring keys are long-lived bearer credentials. Anyone with the
raw key can use it until it is revoked, disabled, or restricted by policy. Use
non-expiring keys only for service-to-service integrations with external
rotation controls, narrow route/provider/service policy, secret-manager storage,
audit coverage, and a documented revocation procedure. Prefer expiring keys for
human users, temporary automation, demos, and CI jobs.

## Cost Modes

`fixed` records the configured estimate on each routed service request. For example, a service with `estimated_cost_usd` set to `0.01` contributes `$0.0100` per recorded request.

`passthrough` records the cost reported by the upstream response when present, such as `usage.total_cost` or LiteLLM response-cost fields. If the provider omits cost data, the usage event has no per-request cost and aggregate summaries treat missing cost as zero.

## Overview reliability and LiteLLM reported spend

Overview displays readiness, activity totals, request volume and reliability
alerts as each source responds. You can investigate an alert or change the
time range while project activity, inventory or recent audit entries load.
The toolbar shows the update time once all panels finish loading.

Overview requests only the summary, timeseries and project breakdown from
Usage. Analytics reads have a 30-second deadline. Ordinary control reads keep
their eight-second limit. Navigation cancels old reads. Failed sources show
unavailable or explicitly labeled cached data. Select **Retry sources** to
refresh without waiting for pending reads to finish.
The 24-hour and seven-day graphs include both partially filled boundary hours.

Select **View all** when there are more than three alerts. **View reliability**
opens the affected row in Health with the same project and rolling 24-hour,
seven-day or 30-day range. The live gateway pulse and current availability
remain gateway-wide. Opening Health directly shows 24 hours of gateway history.

Select **Failed requests** to review failures in **Usage & cost**, then open
a request for diagnostics. For a row with no failures, **View requests** shows
all outcomes, including successful fallbacks. When a provider and a service
can share a name, choose the provider or service filter. The provider filter
includes requests from every service that used that provider.

Under **Virtual keys**, select **More → LiteLLM spend** for a key. The same snapshot is
available from **Usage & cost** when a key filter is applied. **Refresh spend**
reads the current LiteLLM counter; the dialog shows its retrieval time and whether
it came from a key mapping or shared project mapping. Configure mappings under
**Providers → LiteLLM credential mappings** for OpenAI/Anthropic endpoints in
`managed_by_gateway` mode. Enabled key mappings take precedence over enabled
project mappings. Missing or disabled mappings produce an explicit empty state.

The configured LiteLLM provider credential (or environment fallback) must have
permission to read `/key/info`. Bearer and configured custom-header authentication
are supported. Gateway sends the SHA-256 identifier of the mapped key and returns
only the nonnegative USD spend, mapping scope and fetch timestamp. Redirects are
not followed, reads time out after five seconds, and responses over 64 KiB are
rejected. Upstream failures show unavailable and can be retried; credentials,
key metadata and raw upstream errors are never returned to the browser.

This is **LiteLLM reported spend**, not a provider invoice or a Gateway-only
estimate. It covers the current LiteLLM budget/reset period, can decrease after
reset, and includes traffic outside Gateway using that credential. Gateway date,
model and provider filters do not apply. A project mapping is shared; even a key
mapping may reuse a credential elsewhere. Use dedicated LiteLLM keys for exclusive
attribution. Do not add shared counters together. These reads do not modify
Gateway usage records or budget enforcement.

The additive `GET /admin-ui/admin/keys/{key_id}/litellm-spend` endpoint requires
`usage:read`, returns `Cache-Control: no-store`, and returns 404 for an unknown
Gateway key. Its `status` is `available`, `not_mapped` or `unavailable`;
`spend_usd` and `fetched_at` are null unless a read succeeds.

### Customer usage

On **Projects**, choose **More → Customer usage** in a project row to open its report
in **Usage & cost**. This clears the previous key filter and retains the Usage
time range. To report on one key, select the virtual key in **Usage & cost**
and apply the filters.

**Customer usage** opens with Relayna Gateway as its source. Choose the UTC
date range, then choose **Load customer usage** to review recorded costs and
tokens for 50 customers at a time or look up an exact ID. Check the project,
key, customer and inclusive UTC dates shown beside **Export Gateway customers
(CSV)**. Export streams matching totals across all pages and includes the
source, project, key when selected, and reporting dates. **Copy export curl**
uses the same scope.

Send `x-customer-id` with a Gateway virtual key to tag a request. Use a stable
opaque ID of 1–128 ASCII characters. It must start with a letter or digit and
may also contain periods, underscores, colons, and hyphens. Gateway rejects
malformed or duplicate IDs after key authentication and strips the header
before forwarding. Credential prefixes are reserved. If a deployment already
uses `x-customer-id` as its virtual-key header, that header is used for
authentication only. A trusted application should derive the ID from its own
authenticated customer and overwrite any end-user-supplied value. The tag is
reporting metadata. It grants no access and does not alter budget enforcement.

Gateway groups tagged requests within their recorded project or an individual
key. The report shows recorded tokens, recorded USD cost, and how many requests
contributed to that cost. Missing measurements display a dash and export as an
empty field. Existing usage rows have no customer ID. Other usage filters such
as provider, model, and status do not constrain this customer report.

The native endpoints are `GET /admin-ui/admin/usage/customers` (`usage:read`)
and `GET /admin-ui/admin/usage/customers/export.csv` (`usage:export`). Both
require `project_id` or `key_id` and inclusive `start_date` and `end_date` in
UTC, up to 366 days. The optional `customer_id` filters either endpoint to one
ID. Browsing can send the previous response's `next_after` as `after`. Export
applies the filters to all customers in scope.

### LiteLLM cost per customer

Select a virtual key with an enabled LiteLLM credential mapping to make the
**LiteLLM** source available when a LiteLLM connection is configured. This source
continues to use `x-litellm-customer-id` and reports activity for the mapped
credential. A LiteLLM read failure is shown on the LiteLLM report. It supports
Gateway-managed requests, 50-customer
pages (100 maximum), exact-ID lookup, and streaming export of all currently
registered customers with matching activity. Check the mapped key and UTC
dates beside **Export all customers (CSV)**. The customer ID field and
page size only affect browsing.

Customer records and aggregates are read from LiteLLM on demand and are not
copied into Gateway's database. See the dedicated
[LiteLLM customer usage and costs guide](litellm-customer-usage.md) for setup,
UTC dates, permissions, APIs, large-directory behavior and export limitations.

Newly created virtual keys remain visible until **Close** is explicitly activated.
Backdrop clicks and Escape cannot dismiss show-once credentials. Copy the key and
store it before closing; the raw value cannot be recovered afterward.

## Azure Foundry

Use an Azure Foundry connection for a registered agent, project Responses
passthrough, a [model deployment](#configure-a-microsoft-foundry-deployment)
or Microsoft Decision 1.1. Each service applies Relayna caller
authentication and policy. The [Foundry guide](azure-foundry.md) covers Azure
identity setup, API boundaries and an image request using Decision assets.
