# Azure Foundry agents, model deployments and Microsoft Decision 1.1

Relayna Gateway can authenticate and govern requests before forwarding them
to Microsoft Foundry. Add an **Azure Foundry connection** in
Providers, then register a **Foundry service**. Azure runs the agent and its tools;
Relayna handles caller authentication, service permissions, limits and traffic
records. The Rust gateway serves the same embedded Admin UI 4.0 deployment.

The screenshots show Gateway v1.9.0 in light mode with synthetic data and
simulated connection checks.

## Choose an integration mode

| Mode | Who chooses the agent/model? | Use when |
| --- | --- | --- |
| **Registered agent** | An administrator fixes the Foundry agent name and optionally its version. | Applications should invoke one approved existing agent. Recommended for your research or Bing-grounded agent. |
| **Foundry endpoint passthrough** | An authorized client supplies a model deployment or `agent_reference`, instructions and tools. | Trusted applications need the project's Responses API flexibility. |
| **Microsoft Decision 1.1** | The caller names a deployment and supplies typed questions. | Classify text, structured data or inline images with [Decision](#2c-register-microsoft-decision-11). |
| **Model deployment** | An administrator maps one client alias to a deployment and API. | Serve a [specific model](#2d-register-a-model-deployment) on a service path or take over a compatible route. |

The first two modes expose **POST `/services/NAME/responses`**. They forward to the configured
project's `/openai/v1/responses` endpoint. Passthrough does **not** skip Relayna
verification and does not expose every Azure API. Decision services expose only
**POST `/services/NAME/systemone`** on the same provider connection.

```mermaid
flowchart LR
    C[Client: Relayna key and optional Entra token] --> G[Relayna: authentication profile and service policy]
    G --> A[Azure token for the configured gateway identity]
    A --> F[Foundry project Responses API]
    F --> R[JSON or SSE with citations]
    A --> D[Foundry resource Decision API]
    D --> J[JSON answers and usage]
    J --> C
    R --> C
```

## Prepare Azure

1. Have a modern Foundry project with a Decision deployment, a Responses model
   or a registered agent. Copy its project endpoint, for example
   `https://research-demo.services.ai.azure.com/api/projects/research`.
2. Choose a gateway identity. Configure Azure permissions for that identity, not
   the Relayna virtual key or the user's incoming Entra token.
3. For Decision, grant the gateway identity access to invoke the deployment on
   the Foundry resource. For Responses, grant access to the project API.
   Microsoft recommends **Foundry Agent Consumer** for agent consumers;
   **Foundry User** includes broader project data actions needed for development
   and project operations. Confirm the identity can call the selected API.
   Agent-scoped roles apply specifically to agent endpoints. Responses uses
   the **project** endpoint.
   See [Microsoft's current RBAC guidance](https://learn.microsoft.com/en-us/azure/foundry/concepts/rbac-foundry).
4. Allow outbound access from every gateway replica to the project's HTTPS
   endpoint and the Azure identity endpoint. Private endpoint deployments still
   need working DNS and network access from the gateway.

The agent and passthrough modes target the [modern project Responses API](https://learn.microsoft.com/en-us/azure/foundry/agents/quickstarts/responses-api).
Gateway does not translate classic assistant IDs, threads/runs APIs, published Agent
Application URLs, or per-agent protocol URLs. An existing classic agent needs a
compatible modern agent before it can be registered here.

## 1. Add a connection

Open **Providers → Add provider**, then choose **Azure Foundry** in the
**Provider** selector. Enter a recognizable name, the complete
project endpoint, and an Azure identity method.

![Foundry connection using workload identity](assets/screenshots/foundry/connection.png)

*The screenshot uses fictional endpoint and identity values.*

| Azure identity | Required configuration | Deployment requirement |
| --- | --- | --- |
| **Workload identity (AKS)** | Tenant ID and client ID | Configure federated credentials, the pod service account and projected token. Set `AZURE_FEDERATED_TOKEN_FILE` to its mounted assertion file on every replica. |
| **Managed identity (Azure VM)** | Optional user-assigned client ID | Run on an Azure VM with its identity enabled and IMDS reachable. Blank client ID uses the system-assigned identity. App Service's separate identity endpoint is not supported. |
| **Client secret** | Tenant ID, client ID and client secret | Store and rotate the Entra application secret through the connection editor. |

Model deployments, project Responses and connection verification use `https://ai.azure.com/.default`.
Decision uses `https://cognitiveservices.azure.com/.default`. VM IMDS uses the
corresponding resource without `/.default`. Gateway caches tokens in memory and
shares refreshes only within the same connection and token audience.
Each replica acquires its own token. Editing or disabling a connection affects
new requests through the shared database; identity changes invalidate its cached
token on the next lookup. An in-flight request can finish with its existing token.
Deployment environment changes, such as the federated token file mount, still
require a rollout.

Secrets are write-only in the admin API. On edit, leaving **Replace client secret**
blank preserves the saved secret. The provider's **configured** indicator describes
saved configuration. Use **Verify connection** for a live identity and project-read check.

Unused client secrets supplied when creating a workload- or managed-identity
connection are discarded. Switching that connection to client-secret authentication
requires supplying a new secret.

## Verify the Azure connection

After saving a connection, choose **Configure** on its **Providers** row,
then **Verify connection → Check connection**.
Save any identity edits first: the check always uses saved settings. You can check
a disabled connection without enabling traffic.

![Foundry connection verification results](assets/screenshots/foundry/verification.png)

*Local mock example. The two results distinguish Azure identity from project access.*

The gateway performs two steps:

1. **Azure identity:** obtain a fresh token for `https://ai.azure.com/.default`
   (IMDS resource `https://ai.azure.com` for VM managed identity), using the same
   authentication code as requests. Bypassing the forwarding cache reveals a
   broken workload-token mount or rejected rotated secret immediately.
2. **Foundry project read access:** send `GET /agents?api-version=v1&limit=1`
   to the saved project endpoint. No agent or tool runs, and no agent listing,
   credential or raw Azure error body is returned to the browser.

| Result | Meaning and next step |
| --- | --- |
| Both **Verified** | Azure issued a token and Foundry permitted the read. Agent invocation, model permissions, quota and tools still require a functional test. |
| `workload_token_missing` | On the reported pod, enable AKS workload identity, set the `azure.workload.identity/use: "true"` pod label, configure the service account and projected token, and recreate the pod. |
| `workload_token_unreadable` / `workload_token_invalid` | Check the projected token volume and file permissions. `AZURE_FEDERATED_TOKEN_FILE` must point to a readable, nonempty token file. |
| `identity_rejected` | For workload identity, check tenant/client IDs and federated credential issuer, service-account subject and `api://AzureADTokenExchange` audience. For VM identity, confirm the identity is attached to that VM. For client secret, check its value and expiry. The HTTP status also distinguishes Azure throttling/service failures. |
| Identity network/timeout | Check outbound Entra HTTPS, DNS, TLS trust and proxy settings; VM managed identity needs IMDS at `169.254.169.254`. AKS should use Workload identity. |
| Project **Not verified · HTTP 403** | Token acquisition succeeded, but the read was denied. Check project RBAC scope and network restrictions. An invocation-only role can legitimately lack agent-list permission: do not broaden its role merely to pass this check. |
| Project HTTP 401 / 404 | Check the configured tenant and project endpoint; a 404 may also mean the API path/version is unsupported. |
| Project HTTP 429 / 5xx | Wait and **Check again**. Azure identity succeeded; project access remains unverified. |
| Project network/timeout | Check this instance's Foundry DNS, TLS, firewall, proxy and private-endpoint routing. |

![Workload identity failure with repair instructions](assets/screenshots/foundry/verification-workload-error.png)

*In this example, the gateway cannot find the workload token. It skips the
project check. Restore the mount and choose **Check again**.*

Each result includes the check time and gateway instance ID. A load-balanced
request tests **only the instance that handled it**, not every replica. Target
individual control-plane pods (for example, using a port-forward) to verify each
pod's workload identity and networking. Results are point-in-time diagnostics,
not a persistent health flag. They do not change routing or enable providers.

The protected admin API is
`POST /admin-ui/admin/providers/{provider_id}/verify-connection`, requiring
`providers:update` (or an authenticated admin portal session with CSRF protection).
A completed diagnostic returns HTTP 200 even if a stage fails; inspect the
`identity` and `project` objects' `status`, `code`, `message` and `http_status`.
Statuses are `passed`, `failed`, `inconclusive` or `skipped`. The response also
contains `provider_id`, `configuration_revision`, `identity_method`, `checked_at`
and `instance_id`. Missing/non-Foundry providers return 404; unauthorized callers
receive 401/403. Checks are audited as `providers:verify_connection` without
credentials or raw upstream error bodies. Each HTTP operation has a 10-second
timeout, 5-second connect timeout and 64 KiB response limit. Redirects are never
followed.

The probe follows Microsoft's [agents REST reference](https://learn.microsoft.com/en-us/rest/api/microsoft-foundry/aiproject).
The distinction between read and invocation permissions follows Microsoft's
[Foundry RBAC guidance](https://learn.microsoft.com/en-us/azure/foundry/concepts/rbac-foundry).

## 2A. Register an existing agent

Open **Services → Register Foundry service**:

1. Enter a service name such as `research-agent`.
2. Select the saved Foundry connection.
3. Keep **Integration mode → Registered agent**.
4. Enter the agent's API name, for example `research-assistant`. This is not its
   display label or a classic `asst_...` identifier.
5. Optionally pin an agent version. Leaving it blank delegates version selection
   to Foundry; pinning is preferable when repeatability matters.
6. Choose a Relayna project if the service belongs to one. Choose caller
   authentication and save.

![Registered agent with a pinned version](assets/screenshots/foundry/registered-agent.png)

All Foundry modes require a route pattern ending in `/*`, such as
`/services/research-agent/*`. The UI generates this pattern. When using the admin
API, an exact pattern such as `/research-agent` is rejected because callers need
a child path such as `/responses` or `/systemone`.

The gateway inserts this reference into the upstream request:

```json
{"agent_reference":{"type":"agent_reference","name":"research-assistant","version":"1"}}
```

Clients cannot override the agent, model, instructions or tools in this mode.
Allowed request fields are `input`, `stream`, `store:false`, `metadata`,
`max_output_tokens` and Relayna's `guardrails` selection. The registered agent's
model and tools remain managed in Azure. Relayna's request-level model/tool
controls do not inspect the agent's internal tool calls; govern those through its
Azure definition and service access. Existing Bing grounding configuration stays
in Azure. Returned citation annotations pass through unchanged.

## 2B. Expose the Foundry Responses endpoint

Use **Register Foundry service**, choose a connection, and change **Integration
mode → Foundry endpoint passthrough**. Agent name/version fields disappear because
the client supplies its request definition.

![Foundry endpoint passthrough configuration](assets/screenshots/foundry/passthrough.png)

A request may supply a model deployment, `instructions`, `tools`, or a supported
`agent_reference`. Give this mode only to callers trusted to use the resources
available to the provider identity. Use a separate connection/project when
applications require different Azure resource boundaries.

## 2C. Register Microsoft Decision 1.1

1. [Deploy Microsoft-Decision-1.1](https://learn.microsoft.com/en-us/azure/foundry/foundry-models/how-to/use-foundry-models-microsoft-decision)
   and note the deployment name. Select **Services → Register Foundry service**.
2. Name the service `decision`, select the existing Azure Foundry connection
   for that resource, and choose **Microsoft Decision 1.1**. Keep the saved
   project endpoint. Gateway takes its host and calls
   `/providers/microsoft/v1/systemone` at the resource root.
3. Save the service and configure caller access below. Restrict **allowed models**
   to the deployment names callers should use. A project URL alone does not
   restrict access to deployments on the resource. **Verify connection** tests
   project access only. Check deployment access with the image example below.

New Microsoft Decision services default to **10 MiB** (10,485,760 bytes)
in both the Admin UI and the API. The limit applies to the entire JSON body.
Base64 adds about one third to the image size, so keep the combined raw images
below 7.5 MiB to leave room for the rest of the request.

Gateway validates the complete Decision request and sets `Content-Length` to
the byte count after any guardrail changes. Clients can send a fixed-length
or chunked upload. Gateway sends a fixed-length JSON body to Azure in both cases.
If Azure returns HTTP 400 `no_content_length_header`, check that all replicas
run [v1.11.1 or later](deployment.md#upgrade-to-1111)
([issue #198](https://github.com/Relayna/relayna-gateway/issues/198)).
Setting the header on the client alone does not fix affected replicas.

Existing services retain their saved limits. To change one, open **Services →
Edit → Max body bytes** or set `max_body_bytes` in the service API.
Stricter key, project and ingress limits still apply. Token admission estimates include encoded image
strings, so check input and per-minute limits too. Usage records use the
requested deployment name and token counts returned by Foundry when available.

## 2D. Register a model deployment

In **Providers → Configure → Configure deployment**, map a client alias
to one deployment and one supported API. For example, register service
`blue` for Responses with alias `public-model` and deployment `blue-01`.
Grant the caller access as described below and test with
`POST /services/blue/responses` using `model: "public-model"`. Gateway
sends `blue-01` to Azure and uses `public-model` for policy and usage.

See [deployment paths](admin-portal.md#configure-a-microsoft-foundry-deployment)
for Messages, chat completions and embeddings. To use the same alias on
a [canonical route](admin-portal.md#give-a-connection-exclusive-ownership-of-an-inference-route),
keep the service's default authentication, grant access to the service
and the canonical route, then assign the deployment as owner. Only a
Responses deployment can opt into [managed WebSockets](websocket-transport.md#managed-responses-takeover).

## 3. Configure caller access

![Services filtered to a registered Foundry agent with its Edit action](assets/screenshots/foundry/services.png)

Open the saved service's **Edit** action to configure permissions, authentication
profiles, request limits and pricing. All modes require an active,
unexpired Relayna virtual key with access to the service. In key policy, allow
`internal-service`, `/services/*`, and the specific service name; a profile binding
alone does not grant these permissions.

On a fresh database, the default inherited policy permits LiteLLM traffic.
For a dedicated Decision project, create a project policy layer with
`POST /admin-ui/admin/policy-layers` and use a key owned by that project.
Replace the UUID below with the Relayna project ID. Existing deployments
should check all inherited allowlists before changing a shared policy.

```json
{
  "kind": "project",
  "scope_id": "REPLACE_WITH_RELAYNA_PROJECT_UUID",
  "policy": {
    "allowed_routes": ["/services/*"],
    "allowed_providers": ["internal-service"]
  }
}
```

Link the `decision` service to the project. Allow the same route and provider
on the key, and include the Azure deployment name in `allowed_models`.
Choose the caller credentials according to the service profile.

- **Relayna key only:** send the assigned/permitted Relayna key. No Entra token is
  needed for this service's identity check.
- **Entra + Relayna key profile:** assign the key to an enabled profile and supply
  the required Entra audience/claims. Send the Entra JWT in `Authorization` and
  the Relayna key in the configured key header (default `X-Relayna-Key`).
- **Use gateway settings:** retains the gateway's existing identity behavior.

See [Authentication profiles](operations/authentication-profiles.md) for profile
creation, key selection, ownership restrictions and maintenance. A key belongs to
at most one profile per route; one profile can have many keys. Disabled profiles
and unassigned keys cannot invoke a service using explicit profiles.

Caller credentials are removed before forwarding. Azure receives a bearer token
for the configured gateway identity. There is **no on-behalf-of token exchange**;
tools requiring the original user's delegated Azure identity need a different
integration.

## Call a registered agent

For a key-only service:

```bash
curl "$RELAYNA_URL/services/research-agent/responses" \
  -H "Authorization: Bearer $RELAYNA_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"input":"Summarize the latest developments and cite your sources."}'
```

For streaming, add `"stream":true` and use `curl -N`. Relayna forwards SSE chunks
as they arrive without waiting for the complete response. Existing configured
post-call guardrails can still require buffering; choose guardrails appropriate
for a streaming application.

For passthrough:

```bash
curl "$RELAYNA_URL/services/foundry-responses/responses" \
  -H "Authorization: Bearer $RELAYNA_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"YOUR_DEPLOYMENT","input":"Hello","stream":false}'
```

For an Entra profile, replace the authorization header with
`Authorization: Bearer $ENTRA_JWT` and add `X-Relayna-Key: $RELAYNA_KEY` (or the
configured header name).

## Send an image to Microsoft Decision 1.1

For a key-only service named `decision`, set `RELAYNA_URL`, `RELAYNA_KEY` and
`DEPLOYMENT_NAME` in the environment. Run this Python example beside a local
`parcel.png` file.

```python
import base64
import json
import os
from pathlib import Path
from urllib.request import Request, urlopen

body = {
    "model": os.environ["DEPLOYMENT_NAME"],
    "state": {"photo": "image:parcel.png"},
    "assets": {
        "parcel.png": {
            "type": "image",
            "format": "png",
            "data_base64": base64.b64encode(Path("parcel.png").read_bytes()).decode("ascii"),
        }
    },
    "questions": {
        "label": {"type": "noul", "instructions": "Is a shipping label visible?"}
    },
}
request = Request(
    os.environ["RELAYNA_URL"].rstrip("/") + "/services/decision/systemone",
    data=json.dumps(body).encode(),
    headers={
        "Authorization": "Bearer " + os.environ["RELAYNA_KEY"],
        "Content-Type": "application/json",
    },
)
with urlopen(request, timeout=120) as response:
    print(json.load(response)["answers"]["label"]["noul"])
```

Use the plural `assets` map and raw base64 without a data URL prefix. Each
`image:<name>` must match an asset name. References can appear in `state`,
question instructions or `choice` criteria. Omit `assets` for text or JSON alone.
Decision returns JSON for `noul`, `choice` and `score` questions. The response
model can differ from your deployment name. Gateway accepts inline images only
and leaves format support, reference resolution and criteria validation to Foundry.
Avoid `input`, `stream`, `store`, query strings and external file URLs.

## Conversation and API boundaries

The agent and project passthrough modes support **stateless text invocation**. Relayna forces
`store:false` and rejects stored conversation IDs, previous response IDs,
background execution, item/file references and tool-result submissions. Send
history as inline user/assistant messages instead:

```json
{
  "input": [
    {"role":"user","content":"What is our topic?"},
    {"role":"assistant","content":"Azure Foundry integration."},
    {"role":"user","content":"Explain the next step."}
  ]
}
```

These two modes accept only inline text on `/services/NAME/responses`. Image/audio/file inputs, persisted conversations,
response retrieval/cancellation, agent creation, file management and Azure
management APIs are outside this route. No query parameters are accepted. The
upstream API path is fixed, so a caller cannot replace it with another Azure URL.

Public Azure project hostnames are supported. Sovereign-cloud hostnames are not
currently accepted. HTTP loopback endpoints are accepted solely for local mock
validation. TLS is used for real Azure connections.

Foundry POST calls are not automatically retried or sent to fallback services:
replaying an agent could run its tools twice. Azure HTTP errors and `Retry-After`
are forwarded. Relayna records traffic and available token usage, but does not
invent a token count or model/tool cost when Azure omits it. Usage inspection is
bounded to 64 KiB for a JSON response or an individual SSE data line; larger
payloads continue forwarding but may have unavailable usage. For predictable
billing, configure service pricing; model tokens alone do not include every
Azure tool charge.

## Admin API examples

Create a connection with `POST /admin-ui/admin/providers`:

```json
{
  "provider":"azure-foundry",
  "name":"Research Foundry",
  "base_url":"https://research-demo.services.ai.azure.com/api/projects/research",
  "enabled":true,
  "foundry":{
    "method":"workload_identity",
    "tenant_id":"11111111-1111-4111-8111-111111111111",
    "client_id":"22222222-2222-4222-8222-222222222222"
  }
}
```

For client-secret authentication, use `method:"client_secret"` and include the
write-only top-level `credential`. For VM managed identity, use
`method:"managed_identity"`, `tenant_id:null` and an optional `client_id`.

Create a service with `POST /admin-ui/admin/services`:

```json
{
  "name":"research-agent",
  "route_pattern":"/services/research-agent/*",
  "allowed_methods":["POST"],
  "access":{"skip_entra":true},
  "foundry":{
    "mode":"registered_agent",
    "provider_id":"REPLACE_WITH_CONNECTION_UUID",
    "agent_name":"research-assistant",
    "agent_version":"1"
  }
}
```

For passthrough, replace `foundry` with
`{"mode":"endpoint_passthrough","provider_id":"REPLACE_WITH_CONNECTION_UUID"}`.
For Decision, name the service `decision`, set the route to `/services/decision/*`
and use `{"mode":"microsoft_decision","provider_id":"REPLACE_WITH_CONNECTION_UUID"}`
as the entire `foundry` object.

Do not combine Foundry bindings with a generic upstream URL, static service
credential, fallback service, Accessa channel or Studio service ID. Configure
Azure credentials on the provider instead. PATCH the same resources to change a
connection, agent/version or integration mode. Existing service authentication
and key assignments remain in place.

## Troubleshooting

| Symptom | Cause and corrective action |
| --- | --- |
| `invalid_foundry_configuration` | Check the complete project endpoint, identity IDs, required secret and provider UUID. Use POST only. Remove generic upstream/credential/fallback/Accessa/Studio fields. The referenced provider must exist and be Azure Foundry. A disabled provider must be enabled before invocation. |
| `invalid_foundry_request` | Omit query strings. For `/systemone`, check the deployment name, state, questions and base64 assets. For `/responses`, send inline text. Remove state/background fields and, for registered agents, definition overrides such as `model`, `instructions` or `tools`. |
| `foundry_credential_unavailable` (502) | Check the client secret or workload assertion, Azure tenant/client IDs, federated credential configuration, VM IMDS access, and network connectivity. Token error bodies are intentionally not returned to callers. |
| Azure 401/403 | Check the gateway identity's Azure role/scope and the project's access configuration. Relayna profile claims and Azure RBAC are separate checks. |
| Azure 404 | Confirm the project endpoint, agent API name and pinned version exist in that project. |
| Azure 429 | Respect `Retry-After`; check model/tool capacity and Azure quotas. |
| Relayna denies a key | Check expiry/disabled state, project/service permissions, profile assignment and Enabled, then the profile's Entra requirements. |
| `provider_config_in_use` (409) on deletion | Reassign or delete referencing Foundry services first. Disable the provider to stop new invocations without removing configuration. |

## Upgrade and verification

Decision uses the existing Foundry binding JSON. The [v1.11.0 upgrade](deployment.md#upgrade-to-1110)
applies three migrations for route ownership.
Upgrade all replicas before saving a Decision binding. Before rolling back to
a version without this mode, delete or convert those bindings.

The original Foundry migration stores nullable Foundry configuration on
providers and services and adds a provider foreign key. Existing LiteLLM and
generic services retain their behavior.

The mock E2E test exercises real admin HTTP, PostgreSQL, Redis and Pingora against
local Azure token, Foundry Responses and Decision mocks:

```bash
DATABASE_URL=postgres://postgres:postgres@127.0.0.1:15432/relayna_gateway \
REDIS_URL=redis://127.0.0.1:16379/0 \
SSL_CERT_FILE=/etc/ssl/cert.pem \
cargo test -p gateway-api --test foundry_e2e
```

The database user must be able to create/drop the isolated test database. The test
sets a loopback-only `GATEWAY_FOUNDRY_MOCK_TOKEN_ENDPOINT`; real Azure project
connections ignore that override. Do not configure this variable in production.
Mock tests verify gateway contracts and streaming, not a particular tenant's
Azure RBAC, network, agent deployment or Bing tool setup. Validate one real Azure
invocation in your environment before production use.

Changing a saved connection from client-secret authentication to workload or
managed identity deletes its stored client secret. Switching back requires a
new secret; the previous credential is not restored.

## Convert a Foundry service to a normal upstream

Use the admin API `PATCH /admin-ui/admin/services/{name}` with `foundry: null`.
Omitting `foundry` retains the current binding; an object replaces it. To make the
converted service immediately routable, provide `upstream_base_url` and the new
service `credential` in the same patch. Its route, identity policy and assigned
keys are retained unless explicitly changed. Clearing only the binding leaves
an incomplete service that rejects calls until its upstream and credential are
configured. The Azure provider connection remains available to other services.

Example JSON body (use your normal authenticated admin API client):

```json
{
  "foundry": null,
  "upstream_base_url": "https://internal-service.example",
  "credential": "REPLACEMENT_SERVICE_SECRET"
}
```

## Service Edit Transactions

From 0.1.43, service edits validate the bound Azure Foundry provider using the
same PostgreSQL transaction as the service update and optional historical
repricing. A one-connection pool is sufficient; concurrent edits do not reserve
a second connection for this lookup. Invalid or non-Foundry bindings fail
without committing the service change. Service estimates follow the
[eight-decimal pricing contract](openapi-service-pricing.md#price-precision).
