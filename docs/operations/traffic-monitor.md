# Live traffic monitor

Open **Monitor → Traffic** in Admin UI. The live table shows incoming proxy
requests before authentication, current processing stage, upstream attempts,
client and upstream HTTP statuses, elapsed time, and failure/recording reasons.
Use **Inspect** for the timeline, project/key attribution and gateway instance.
Filter by request ID, service, project/key UUID, HTTP status or failure reason;
leading/trailing whitespace in pasted values is removed when applying filters.
A newly entered key is preserved when its project is submitted at the same time;
an unchanged key from the old project is cleared on project changes.
Click a reason count to filter its requests, then click the highlighted count
again to clear that reason while preserving other filters. The selected reason
remains removable even with zero matching records. **Pause** freezes the live display;
**Resume** reconnects and reports missed updates.

For request and response previews, open [Request log](request-log.md)
and search for the completed request ID. Traffic itself stays metadata-only.

## Window filters

In **Active** and the **Live journal**, Window from / to apply to request start
time. Leave both blank to include old open sessions. Explicit bounds are sent
as ISO timestamps on Active loads, Older/Newest navigation and polling; journal
rows use the same start-time filtering. In **Recent completed**, bounds apply to
completion time, so an old session closed within the window stays discoverable.
**Saved history by arrival** retains request start-time browsing. Older pages
stay frozen; a fixed end time freezes completed-history refresh.

## Request investigation

For a worked example with screenshots and API queries, [investigate a
policy denial](investigate-request.md) from Overview through Usage and Traffic.

The **Routing mode** column distinguishes gateway-managed requests from LiteLLM
passthrough using recorded request metadata. Passthrough token/cost details say
**Not metered by gateway**, including when no Usage row exists. Historical or
unresolved modes show **Not recorded**. Terminal logs include `relayna.routing_mode`.

**Traffic → Inspect** and **Usage & cost → Inspect request** share one investigation
layout: outcome and HTTP statuses, request context, network/response timing,
event timeline, usage and estimated cost, policy/guardrails, routing decisions,
and expandable raw diagnostics/hashes. Copy actions export only the sanitized
metadata displayed in the panel. Project names are resolved from the current
inventory; IDs remain visible for correlation.

New Usage diagnostics contain `traffic_id`, the gateway's unique internal ID.
The drawer uses that ID to find the exact saved Traffic record, even when a
client reuses its `x-request-id`. Completed Traffic records include their own
allowlisted usage and debug snapshots. Missing/older Traffic records do not
prevent opening Usage metadata. Legacy Usage records without `traffic_id` are
not joined to arbitrary request-ID-only snapshots; the existing Health debug
lookup remains available and is explicitly labeled as a legacy snapshot.

### Investigate a 429

Search for the request ID and check the failure source and code. For
`token_rate_limit_exceeded`, **Token rate limit** shows the request estimate,
the effective tokens-per-minute limit after policy resolution and the minute
total including this attempt. These values come from
`diagnostics.token_rate_limit` in Traffic and Usage. Older records can lack
this detail. Rejected attempts increase the minute total, so it can exceed
reported provider usage. Check other requests on the same key in the same UTC
minute and review inherited limits before raising the key's TPM.

`rate_limit_exceeded` indicates a request or connection limit.
`source_rate_limit_exceeded` indicates source throttling before authentication.
An upstream HTTP 429 with `upstream_http_error` comes from the upstream service
or provider. Check its quota and retry instructions.

### Timing definitions

Hostname resolution currently uses the first returned address, matching the
previous Pingora 0.8.0 peer construction. The timing instrumentation does not add
address rotation or automatic retries across a hostname's other A/AAAA records.

Each upstream attempt captures up to the following values:

| Field | Meaning |
| --- | --- |
| DNS resolution | Elapsed asynchronous hostname lookup, including the OS resolver/cache. IP literals report “Not needed.” Resolution precedes connection-pool lookup, so it may occur even if the connection is reused. |
| TCP connect | Socket preparation hook to TCP-established timestamp on a new connection. This excludes DNS and TLS. |
| TLS handshake | TCP-established to TLS-established timestamps on a new TLS connection. Plain HTTP reports “Not used.” |
| Response headers | Attempt start to receipt of upstream response headers, including resolution, connection and request transmission. |
| First body byte | Attempt start to receipt of the first nonempty upstream body chunk. |
| First content token | Attempt start to the first complete supported SSE event containing output text or tool-argument content; role-only events, comments and keepalives are excluded. |
| Attempt duration | Attempt start until its failure/retry or terminal gateway logging; the successful attempt includes downstream delivery. |

Connection reuse reports **Reused connection** for TCP and TLS, without copying
measurements from the original connection. Unavailable values report **Not
recorded**, including incomplete connection handshakes and older records. TCP/TLS
measurement uses connection timestamps; invalid clock ordering produces no value.
DNS/TCP/TLS durations are stored in microseconds and displayed in milliseconds;
request milestones use a monotonic elapsed clock. DNS errors are classified at
the resolution stage, and lookup is bounded by the configured route timeout.

