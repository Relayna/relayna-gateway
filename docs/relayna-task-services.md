# Relayna Task Services

Register a Relayna SDK HTTP service to submit tasks, follow progress and
read results through Gateway. The SDK runs the worker and retains task
state. Gateway enforces access and serves task usage from its own ledger.
See the [portable services preview](#portable-services-preview) for mode
selection and the [local echo example](#run-locally) for a pinned Spooltail setup.

## Choose the API

For new clients, [submit through the global API](#global-task-api). Use
[service routes](#call-the-task-service) for capabilities and existing IDs
without a registration prefix. Both paths use the same SDK service. Submit
once, then keep the returned ID for every read and any retry.

| Connection | Credential | What to check |
| --- | --- | --- |
| Operator → private control listener (8081) | Scoped operator token | Service registration, project and key policy |
| Client → proxy listener (8080) | Virtual key and any required front-door identity | Capabilities, submission, status and usage |
| Gateway → private SDK origin | Registered service credential | The SDK and worker use the same backend and isolated service state |

The [interaction routes](#send-an-interaction) require a Gateway build with
interaction support and an SDK service that advertises it. For a local echo
worker, follow [Run locally](#run-locally) first. Keep the control listener
private and use synthetic inputs only.

## Portable services preview

Use Gateway 1.10.0 or later with a portable SDK service. The Docker preview runs all six services on Spooltail. Use a
separate disposable deployment for RabbitMQ and Redis tests. The pinned
echo example below predates portable discovery.
See the [service profile specification](https://github.com/Relayna/relayna-protocol/blob/0b1dc29a8ec69610cc1f774be7fd9ec31d6fbd36/docs/portable-services.md)
and [Gateway OpenAPI document](https://github.com/Relayna/relayna-protocol/blob/0b1dc29a8ec69610cc1f774be7fd9ec31d6fbd36/contracts/v1.0/gateway.openapi.yaml)
for the preview wire contract.

### Discover the mode

With the caller's key, request `GET /services/{service}/relayna/capabilities`.
Gateway forwards the SDK response unchanged. Here are the relevant fields
for a standard service on RabbitMQ and Redis.

```json
{
  "topology_kind": "rabbitmq_redis",
  "feature_flags": ["relayna.service.v1", "relayna.task_history.v1", "relayna.cancel.v1"],
  "service_profile": {
    "version": "1.0",
    "backend": "rabbitmq_redis",
    "mode": "standard",
    "title": "Report",
    "description": "Format supplied text as a report",
    "input_schema": {
      "type": "object",
      "properties": {"text": {"type": "string"}, "title": {"type": "string"}},
      "required": ["text"],
      "additionalProperties": false
    },
    "side_effects": "read_only",
    "output": "text",
    "cancellation": true
  }
}
```

Require both `relayna.service.v1` and a valid `service_profile` version
`1.0`. Its `backend` must match `topology_kind` and be either `spooltail` or
`rabbitmq_redis`. Only Spooltail services advertise native `spooltail.*`
features. Use the portable flags on either backend. If neither opt-in
marker is present, use the service's existing legacy contract. If only
one is present or the fields conflict, stop before submitting or offering
actions.

| Mode | Additional SDK discovery fields | Registration access | Client behavior |
| --- | --- | --- | --- |
| `standard` | Neither interaction nor conversation flag or descriptor | `relayna_tasks: true` | Submit the form and follow the task. Offer no interaction commands. |
| `interactive` | `relayna.interactions.v1` and `interaction` version `1.0` | `relayna_tasks: true` | Show only declared actions permitted by the current task. |
| `conversational` | Interactive pair plus `relayna.conversation.v1` and `conversation` version `1.0` | `relayna_tasks: true` and `relayna_conversation: true` | Bind every command to the current revision. Offer message, restore or finish only when supported and allowed. |

Build the form from the flat object in `service_profile.input_schema`.
An interaction descriptor must agree on title and schema. A conversation
descriptor must agree on `output` (`text` or `sources`) and `side_effects`
(`read_only` or `external`). Use actual result text or source material for
follow-ups. Never automatically run external actions or infer approval from
a read-only declaration.

Discovery describes the service. It cannot change key permissions or
registration settings. Gateway validates the interaction envelope on both
aliases. The SDK must omit or reject unsupported operations and enforce
live action and approval checks. For interactive and conversational
services, configure the SDK's `authorize_interaction` callback. A missing
callback or a denied command can yield 403 even with a valid Gateway grant.
Keep the SDK origin private and authenticate Gateway there.

When changing a registration to standard or interactive, explicitly set
`relayna_conversation: false` because an omitted access field retains its
previous value.

### Follow a portable task

For example, after [checking access](#check-access-before-submitting) for
a registration named `report`, send the following body once to
`POST /v1/tasks?service=report` with `Content-Type: application/json`.
Use a fresh local ID for each new task.

```json
{"task_id":"report~sample-1","payload":{"text":"A","title":"Sample"}}
```

1. Expect 202 with the same `task_id`. The equivalent submission URL is
   `/services/report/tasks`. Keep the full ID across aliases and retries.
2. Read `GET /v1/tasks/report~sample-1` or `GET /services/report/status/report~sample-1`.
   With `relayna.task_history.v1`, page through `GET /v1/tasks/report~sample-1/history`
   in batches of up to 64 events. URL-encode the last processed event ID as
   `after` for the next page. Resume `GET /v1/tasks/report~sample-1/events`
   with the same opaque ID in `Last-Event-ID`. Recover from a 410 or SSE
   gap using [retained history and latest status](#call-the-task-service).
3. Offer graceful cancellation only with both `cancellation: true` and
   `relayna.cancel.v1`. Send an empty `POST /v1/tasks/report~sample-1/cancel`
   and watch for the terminal event. Completion can win the race.
4. Read `GET /v1/tasks/report~sample-1/result` after completion and
   `GET /v1/tasks/report~sample-1/usage` for [Gateway accounting](#usage-and-pricing).
   The separate [revision usage](#read-revision-usage) route returns 404
   without conversation opt-in. Worker measurements never add to ledger totals.

For an interactive `review` task at `waiting_for_approval`, show the current
question and wait for the user's decision. If `approve` is allowed, copy
`event.meta.interaction.question.id` to `question_id` and the current
`revision` to `expected_revision`. For example, an explicit decline at
revision zero sends this body to `POST /v1/tasks/review~sample-2/interactions`.

```json
{
  "interaction_id": "decision-1",
  "action": "approve",
  "question_id": "q1",
  "expected_revision": 0,
  "input": {"approved": false}
}
```

Follow the [interaction receipt](#send-an-interaction) to a worker decision.
The review example has no finish command. For conversational services,
see [conversation commands and snapshots](#enable-conversation-commands).

## Register a Relayna Bridge

For SDK 1.19.0, use a **new isolated origin and registration**. Bridge
mode requires a verified delegated Entra user with a tenant, object ID,
expiry and the configured scope, plus the usual virtual key and explicit
service grant. Configure [endpoint identity](websocket-transport.md)
on every replica first. A shared key or an application role alone cannot
identify the owner. Keep the SDK private and authenticate Gateway there.
Do not point a second, less restrictive route at the same task state.

The example assumes an authenticated SDK origin on loopback, a configured
Entra verifier and an operator with service write permission. Set
`CONTROL`, `ADMIN`, `PROJECT_ID` and `BRIDGE_ACCESS_TOKEN` in the operator shell.
Use TLS outside loopback. Choose only the transports installed on this origin.

```bash
jq -n --arg project "$PROJECT_ID" '{
  name:"reports", project_id:$project, route_pattern:"/services/reports/*",
  upstream_base_url:"http://127.0.0.1:8090", allowed_methods:["GET","POST"],
  credential:env.BRIDGE_ACCESS_TOKEN, cost_mode:"none",
  access:{relayna_tasks:true, entra:{required_scopes:["invoke"]},
          relayna_bridge:{websocket:{},mcp_tasks:true}}
}' | curl -fsS -H "Authorization: Bearer $ADMIN" --json @- "$CONTROL/admin-ui/admin/services"
```

An empty `relayna_bridge` object enables ownership on portable HTTP and
SSE alone. The nested `websocket` object accepts the [normal socket limits](websocket-transport.md#registered-services).
Never set the generic sibling `access.websocket` on a task registration.
Conversation mode is separate. Grant streaming for SSE and WebSocket
and allow tools for MCP tools/call.
The SDK service must mount its portable router, and optionally
`status_websocket_router` and the stateless JSON `task_server` app at the
same origin. See the [runnable two-backend test](https://github.com/Relayna/relayna-gateway/tree/main/tests/bridge).
SDK 1.19.0 portable discovery does not attest to either optional mount.

With the caller's `PROXY`, `USER_JWT` and `RELAYNA_KEY`, discover the
user's task prefix. Keep the full ID for every retry, read and action.

```bash
auth=(-H "Authorization: Bearer $USER_JWT" -H "X-Relayna-Key: $RELAYNA_KEY")
prefix=$(curl -fsS "${auth[@]}" -o /dev/null -w '%header{x-relayna-task-prefix}' \
  "$PROXY/services/reports/relayna/capabilities")
test -n "$prefix" && task="$prefix.$(uuidgen)" &&
curl -fsS "${auth[@]}" --json "{\"task_id\":\"$task\",\"payload\":{\"month\":\"2026-11\"}}" \
  "$PROXY/v1/tasks?service=reports"
```

Append a dot and a fresh local ID, starting with an alphanumeric character.
Keep the complete ID within 256 characters. Gateway recomputes the prefix
from the registration name, tenant and user on every request. Knowing it
does not authorize access. Both aliases, including status, history, events,
result, usage, cancellation and approval, require that owner. The optional
socket is a receive-only SDK subscription at `/services/reports/ws/{task_id}`
with an optional URL-encoded `after` cursor. Reconnect with credentials
and the last processed event ID. The SDK sends ready, status or gap events.
Check Origin in the SDK callback. Never put credentials in a URL.

Gateway constructs `X-Relayna-Bridge-Principal` for proxied requests from
the verified identity and supplies the separate service credential.
Authenticate the service credential before reading this header in
`task_server(principal=...)`. Internal output reads use only the service
credential after Gateway checks ownership. Keep durable SDK owner records.
Do not use a constant principal. Use `POST /services/reports/mcp` with the
SDK 2026-07-28 protocol and matching MCP-Method and JSON-RPC method.
Only server/discover, tools/list, tools/call, tasks/get and tasks/cancel
are routed. MCP IDs stay in this owner-checked namespace. This requires
a standard cancellable read-only text service. An MCPBridge worker calling
a remote tool is independent of this agent interface.

For SDK 1.19 EffectBridge use only `approve` on the current question,
with `expected_revision: 0` and a Boolean `input.approved`. Gateway rejects
a missing or stale revision and checks that request filters preserve the
decision. Keep the original interaction ID on retries. The SDK authorizes
the action, checks question freshness and expiry, and seals the decision.
A 202 is a journal receipt. Confirm the applied or rejected decision in
history. A sealed journal can reject a retry even after a successful write.
Keep cancellation requests empty. Only history and socket subscriptions
accept an `after` query. Send one Last-Event-ID for SSE. Reconnect with a
fresh verified identity after expiry.

Existing task-only and generic registrations retain their access model.
No SQL changes are needed. Drain old work before switching. Existing
unprefixed IDs cannot be imported. For rollback, disable the registration,
drain sockets, then replace access without `relayna_bridge` while disabled
before rolling binaries back. Keep old state isolated. An enabled Bridge
rejects an access replacement that drops its ownership setting.

### Configure Bridge in the Admin UI

1. In **Discover → Services**, create a service on the isolated origin
   described above. Select GET and POST and enter the upstream credential.
   Under **Endpoint identity and transport** select **Require Entra** and
   enter the delegated scope. Keep Accessa and general WebSocket off.
2. Expand **Relayna Bridge and portable tasks**, choose **Relayna Bridge**
   and save. HTTP and SSE now use caller-owned IDs. **Portable tasks**
   retains the older contract without the Bridge ownership checks.
3. Edit the enabled service and select **Check saved capabilities**. The
   lookup uses the saved origin and secret even if you have unsaved edits.
   It requires service update permission and the normal session CSRF check.
   Gateway reads only the portable capabilities path, with a seven-second
   maximum timeout, no redirects and a 1 MiB limit. No worker runs.
4. Compare the backend, mode, history and cancellation flags with the
   deployment. MCP eligibility describes the profile only. Confirm the
   SDK mounts and principal callback separately. Select **WebSocket task
   updates** and set limits, or select **Agent-facing MCP Tasks**, or both.
   Save and exercise an allowed caller and a denied caller on every mount.

Existing registrations need no database migration. For migration, keep
the old service available to its existing clients until their tasks drain.
Do not reuse legacy IDs or expose Bridge state through a legacy registration.
If discovery fails, check permission, service state, GET access, credentials
and the SDK profile. A failed check leaves the draft and saved settings intact.

### Inspect Bridge activity

Use the existing Traffic history permission to read completed requests.
For example, from the control network, inspect the last page for reports.

```bash
curl -fsS -H "Authorization: Bearer $ADMIN" \
  "$CONTROL/admin-ui/admin/traffic/history?service=reports&limit=50" |
  jq '.[] | .diagnostics.bridge | select(. != null)'
```

| Field | Evidence |
| --- | --- |
| `transport` | HTTP, SSE, WebSocket or MCP Tasks request |
| `upstream_headers_ms` | Time to response headers on the last Gateway attempt, including connection setup |
| `gateway_retries` | Attempts after the first. Local responses have no upstream attempt |
| `worker_retry_attempt` | SDK failure metadata `spooltail_retry.attempt`, when present |
| `poll_events` | Number of explicit polling phase events observed in this response |
| `stream_sequence` | Highest reported streaming sequence observed in this response |
| `approval` | Latest waiting, applied, rejected or denied indication. Applied means the worker accepted a decision. A refusal can then yield denied |

A null field means the evidence was unavailable. Zero requires an actual
measurement. Gateway reads only complete successful status and history
documents within its existing 64 KiB response prefix and checks task IDs.
For live streams use Traffic duration, outcome and socket counters. Frame
payloads, task IDs, job handles, inputs, deltas and question text stay out
of Bridge diagnostics. The SDK does not expose the worker's remote call
latency or a universal retry counter. Use worker telemetry for those.
Never add observations from overlapping history pages or reconnects.
These diagnostics produce no usage events or charges of their own.

## Register the SDK service

Register the private HTTP origin. Keep broker addresses and credentials
out of registration metadata, discovery and client code. Configure the
SDK and worker with the same backend. Isolate Spooltail topics or RabbitMQ
queues and Redis state per service and trust boundary. Use a service Redis
store separate from Gateway's control Redis. Anyone granted access to a
registration can address its tasks by ID.

Drain active tasks before changing backends. To retain access to old IDs,
keep their registration pointed at the original state and use a new
registration for new work. Changing a backend does not migrate history.
In the trusted single-machine deployment, Studio uses the private SDK base
URL directly for `/relayna/capabilities` discovery and `/history/{task_id}` replay.

Send this example as JSON to `POST /admin-ui/admin/services` on the control
listener with an operator token that has `services:update`. Set the upstream
origin and service credential for your deployment. The example assumes
the SDK listens on port 9000 on the same host as Gateway. In a container,
loopback refers to that container. Stop if Gateway cannot reach the intended
SDK origin. A successful registration saves configuration without proving
that the worker is available.

```json
{
  "name": "example-tasks",
  "route_pattern": "/services/example-tasks/*",
  "upstream_base_url": "http://127.0.0.1:9000",
  "credential": "<registered-service credential>",
  "access": {"relayna_tasks": true},
  "allowed_methods": ["GET", "POST"],
  "timeout_ms": 120000,
  "cost_mode": "none",
  "endpoint_pricing_rules": [
    {"method": "POST", "path_template": "/tasks", "cost_mode": "fixed", "estimated_cost_usd": 0.01},
    {"method": "GET", "path_template": "/status/{task_id}", "cost_mode": "none"},
    {"method": "GET", "path_template": "/history/{task_id}", "cost_mode": "none"},
    {"method": "GET", "path_template": "/events/{task_id}", "cost_mode": "none"},
    {"method": "POST", "path_template": "/tasks/{task_id}/cancel", "cost_mode": "none"},
    {"method": "POST", "path_template": "/tasks/{task_id}/interactions", "cost_mode": "none"},
    {"method": "GET", "path_template": "/relayna/capabilities", "cost_mode": "none"}
  ]
}
```

Gateway removes the service prefix before forwarding and applies the
registration's upstream read timeout to the event stream. Include
`example-tasks` in each caller's effective service
allowlist through a project or individual key service link or an explicit
policy grant. The effective policy must allow `/services/*` and
`internal-service`. Enable `allow_streaming` for clients that open the event
stream. Gateway checks these permissions again on each request, including
reconnections.

On a fresh database, the default policy permits LiteLLM traffic. For a
dedicated task project, use `POST /admin-ui/admin/policy-layers` with
`policies:update` to set
`kind: project` and `scope_id` to the project UUID. Set the layer's
`policy.allowed_routes` to `["/services/*"]`,
`policy.allowed_providers` to `["internal-service"]`, and
`policy.allow_streaming` to `true` if the project needs SSE. Apply the
service grant and streaming permission to the key as well.

For example, after creating a dedicated project in **Discover → Projects**,
use its UUID for the layer above and for a project-owned key. On
`POST /admin-ui/admin/keys` (`keys:create`), set `owner_type` to `project`,
`project_id` to that UUID, and `expires_at` to a short-lived future UTC
timestamp. This is the key's `policy` object for the example.

```json
{
  "allowed_routes": ["/services/*"],
  "allowed_providers": ["internal-service"],
  "allowed_services": ["example-tasks"],
  "allow_streaming": true
}
```

Store the show-once `raw_key` securely. Do not log the creation response.
See [first-time admin setup](admin-portal.md#first-time-admin-setup-manual)
for the project, service link and policy simulator controls.

Upgrade all Gateway instances before enabling this setting. Before rolling
back to an earlier version, disable the task registrations and update each with
`"access": {"relayna_tasks": false}`, retaining any other access settings.

## Call the task service

Use a Relayna virtual key with the configured front-door authentication. The
examples use key-only authentication. With Entra enabled, send the Entra token
in `Authorization` and the Relayna key in the configured Relayna key header.

| Public operation under `/services/example-tasks` | SDK behavior |
| --- | --- |
| `GET /relayna/capabilities` | Returns this SDK registration's capability document. |
| `POST /tasks` | Returns `202 {"task_id":"..."}` after durable publication or confirmation of an equivalent submission. A conflicting submission for the same ID returns `409 {"detail":"..."}`. |
| `POST /tasks/{task_id}/interactions` | [Send an interaction](#send-an-interaction) to an existing task and receive the SDK receipt. |
| `POST /tasks/{task_id}/cancel` | Takes an empty body. Returns `202 {"task_id":"..."}` after durable acceptance of a cancellation request, or `409` if the SDK observes a terminal status before acceptance. SDKs that check task existence may return `404` for an unknown ID. |
| `GET /tasks/{task_id}/revisions/usage` | Read [worker measurements by revision](#read-revision-usage) on conversational task registrations. |
| `GET /status/{task_id}` | Returns `{task_id,event}`. The terminal event is `completed`, `failed`, or `cancelled` and includes the result when recorded. An ID with no status yet returns `404`. |
| `GET /history/{task_id}?after=<event_id>` | Returns `{task_id,count,events}` after the optional exclusive cursor. An unavailable cursor returns `410` with `detail.earliest_event_id`, which may be null. |
| `GET /events/{task_id}` | Streams SSE frames. Reconnect with `Last-Event-ID` to resume after that event. If replay is unavailable, the SDK emits an `event: gap` frame with `earliest_event_id`. Read latest status or request retained history to recover. |

A cancellation acknowledgment confirms the request. Read latest status or
follow SSE to see the outcome, including completion that won the race.

Submission requires a `task_id` and a JSON object in `payload`.
`created_at`, `service`, `task_type`, and `correlation_id` are optional.
`spec_version` defaults to `"1.0"`. Choose a stable `task_id` matching
`[A-Za-z0-9][A-Za-z0-9._~-]{0,255}`. Keep it and the effective submission
fields the same across retries, including any explicit `created_at`
timestamp. The SDK supplies a timestamp when omitted. If you include
`service`, it must match the service configured in the SDK instance. The
Gateway registration name may differ.

### Check access before submitting

From any directory in a private Bash session, load `RELAYNA_API_KEY` from
your secret manager. Keep shell tracing off. The helper sends the credential
through standard input. Use it only with the trusted local proxy below.
For Entra deployments, adapt the headers to the
[assigned profile](operations/authentication-profiles.md#credential-contract).

```bash
gateway=http://127.0.0.1:8080
base="$gateway/services/example-tasks"
task_call() {
  printf 'Authorization: Bearer %s\n' "${RELAYNA_API_KEY:?Load the virtual key first}" |
    curl --silent --show-error --max-time 15 --header @- "$@"
}
task_call --fail "$base/relayna/capabilities"
```

Expect HTTP 200 and the intended SDK capability document. For the reference
service, check `service_metadata.service_title` (`reference`) and
`supported_routes` for status, history and events. Stop on an unexpected
service, 401 or 403. Verify the listener, identity, service grant, methods
and effective policy before submitting. Keep this shell open for the
[global example](#global-task-api).

### Work with an existing service task

For an existing unqualified ID, set `task_id` to the exact returned ID. The
example reads status, history and usage without changing the task.

```bash
task_id=example.task-1
task_call --fail "$base/status/$task_id"
task_call --fail "$base/history/$task_id"
task_call --fail "$base/tasks/$task_id/usage"
```

To follow events, run `task_call --fail -N -H 'Accept: text/event-stream' "$base/events/$task_id"`.
The helper limits each connection to 15 seconds. To resume after an event
you processed, set `last_event_id` to its SSE `id` and reconnect.

```bash
task_call --fail -N -H 'Accept: text/event-stream' \
  -H "Last-Event-ID: ${last_event_id:?Set the last processed SSE ID}" \
  "$base/events/$task_id"
```

Only to cancel an authorized, nonterminal task on a service that supports
cancellation, run `task_call -X POST "$base/tasks/$task_id/cancel"`. Recheck
status after the acknowledgment.

Gateway forwards the SDK's HTTP statuses, response bodies, and SSE frames.
An SDK `503` during submission indicates that durable acceptance could not be
confirmed. Retry with the same task ID and request.

## Global Task API

Use the proxy listener and the same credentials and service grants as for
registered task routes. The effective policy continues to use `/services/*`
and `internal-service`. The service must have `access.relayna_tasks` enabled
and permit the HTTP method. SSE also requires streaming permission.

| Public operation | Behavior |
| --- | --- |
| `POST /v1/tasks?service=<registration>` | Submit the SDK envelope to the registration. The `task_id` must start with `<registration>~`. |
| `GET /v1/tasks/{task_id}` | Return latest status, including the terminal outcome when available. |
| `GET /v1/tasks/{task_id}/history` | Read retained history. Supports `?after=<event_id>`. |
| `GET /v1/tasks/{task_id}/events` | Stream SSE. Supports `Last-Event-ID`. |
| `POST /v1/tasks/{task_id}/cancel` | Request cancellation on an SDK service that enables it. |
| `POST /v1/tasks/{task_id}/interactions` | Send an interaction to the registration identified by the qualified task ID. |
| `GET /v1/tasks/{task_id}/usage` | Read the service-scoped Gateway ledger. |
| `GET /v1/tasks/{task_id}/revisions/usage` | Read [worker measurements by revision](#read-revision-usage) for this qualified ID. |
| `GET /v1/tasks/{task_id}/result` | Return `{task_id,result}` from retained terminal status. |
| `GET /v1/tasks/{task_id}/artifacts` | List attachment names from the terminal result. |
| `GET /v1/tasks/{task_id}/artifacts/{name}` | Download a named attachment. |

Send the registration as a query parameter on submission so Gateway can apply
its identity policy before reading the request body. The query parameter is
consumed by Gateway. The SDK envelope and task ID are passed upstream, so
retries use the same durable ID and SDK deduplication semantics. Omit the
optional envelope `service` unless you intend to assert the SDK's own service
name. Use the returned ID on subsequent calls. The entire ID remains subject
to the SDK's 256-byte task ID limit.

### Submit one task and verify the outcome

Use the same Bash session as [Check access](#check-access-before-submitting),
with OpenSSL and jq installed. Run the first block **once per new task**.
It creates a unique ID and keeps the submission body for a safe retry.

```bash
task_id="example-tasks~$(openssl rand -hex 12)"
body=$(jq -cn --arg id "$task_id" '{task_id:$id,payload:{value:21}}')
task_url="$gateway/v1/tasks/$task_id"
task_call --write-out '\nHTTP %{http_code}\n' -H 'Content-Type: application/json' \
  --data "$body" "$gateway/v1/tasks?service=example-tasks"
```

Expect **HTTP 202** and JSON containing that exact `task_id`. This confirms
acceptance. On a timeout or SDK 503, check status first. If a retry is
needed, repeat only the `task_call` command with the unchanged body. Stop on
a conflicting submission (409) and reconcile the original request.

```bash
task_call --write-out '\nHTTP %{http_code}\n' "$task_url"
```

Check `event.status`. A 404 immediately after acceptance can mean there is
no first event yet. For the local echo example, retry the **read** every
two seconds for up to 30 seconds. If still missing or processing, check the
worker and topic configuration. Stop on `failed` or `cancelled` and inspect
history. After `completed`, verify the output and accounting separately.

```bash
task_call --fail "$task_url/result" | jq -e '{task_id, result}'
task_call --fail "$task_url/history" | jq -e '{task_id, count}'
task_call --fail "$task_url/usage" | jq -e '{service, task_id, request_count, truncated}'
```

The SDK reference worker returns `{"echo":{"value":21}}` in `result`.
History records the worker's progress. Usage should eventually include the
accepted submission under `example-tasks`. An empty ledger is insufficient
evidence to resubmit. For an unexpected response, [investigate the request](operations/investigate-request.md)
using its request ID and time window.

Result and artifact routes return `409 task_result_pending` when the recorded
status is nonterminal. They return `404 task_output_not_found` when there is no
retained status or when the requested output is absent. A terminal result
without attachments returns an empty artifact list. These routes also work
under the service prefix at `/tasks/{task_id}/result` and
`/tasks/{task_id}/artifacts[/{name}]`, including for existing unqualified IDs.

### Send an interaction

Use an authorized registration name to read
`GET /services/{service}/relayna/capabilities`. Check for
`relayna.interactions.v1` in `feature_flags` and version `1.0` in the
top-level `interaction` object. Its `input_schema` describes submission
input. Each entry in `actions` describes an action and its input schema.
Use the registration name for routing, even when the SDK advertises a
different service name.

Read the latest status for the task. Check `event.meta.interaction.revision`,
any `allowed_actions`, and the current `question` if present. For example,
if the service offers `change_language` at revision 0, send this JSON to
`POST /v1/tasks/example-tasks~job-1/interactions` with
`Content-Type: application/json`. The equivalent service URL is
`/services/example-tasks/tasks/example-tasks~job-1/interactions`.

```json
{
  "interaction_id": "change-1",
  "action": "change_language",
  "input": {"language": "es"},
  "expected_revision": 0
}
```

Use task ID syntax for `interaction_id` and optional `question_id`.
Use lowercase snake case for `action`, an object for `input`, and a
nonnegative integer for `expected_revision`. It is optional unless the
[conversation contract](#enable-conversation-commands) or the action
requires it. For `answer` send
`{"answer":"..."}` in `input`. For `approve` send `{"approved":true}` or
`{"approved":false}`. Both require the current `question_id`. Use `{}`
for `pause` and `resume`. Use the separate `/cancel` route to cancel.

An HTTP 202 receipt such as
`{"task_id":"example-tasks~job-1","interaction_id":"change-1","status":"received","offset":17}`
confirms durable receipt. Follow status, history or SSE for the worker's
`feedback` event with the matching interaction ID and `applied` or
`rejected` disposition. The SDK and worker check the task's current
question, expiry, revision, and whether it still accepts input.
Rejection leaves the revision unchanged. Retry an uncertain delivery with
the same ID and unchanged body. A conflicting retry or new interaction on
a sealed task returns 409. Invalid input returns 422.

Both paths require the same explicit service grant, POST permission,
request limits and budget as submission. Anyone with this access can
address tasks on the registration by ID. Isolate registrations and
their task topics between trust boundaries. Keep interaction inputs
out of status metadata and logs.

### Enable conversation commands

Read `GET /services/{service}/relayna/capabilities` with the intended key.
Gateway passes through the SDK document. Look for both
`relayna.interactions.v1` and `relayna.conversation.v1` in `feature_flags`.
The top-level `conversation` object describes how that service handles a turn.
This example describes a worker that can edit a published draft.

```json
{
  "version": "1.0",
  "natural_language": true,
  "strategy": "incremental",
  "streaming": true,
  "revisions": true,
  "side_effects": "read_only",
  "output": "text"
}
```

Check the advertised actions and the task's current `allowed_actions` before
offering a command. A service can return sources, reexecute a query, or
postprocess an earlier result with an empty action list. Discovery grants
no permission to execute an external side effect or approve a task.

To validate conversation commands at Gateway, upgrade all instances first.
On the service registration set both flags, retaining its other access fields.

```json
{"access":{"relayna_tasks":true,"relayna_conversation":true}}
```

Verify the flags with `GET /admin-ui/admin/services/{service}`. An access
patch that omits either flag preserves it. Turning off task mode also clears
conversation validation. Before rolling back to an older Gateway, patch
`relayna_conversation` to `false` on participating registrations. Leave it
off for legacy services that define their own message or restore formats.
The setting also enables revision usage reads. SDK discovery stays unchanged.

Send commands to either [interaction URL](#send-an-interaction). With
conversation validation enabled, **every interaction** requires the current
`event.meta.interaction.revision` as `expected_revision`, starting at zero.
For a service with `natural_language: true` and a `message` action, send a
nonblank string in `input.text`. Match the worker's `event.message` reply
using `event.meta.conversation.reply_to` and the interaction ID. A read-only
question leaves both revisions unchanged.

This command restores snapshot 1 when the command revision is 5.

```json
{
  "interaction_id": "restore-1",
  "action": "restore",
  "expected_revision": 5,
  "input": {"content_revision": 1}
}
```

Gateway rejects malformed commands with 422 and prevents guardrail rewrites
from changing the restore target. The SDK and worker check current revision,
snapshot availability, approval gates and task sealing. On a stale decision,
refresh status before issuing a new command. A successful restore publishes
a **new** snapshot whose `parent_content_revision` points to the selected
snapshot. Only select published snapshots from the same task. Keep drafts
and partials private on gated tasks at the worker. Gateway forwards the
worker's public events to callers with the service grant.

Use these distinct fields when following either route family.

| Field | How to use it |
| --- | --- |
| `meta.interaction.revision` | Bind the next command to the current task state. |
| `meta.conversation.partial` and `sequence` | For each increasing sequence in the current revision, replace the preview with the full `result.text`. Clear it on supersession. Never finish or restore a partial. |
| `meta.conversation.content_revision` | Identify a complete snapshot, starting at 1 per task. Deduplicate reannouncements by task and content revision. |
| SSE `id` or history `event_id` | Resume with `Last-Event-ID` or `?after=` respectively. On a gap, reload status and retained history. |

For `output: sources`, `result.text` contains a JSON array of source objects
with `title`, `url` and `snippet`. The worker may also supply `result.sources`.
Treat retrieved content as untrusted data. Keep message text out of logs
and metadata. The coordinator owns session access and conversation history.

### Read revision usage

With both [conversation flags](#enable-conversation-commands) enabled, use
the same service grant and GET permission as for history. Send an empty body.
For a qualified ID, both commands return the same measurements.

```bash
task_call --fail "$task_url/revisions/usage"
task_call --fail "$base/tasks/$task_id/revisions/usage"
```

```json
{
  "task_id": "example-tasks~sample",
  "history_truncated": false,
  "revisions": [
    {"content_revision": 1, "latency_ms": 430, "input_tokens": 82, "output_tokens": 41},
    {"content_revision": 2, "latency_ms": 15, "reused_segments": 3}
  ]
}
```

Gateway reads the SDK's retained history using the registration credential.
It ignores client cursors and measurements. Each complete public text snapshot
in `running`, `revising` or `completed` can supply `meta.revision_usage`
alongside `meta.conversation`. Gateway returns the first valid report per
content revision in ascending order. A restore has its own revision.
Partials, replies without a snapshot and reports missing a nonnegative integer
`latency_ms` are skipped. Empty history or no usable reports gives an empty
array. Missing values are unknown, even when other fields report zero.

Latency measures worker rendering time in milliseconds. Optional fields are
nonnegative integer `input_tokens`, `output_tokens` and `reused_segments`,
a finite nonnegative `estimated_cost_usd` and a short model identifier
(up to 128 ASCII characters). Gateway omits invalid fields, unsafe model
identifiers and all other metadata and content. Use public model names only.
The read counts against request limits. It adds no token or cost charge, even
with endpoint pricing. Use `/usage` for the separate Gateway ledger.

Gateway follows the last event ID until an empty page, with one service
timeout, at most 16 pages of 1 MiB each and 1,024 distinct snapshots.
`history_truncated` flags an unfinished scan, a missing or repeated cursor,
an SDK cursor gap (410), or a detectable gap in snapshot numbers starting
at 1. Retention can remove all evidence of older events. A false flag cannot
guarantee complete accounting. A disabled conversation flag or SDK 404 gives
404. Oversized pages or responses above the caller's limit give 413.
Malformed or mismatched history gives 502 and a timeout gives 504.

### Publish and download attachments

A worker can publish small files using the reserved `_relayna_artifacts` map
in its JSON result. Its keys are attachment filenames and values are standard,
padded Base64. For example, a worker can return
`{"value":42,"_relayna_artifacts":{"notes.txt":"aGVsbG8K"}}`. The standalone
result omits this map. The normal SDK status and SSE still carry the original
SDK event.

Use filenames up to 128 bytes that start with a letter or digit and otherwise
contain letters, digits, dots, underscores, tildes, or hyphens. Each download
is limited to 512 KiB, and the complete SDK status response is limited to
1 MiB on these projection routes. Gateway returns the bytes as an attachment
with no caching. These attachments share broker retention with the task's
terminal status, and access is scoped to the same service grant as status.
Cell launcher manifests remain separate evidence. A worker must include bytes
in its task result for these download routes to serve them.

## Inspect a task in the Admin portal

Open **Monitor → Usage & cost → Task drilldown**. Enter the task ID and
select **View task details**. For an ID without a service prefix, enter
its Gateway task service registration as well. A correlated request in
**Recent requests** also offers a **Task** action.

The drawer shows the latest SDK status, timestamp and attempt when available,
and the terminal JSON result. Select **Refresh task** to read the latest
status. Select **Download** beside an artifact to save the file using the
current admin session. The result excludes the attachment encoding and each
listed file is served through the same size and name checks as the task API.

Task detail and artifact access require an active administrator session or
an operator token with the `tasks:read` scope. The scope grants access across
enabled Relayna task registrations, so grant it only to operators who need
the task outputs. `usage:read` continues to govern request and spend records.

To reproduce the screenshot without submitting work, [start the read-only
console fixture](operations/investigate-request.md#reproduce-the-example).
In **Task drilldown**, enter `design-task-2` and `catalog-search` as the task ID
and service, then choose **View task details**.

[![Gateway v1.9.0 Task details for design-task-2 on catalog-search, with completed status, a synthetic result and report.txt](assets/screenshots/v1.9.0/task.png)](assets/screenshots/v1.9.0/task.png)

*Task details, v1.9.0 fixture. The attempt, result and downloadable file
come from the preview. The local echo worker returns JSON without a file.*

## Usage and pricing

The example uses [endpoint pricing](openapi-service-pricing.md) to price each
forwarded submission at USD 0.01. The other operations in the example are
unpriced. Retries can generate separate usage rows and charges even when the
SDK recognizes them as the same task. Apply existing request rate limits and
daily or monthly key budgets to govern HTTP usage and permitted model spend.

`GET /tasks/{task_id}/usage` under the registration prefix reads the Gateway
ledger for the authorized service and exact task ID. It returns `service`,
`task_id`, `request_count`, `input_tokens`, `output_tokens`, `total_tokens`,
`estimated_cost_usd`, `observations`, and `truncated`. Counts and cost
summarize the entire scope. An empty ledger returns zero counts, an empty
array, and null cost. The SDK status endpoint determines whether a task exists.

The response carries up to 100 of the newest observations. Each contains
`request_id`, `trace_id`, `created_at`, `route`, `provider`, `model`,
`http_method`, `endpoint_path`, `status_code`, `run_id`, `input_tokens`,
`output_tokens`, `total_tokens`, and `estimated_cost_usd`. Fields that do
not apply are null. Gateway records submission and cancellation observations
after an SDK acknowledgment. Both interaction URLs use the same rule for
`message`, `restore` and other commands. Set pricing on the
`POST /tasks/{task_id}/interactions` endpoint. The example sets
`cost_mode` to `none`. Each retry is a separate HTTP request. Only a
complete SDK 202 receipt of at most 1 KiB with matching task and interaction
IDs, `status: received` and a nonnegative integer offset enters the task ledger.
SDK errors still appear in ordinary request usage. Ledger writes can become
visible after the client receives its HTTP response. Studio can read the same task through the
private `GET /admin-ui/admin/usage/events?task_id=...&service=...` API with
a `usage:read` operator token.

### Attribute trusted Cell inference

Give the Cell inference bridge a dedicated virtual key. For managed Chat
Completions, allow `/v1/chat/completions`, the selected provider
(`openai-compatible` or `litellm`), the configured model, and exactly one task service in its effective
service allowlist. Apply model, request, and budget limits to that key and
disable streaming and tools for the nonstreaming bridge.

Keep the bridge key and `RELAYNA_WORKER_TOKEN` outside the workload.
The bridge sends `X-Relayna-Worker-Token`, `X-Relayna-Task-Service` with the
Gateway registration name, `X-Relayna-Task-Id`, and `X-Relayna-Run-Id` with
the attempt ID. Gateway associates model usage with the task only when it
verifies the worker token and confirms the key's sole service grant matches
the enabled task registration. Requests still undergo regular inference
policy checks. A workload calls the Cell bridge with its model request.

## Run locally

1. From the Gateway checkout, [start a development instance](getting-started.md#start-postgresql)
   with dedicated stores and an operator token. Use the development listeners
   on 8080 and 8081. The disposable readiness check uses different ports and
   keeps its token private.
2. From a [Relayna SDK 1.17.0 checkout](https://github.com/Relayna/relayna-sdk/tree/sdk-v1.17.0),
   use Python 3.13+, uv and the GitHub CLI. Run `uv sync --locked --extra spooltail`
   and `uv run --no-sync relayna-install-spooltail`. Follow the [SDK Spooltail guide](https://github.com/Relayna/relayna-sdk/blob/sdk-v1.17.0/docs/spooltail.md#install-and-start-spooltail)
   to start a private Spooltail 0.0.8 broker. Use the guide's loopback gRPC listener on 7443.
3. In another terminal at the SDK checkout root, start the HTTP service and
   its built-in echo worker. Leave Cell and cancellation settings unset for
   this example.

```bash
uv run --no-sync --with uvicorn uvicorn --app-dir examples \
  spooltail_service:app --host 127.0.0.1 --port 9000
```

Wait for application startup to complete, then [register the SDK service](#register-the-sdk-service).
After testing, revoke the temporary virtual key, stop the local processes with
Ctrl+C and retire only the resources created for the exercise.

For [Studio](https://github.com/Relayna/relayna-studio) integration, use the
SDK URL reachable from the Gateway process for `upstream_base_url` and the private SDK base URL reachable
from Studio for discovery and replay. Use separate keys for public task calls
and the trusted inference bridge.
