# Request log

Use **Monitor → Request log** to inspect a completed LLM call or registered
service request. Start in [Traffic](traffic-monitor.md) for active requests
or the live timeline. Use **Usage & cost** for accounting.

!!! warning "Review before sending production traffic"
    Eligible request and response previews are **on by default**. Gateway
    masks recognized sensitive data, but a detector can miss personal data
    or confidential text. Treat previews, database copies and backups as
    sensitive. Review access and retention with the data owner before rollout.
    For workloads that must never store bodies, disable capture before routing
    traffic to the upgraded instance. Encrypted originals are **off by default**.

## Investigate one call

1. Select the workspace project and completion time range. Use a window of up
   to seven days. **Refresh** updates the window and results. Paste a request
   ID into search, or search for a project, virtual key name or ID, connection,
   provider, service, model, endpoint or HTTP status. Search scans metadata only.
   Never paste a credential or payload.
2. Choose **List** to browse, **Compact** to scan many calls or **Details** to
   see more context per call. Use **Filters** to select one or more values per
   dimension. Values within a dimension match any selection. Different dimensions
   must all match. Choose **Group by** to nest up to two dimensions, for example
   project then virtual key, or provider then service. Counts and failure totals
   cover the entire filtered interval. Each page holds up to 100 calls.
3. Open a call and check the outcome, client HTTP status, upstream attempts,
   timing, usage and any recording failure. A stream may have sent HTTP 200
   before interruption. Filter by **Outcome** to find these failures. A repeated
   client request ID can identify several calls. The inspector uses the unique
   Traffic ID for the selected call.
4. Open the request or response preview separately. Use **Compare** to inspect
   both sides together. Opening a preview records an audit event. Switching
   rows clears the previous inspection. There is no bulk reveal, payload
   export or content search.

A missing preview can mean an unsupported route, a disabled side, an empty
body, an oversized or incomplete message, a failed safety check, expiry, a
pending write or a skipped capture. **Partial** indicates an interrupted
response. Only safely parsed data can appear. Earlier Traffic history has
no backfilled content. Records without a completion time stay in Traffic.

## Set a capture policy

Open **Settings → Request logging**. Settings apply across the deployment,
including when the workspace has a project selected. Confirm the changes
after reviewing the summary. A conflicting edit requires a reload.

| Control | Default | Effect |
| --- | --- | --- |
| Capture request log content | On | The master switch overrides every scope. Off stops new captures of content and hides existing bodies. Traffic, Usage and Audit remain available. |
| Request and response | Both on | Select the sides to retain independently. |
| Preview retention | 7 days | Choose 1–30 days from completion. |
| Body limit | 65,536 bytes per side | Choose 1,024–65,536. A side over the limit is skipped in full. |
| Tool calls and results | Off | Only enable after reviewing the data tools return. |
| Retain originals | Off | Requires a mounted keyring. Choose 1–24 hours from completion. |
| Allow reveal | Off | Also requires original retention, a matching key and an authorized portal administrator. |

Use provider, saved connection and service overrides for exceptions. An
unset value inherits the default. Explicit overrides replace the default
for that control. If multiple overrides apply, a denial wins and the shortest
explicit retention wins. A service can keep responses while excluding
requests, for example. To keep originals only for one approved service,
leave both original controls off by default and enable them for that service.
Use the master switch to suspend content access everywhere.

Retention edits apply to future captures. Re-enabling a side can make
previous unexpired content readable again. **Changing field rules, text
patterns, service allowlists or tool inclusion permanently hides all earlier
bodies through the API**, across all projects. Older copies still expire on
their original schedule. A settings change cannot recall a copy already
displayed to an administrator.

### What survives capture

- Gateway observes supported forwarded requests after buffered guardrail
  rewrites. It does not capture transport headers, URL query strings or
  credentials injected by Gateway. Authentication failures and local blocks
  have metadata only. WebSocket frames, embedding calls, wildcard LiteLLM
  passthrough and unsupported routes have no body inspection.
- Supported LLM JSON is projected to selected input, output, model, generation
  and error fields. System and developer messages, hidden reasoning, binary
  attachments and recognized credential fields are permanently excluded.
  Supported streamed text deltas are combined before masking. Gateway drops
  incomplete events. A reveal cannot reconstruct discarded data or raw frames.
- Registered services support JSON, plain text and supported JSON event
  streams. Binary, multipart and encoded bodies are skipped. Use a service
  field allowlist to restrict JSON to approved paths such as
  `items[*].status`. Selecting an object allows its subtree. Prefer individual
  leaves. An empty allowlist excludes all fields. Plain text is excluded when
  an allowlist applies.
- Built-in detection removes recognized secrets and masks common identifiers
  such as emails, phone numbers, payment and identity data. Repeated values
  may share a numbered placeholder within a request and its response. A new
  call starts a new set. Arbitrary free text can still contain sensitive data.