HTTPS upstreams use Pingora's Rustls backend with certificate-chain and hostname
verification enabled. The connector uses platform trust roots (including
`SSL_CERT_FILE` / `SSL_CERT_DIR` overrides). Connection errors return a failed
request or use the configured fallback; they do not leave retry decisions unset.

The token observer reads at most the first 64 KiB per attempt, retains only an
incomplete SSE event, and never waits for a full response or modifies chunks. It handles
Chat Completions, Responses text/tool deltas and Anthropic content deltas. Unknown
formats, content after that observation limit, and non-streaming JSON have no
first-content-token measurement. This is an upstream observation, not a claim
that the client has rendered the token. Attempt timings retain the latest 32
attempts and the drawer reports truncation.

## Understanding a failure

A 503 can originate from different places. `gateway_overloaded` means the
body-processing admission limit was exhausted. `control_state_unavailable` means
the gateway could not access rate-limit or budget state; the failure stage tells
you which operation failed. `upstream_http_error` with upstream status 503 means
an upstream response was actually received. Connection refusal, TLS certificate
failure, timeout, write failure, and interrupted responses have separate codes.

The timeline distinguishes selecting an upstream connection, establishing it,
preparing request headers, and receiving its response. Preparation does **not**
prove upstream application receipt. Each connection selection has an attempt
number, including retries/fallbacks. No attempt means the request was rejected
before upstream connection selection. A client disconnect can leave delivery
unknown; the monitor never invents a delivered status.

Client HTTP status is independent of outcome. A streamed response may have
already sent **200** when upstream closes; it appears as **stream interrupted**
and its usage row is a failure. The monitor does not buffer the stream.

Gateway errors include `x-request-id` and `x-relayna-request-id`, and the JSON
error includes the correlation ID. Existing valid `x-request-id` values are
preserved (1–128 ASCII letters/digits or `-_.:`); other values receive a generated
ID. Search that ID in Traffic or gateway JSON logs. Internal diagnostic IDs are
unique even when callers reuse correlation IDs. Provider response bodies are
passed through unchanged; detailed internal diagnostics remain admin-only.

A 503 generated by an ingress or load balancer **before** reaching the gateway
requires that component's logs. A gateway process crash may also prevent a
terminal diagnostic from being emitted.

## Live scope, history and gaps

**Active · all instances** is the default view. Select HTTP/SSE or WebSocket,
an individual process or all reporting processes, and project/service/key
filters. A dedicated registry retains active summaries independently of recent
completion volume and journal churn. Each protocol has a 2,048-record / 2 MiB
summary budget. Counts are independent of retained rows; saturation, partial
coverage, stale sources, and unknown filtered counts are explicit. Use Older
and Newest for bounded active pages. Older pages stay fixed until Newest.

**Recent completed · all instances** uses completion time with a default
30-minute window. A session opened yesterday and closed now appears in this
window. Set the time range for longer history and use Older/Newest. Historical
records without completion timestamps remain accessible through start-time
history; no end timestamp is invented. Durable retention remains operator-managed.