- Field rules match a case-insensitive field name or dotted path with `[*]`
  for arrays. **Remove** excludes it from both copies. **Redact** replaces
  it in previews. **Pseudonymize** assigns a local identifier in previews.
  Text patterns mask matching values in previews. Configure up to 32 rules,
  including up to eight bounded regular expressions of at most 192 bytes.
  Avoid sensitive literals in rule definitions. Use an allowlist or turn
  capture off when reliable exclusion is essential.

## Access and audit

| Action | Required admin access |
| --- | --- |
| Search metadata | `usage:read` |
| Inspect previews and filter by content availability | `usage:read` and `gateway.logs.content.read` |
| Read and change settings | `gateway.logs.manage` |
| Reveal one side | Preview scopes and `gateway.logs.content.reveal`, an active portal administrator on the deployment allowlist, and an effective policy permitting reveal |
| Review audit history | `audit:read` |

An operator token with wildcard scope can inspect previews and configure
policy. It cannot reveal an original. Owner dashboards, monitoring identities
and service management grants do not gain content access. Keep privileged
operator tokens restricted. Use a protected control plane and TLS.

For an authorized investigation, open the preview and choose **Reveal request…**
or **Reveal response…**. Read the warning, select an incident, support or
redaction review reason, then choose **Reveal and audit**. **Hide now** clears
the display. It also clears on loss of focus, closing the inspector, changing
rows, expiry or after 60 seconds, whichever comes first. The timer limits
the display. It cannot prevent a person from copying data they received.

Review `request_logs:configure`, `request_logs:preview` and
`request_logs:reveal` in **Audit log**. Gateway records the actor, timestamp,
target, side, reason when applicable and access outcome for authenticated
content attempts. The API commits the audit entry before returning content.
If authorization, decryption or audit persistence fails, the API withholds the
content. Audit records contain no body, key material or free-text justification.
Settings events summarize changes without recording text patterns.

## Enable encrypted originals

Skip this section for preview-only deployments. Plan a short retention window,
a small group of named responders and a protected secret mount. Configure
the same values on **every replica** before enabling the policy.

1. Generate a separate random 32-byte AES key in your secret manager. Mount
   the keyring as a read-only JSON file accessible to the Gateway process
   (UID 10001 in the container). Keep it separate from database backups and
   repository files. The document has an `active` version name and a `keys`
   map from version name to standard Base64 key material. Use 1–16 keys. Names
   allow 1–48 ASCII letters, digits, underscores or hyphens. The file limit is
   16 KiB. The following command creates a local file with an exclusive open
   and restricted permissions in an already protected, empty directory.
   It prints no secret. Import the file into your secret manager securely.

    ```sh
    python3 - <<'PY'
    import base64, json, os, secrets
    fd = os.open("request-log-keys.json", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        material = base64.b64encode(secrets.token_bytes(32)).decode("ascii")
        json.dump({"active": "v1", "keys": {"v1": material}}, f)
    PY
    ```

2. Set `GATEWAY_REQUEST_LOG_KEYS_FILE` to the mounted file path. Set
   `GATEWAY_REQUEST_LOG_REVEAL_MEMBERS` to a comma-separated list of up to 256
   **Gateway portal member UUIDs**. Use the member IDs from People & identities.
   Entra object IDs, client IDs and operator token IDs cannot substitute for a
   member ID. An empty list prevents all reveals. Restart replicas to load
   changes. A configured unreadable or invalid keyring or invalid member ID
   prevents startup.
3. Verify readiness in **Settings → Request logging**, enable encrypted
   retention and audited reveal for the approved scopes, and save. Use
   synthetic traffic to verify preview masking, a denied reveal, a permitted
   reveal, the timer and the corresponding Audit log entries. Verify ordinary
   monitoring and metering still work. Only subsequent eligible calls can
   acquire originals.

### Kubernetes example

For the example Kubernetes deployment, provision a dedicated Secret named
`relayna-request-log` with a `keys.json` entry through your secret manager.
Merge the following fields into the existing pod template. Keep the existing
portal mount, security context and other environment settings. Set
`GATEWAY_REQUEST_LOG_REVEAL_MEMBERS` in the deployment configuration only
after verifying the intended portal member IDs.

```yaml
spec:
  template:
    spec:
      containers:
        - name: gateway
          env:
            - name: GATEWAY_REQUEST_LOG_KEYS_FILE
              value: /var/run/secrets/relayna-request-log/keys.json
          volumeMounts:
            - name: request-log-keys
              mountPath: /var/run/secrets/relayna-request-log
              readOnly: true
      volumes:
        - name: request-log-keys
          secret:
            secretName: relayna-request-log
            defaultMode: 0440
```

The example pod uses `fsGroup: 10001`. Verify that the Gateway process can
read the mount before rollout. Restart after changing the keyring or member
allowlist.

### Key rotation

An original is the structurally sanitized JSON before display
masking. Gateway uses AES-256-GCM with a random nonce and binds the version,
Traffic UUID, side, policy revision and expiry to the ciphertext. There is
no plaintext fallback. A missing or incorrect key makes the affected original
unavailable. Preview access has separate checks.

To rotate, distribute the new version alongside the old version on all
replicas, reload through a rolling restart, then change `active` and restart
again. Keep previous versions until the last copy under each version has
expired. To revoke access immediately, disable reveal in policy first, then
remove affected members and restart all replicas. Review the audit trail
and handle any retained backup copies under your incident policy.

## Control API

All paths below are relative to `/admin-ui/admin/request-logs`. Use the
[admin authentication and CSRF rules](../admin-portal.md) and JSON bodies.
Responses use `Cache-Control: private, no-store`. Keep request and response
logging disabled at control-plane proxies, APM collectors and browser
recording tools. The API limits JSON inputs to 128 KiB.

| Method and path | Input and result |
| --- | --- |
| `POST /search` | Required inclusive `from` and `to` timestamps. Returns metadata, counts, page size and caller capabilities. |
| `GET /settings` | Returns `revision`, `settings` and readiness flags. Key material and the member allowlist are never returned. |
| `PUT /settings` | Submit only `revision` and the complete edited `settings`. A stale revision returns HTTP 409. |
| `POST /{id}/preview` | Submit `{"side":"request"}` or `{"side":"response"}` for one Traffic UUID. |
| `POST /{id}/reveal` | Submit the side, `"confirm":true` and a `reason` of `incident`, `support` or `redaction_review`. The API checks the current policy and active administrator membership on every reveal. |

For example, to investigate unsuccessful completed calls grouped by project
and virtual key, send this search object with the relevant time range.

```json
{
  "from": "2026-12-22T00:00:00Z",
  "to": "2026-12-23T00:00:00Z",
  "filters": { "outcome": ["failed", "blocked", "interrupted"] },
  "group_by": ["project", "key"],
  "order": "newest",
  "offset": 0
}
```

Optional `project_id` scopes the search. `search` matches a literal substring
of metadata. Use `newest`, `oldest`, `slowest` or `failures` for `order`.
Advance `offset` by `page_size` using the same time window. Filter and group
dimensions are `project`, `key`, `provider`, `connection`, `service`, `model`,
`kind`, `outcome`, `http`, `status`, `latency` and `content`. Project, key
and connection values are UUIDs. Submit `facet` with one dimension and an
optional `find` string for up to 100 matching values with counts. Facets
apply the other active filters. Each dimension accepts up to 64 selected
values. Search and facet text accept up to 128 bytes each.

## Rollout and operations

1. Apply the additive [database migration](../database.md#request-log-storage).
   Budget up to four extra PostgreSQL connections per replica. The metadata
   query uses the existing bounded Usage read pool. Protect PostgreSQL, WAL,
   replicas and backups according to the sensitivity of the content.
2. Keep the new instance out of the proxy load balancer until an administrator
   reviews the default policy on its control plane. For a restricted rollout,
   disable the master switch first, or disable both side defaults and allow
   only approved scopes. Review any wildcard operator access before rollout.
   Deploy the same binary and secret configuration across replicas.
3. Send approved test traffic through each replica. Compare Traffic, Usage,
   Request log and Audit, including a disabled service, a blocked request and
   an interrupted stream. Monitor query time, database size, connection usage,
   WAL growth and expiry backlog. Estimate storage using observed eligible
   calls per day, measured bytes per captured side and retention. Include
   index, WAL, vacuum, backup and optional ciphertext overhead.
4. For rollback, disable capture and reveal while the new control plane is
   still running. Leave the additive tables intact. Older binaries do not
   perform expiry maintenance. Arrange cleanup through your database retention
   process before removing the last new worker. Returning to v1.12.1 requires
   a [compatible database restore](../deployment.md#roll-back-1130).

Capture is best effort. Each process allows up to 64 concurrent and queued
captures, with two background workers. Overload, a missing Traffic record,
stale policy or a failed database write can leave a metadata-only call.
Policy refresh runs every two seconds. A snapshot older than 15 seconds
cannot start a capture. Workers check the current revision before storing the
pair. A policy change discards work under the previous revision. Reads check
expiry even during maintenance outages.

Monitor `gateway_request_log_events_total` by `event`. These counters track
different processing stages and should not be added to estimate traffic.

| Event | Operator response |
| --- | --- |
| `stored` | Counts committed request and response pairs, including availability-only records. |
| `skipped` | Check worker saturation, stale configuration, policy edits and queue shutdown. |
| `unavailable` | Check supported formats and safe processing limits. Keep payloads out of diagnostics. |
| `write_failed` or `policy_failed` | Check PostgreSQL availability, migrations, pool limits, locks and timeouts. |
| `cleanup_failed` | Check expiry backlog, database contention and vacuum capacity. |
| `encryption_failed` | Suspend reveal, verify mounted key versions across replicas and investigate possible corruption. |

Every 30 seconds each replica processes up to 32 batches of 500 expired
originals and 500 expired previews per batch. If expiry consistently outpaces
cleanup, reduce capture volume and provision cleanup capacity. Database
deletion and backup expiration are separate operations. Follow the
[storage runbook](../database.md#request-log-storage) to check the backlog.