**Live journal · one instance** retains the released process-local SSE behavior.
Its process UUID changes on restart. Session affinity stabilizes one process;
it does not supply fleet coverage. All records and failure logs carry process
identity. See [Gateway monitoring](gateway-monitoring.md#multiple-gateway-instances)
for the bounded Redis publication, freshness, and cluster failure semantics.

The process journal keeps the latest **512 lifecycle updates**. Each update
contains the retained request timeline (up to **32 steps**); the browser displays
up to **200 requests** in this legacy journal view. This window can evict older
updates; use the independent Active view to find long-lived requests. Reason
counts in the journal refer only to displayed records. Truncated timelines,
journal eviction, replay gaps, instance changes and
disconnected streams are explicitly reported. Pausing, overflow or reconnecting
may therefore lose intermediate observations.

The legacy history API still defaults to a 24-hour start-time lookback and
returns 100 completed PostgreSQL rows per page. The new UI opts into completion
time and its 30-minute default. Request IDs are exact matches
in history (substring matches in live/active snapshots). Anonymous failures
have nullable key/project IDs and never create fabricated billing identities.
Records from before this release have no diagnostic history.

## Storage failures

Terminal failures are logged before database operations. Usage, debug bundle and
traffic writes each have a two-second timeout; failed writes emit
`gateway diagnostic recording failed` with a fixed destination name. The live
record shows **Recording failed** and lists affected destinations. Recording is
best effort: a timeout can have an uncertain commit outcome, and a failed write
is not retried automatically. A disconnected browser cannot recover an evicted
record that also failed persistence; retain process logs using your existing log
collector.

The in-process journal does not depend on PostgreSQL or Redis. Admin authorization
still uses existing identity storage: during a PostgreSQL outage, an already-open
feed can continue until its authorization lease expires, but new connections may
fail. Process logs remain the independent diagnostic source.

## Access, data and deployment

Traffic APIs require the existing `usage:read` operator scope or an active admin
portal session (with the existing CSRF header). Owner-only sessions cannot read
unattributed or other-project traffic. The UI uses authenticated fetch streaming,
never query-string credentials. Streams expire after 30 seconds and reconnect
through authorization again; revocations take effect at the next connection.
There are at most 32 simultaneous live viewers per process. Responses are marked
private/no-store; configure your ingress to pass `text/event-stream` without
buffering and allow streaming connections. The browser reports a disconnect if
it receives no data for 12 seconds.

Diagnostic records contain no request/response bodies, auth headers, query
strings, raw transport error messages, or raw unresolved request paths. Endpoints
are bounded route templates; service names and identity IDs are metadata. Treat
correlation IDs as metadata, not a place to put secrets. Existing optional Entra
authorization debugging remains a separate, explicitly enabled feature.

The additive SQLx migration adds nullable diagnostic attributes inside a
`diagnostics` JSON object on usage records and creates `request_traffic` with
indexes for time, request ID and failures. Existing usage records read with empty
diagnostics; existing CSV columns remain unchanged. Apply the migration through
the normal startup migration flow. Old binaries can continue using existing
columns. To roll back the application, keep the additive table/column until
retention and reader requirements allow removal.

History retention is operator-managed, like usage history. Set a retention policy
appropriate to traffic volume; for example, schedule bounded deletion of records
older than seven days and monitor database size:

```sql
DELETE FROM request_traffic WHERE id IN (
  SELECT id FROM request_traffic
  WHERE started_at < now() - interval '7 days'
  ORDER BY started_at LIMIT 10000
);
```

## API reference

- `GET /admin-ui/admin/traffic/live`: SSE `traffic` events, each containing
  `instance_id`, `cursor`, `gap`, `evicted_updates` and deduplicated request `rows`.
  Send `Last-Event-ID` with the previous cursor to resume; the server reports a gap
  if that cursor has expired or belongs to another process.
- `GET /admin-ui/admin/traffic/history`: completed diagnostic rows. Optional
  filters: `id` (internal diagnostic UUID), `request_id`, `service`, `project_id`, `key_id`, `status`,
  `failures_only`, `failure_code`, `from`, `to`. `limit` is 1–200 (default 100).
  An exact `id` lookup omits the default 24-hour lookback unless `from` is supplied;
  it still requires the same admin authorization.
  Pass both `before` (last row's start time) and `before_id` for stable pagination.
  Add `time_basis=completed` to filter/order/page using recorded completion time;
  `before` then means the last row's `completed_at`. Optional `protocol` accepts
  `http`, `websocket`, or `unknown`. Omitted time basis preserves released behavior.
- `GET /admin-ui/admin/traffic/cluster`: bounded active snapshots across reporting
  instances, with `instance_id=all|<process-uuid>`, the existing scope filters,
  protocol selection, coverage and before/before_id pagination. See
  [Gateway monitoring](gateway-monitoring.md).
- Usage JSON responses now include `diagnostics`: `failure_stage`, `failure_code`,
  `failure_source`, `outcome`, `upstream_status`, `instance_id`, optional
  `traffic_id`, and optional `routing_mode` (`managed_by_gateway` or
  `litellm_passthrough`). Missing modes remain unknown. Traffic records add
  defaulted `upstream_timings`, `usage`,
  `debug_bundle`, and masked `key_prefix` fields inside their existing JSON.
  These additions need no schema migration; older saved records remain readable.

## Accessa WebSocket and endpoint identity diagnostics

Open **Inspect** in Traffic or **Inspect request** in Usage & cost to see WebSocket
duration, directional frame bytes, average transfer rates, activity, frame counts,
close cause and expiry. Traffic samples live connections; Usage retains terminal
measurements. Upstream idle remaining is an estimate, and session expiry is
checked on frame activity. Bytes include frame headers but exclude HTTP/TLS
overhead. These counters do not represent billed tokens.

From v0.1.46, registered service and caller-owned LiteLLM sockets expose the
same transport measurements. Service Usage rows contain connection metadata
without tokens or cost. Caller-owned LiteLLM sessions appear in Traffic without
a Relayna key identity or per-key Usage row; LiteLLM owns their accounting. See
[WebSocket transport](../websocket-transport.md) for configuration and limits.

Entra details compare the endpoint requirements with successfully verified
audience, scopes, roles, groups, identifiers and expiry. Failed verification shows
the requirements and failure without unverified claims. Tokens and payloads are
excluded; old records may lack these optional fields. Gateway-inherited policy
requirements are not captured. See [Accessa monitoring](../accessa-channels.md)
for claim bounds and rollout guidance.

See [route authentication profiles](authentication-profiles.md) for per-route
caller assignments and historical profile/verification snapshots.

Applied project/key UUIDs are normalized to lowercase, and HTTP status filters
use their numeric value (for example, `0503` matches `503`). Changing a history
filter resets pagination; Older is unavailable while the new page loads, so a
previous filter's cursor cannot skip the new results. Dates apply only to saved
history, and Active only applies to live requests.
