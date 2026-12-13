# Investigate a failed request

Start with a service alert or a caller's request ID. Find one matching request,
identify who returned the failure, then decide whether to retry. A single
service can have policy denials, rate limits and upstream timeouts in the same
window. Diagnose each cause separately.

## Reproduce the example

From the root of a [Gateway v1.9.0 checkout](https://github.com/Relayna/relayna-gateway/releases/tag/v1.9.0),
use Node.js 24.22.1+ on 24.x or 26.12.1+ on 26.x. The fixture serves the
checked-in console on loopback. No install, build, database or sign-in is needed.

```bash
node tests/fixtures/admin-ui-design-preview.mjs --port 22267
```

Open `http://127.0.0.1:22267/admin-ui` in a fresh browser session. Check for
**Design preview · synthetic data only** and **Admin**. Stop if asked for a
credential. The GET-only fixture freezes its data at startup. Restart it if
the records age out of the rolling window. Press Ctrl+C when finished.

These screenshots use the v1.9.0 console at
[05d68b26](https://github.com/Relayna/relayna-gateway/commit/05d68b26608ca58ba768cbb3c5a03ec3d4ff7fcb)
with **Theme → Light** selected in the sidebar. The fixture supplies all
measurements and task results.
Use [local health checks](../getting-started.md#verify-local-health) to test
a running Gateway.

## Follow an alert

1. In **Monitor → Overview**, select **All projects** and **Last 7 days**.
   Under **Gateway attention**, find **catalog-search** and choose **View reliability**.
2. In **Health → Recorded reliability**, check the scope and period. The example
   has 6 errors in 31 requests (19.4%). **Current availability & circuit state**
   answers a different question. Leave the checks and circuit controls alone.
3. Choose **Failed requests** on the highlighted row. In **Usage & cost**, verify
   the service and failure filters before interpreting the six matches.

[![Gateway v1.9.0 Overview with catalog-search at 19.4% and a View reliability button under Gateway attention](../assets/screenshots/v1.9.0/overview.png)](../assets/screenshots/v1.9.0/overview.png)

*Overview, v1.9.0 fixture. The ready banner and historical errors can coexist.
The alert describes recorded requests across the selected seven days.*

## Read the failure

In **Recent requests**, choose **Inspect request** (the chevron under **Details**)
for `design-request-0030`. Check the client status, upstream status, failure
source and stage. In the example, Gateway reports a policy denial. Compare the
route and service against the caller's effective policy with **Virtual keys →
Test access** on an authorized system. A missing upstream status alone cannot
identify the cause.

[![Request investigation for design-request-0030 showing a Gateway policy denial, client HTTP 403 and no recorded upstream status](../assets/screenshots/v1.9.0/policy.png)](../assets/screenshots/v1.9.0/policy.png)

*Request investigation, v1.9.0 fixture. The denial message explains this 403.
A retry with unchanged access will hit the same policy.*

If you already have a request ID, start in **Monitor → Traffic**. Filter by
request ID, check the time, service and project, and choose **Inspect**.
Look in **Active** for an open stream and **Recent completed** for one that
just closed. [Window filters](traffic-monitor.md#window-filters) explain how
start and completion times differ.

## Check the same record from a terminal

For a coding agent or a read-only investigation, run these commands in a
second terminal with Bash, curl and jq. Any working directory works. These
URLs are **fixture only**. Never send the fixture a token.

```bash
admin=http://127.0.0.1:22267/admin-ui/admin
curl -fsS --max-time 5 --get "$admin/usage/events" \
  --data-urlencode service=catalog-search \
  --data-urlencode request_id=design-request-0030 --data limit=2 |
  jq -e '.rows[] | {request_id, status_code, traffic_id: .diagnostics.traffic_id}'
```

Expect one row with status `403`. Use its internal `traffic_id` for the exact
[Traffic history lookup](traffic-monitor.md#api-reference). A client can reuse
a request ID. If several rows match, narrow the window and confirm the scope
before choosing one. If the ID is absent, stay with the Usage diagnostics.

```bash
traffic_id=d3519000-0000-4000-8000-000000001029
curl -fsS --max-time 5 --get "$admin/traffic/history" \
  --data-urlencode "id=$traffic_id" |
  jq -e '.[] | {request_id, client_status,
    failure: .diagnostics.failure_code, source: .diagnostics.failure_source,
    stage: .diagnostics.failure_stage, upstream: .diagnostics.upstream_status}'
```

Expect `policy_denied`, `gateway`, `policy` and a null upstream status. For a real
incident, use the private control listener and an authorized **usage:read**
operator token through your approved client. Use the actual IDs and a bounded
UTC time range. Owner-only users should stay in their assigned resource dashboard.

## Decide what to do next

| Evidence | Next step |
| --- | --- |
| Gateway policy denial | Check project, service links, route, provider and [authentication profile](authentication-profiles.md). Stop before widening access. |
| HTTP 429 | Read the failure code. Distinguish rate limits from a spent [budget](../operations.md#budgets-and-rate-limits) before scheduling retries. |
| Timeout or upstream failure | Inspect [attempt timings](traffic-monitor.md#timing-definitions). For a task, check [status and history](../relayna-task-services.md#global-task-api) before resubmitting. |
| Missing history, stale data or partial coverage | Confirm scope, time basis, retention and [recording failures](traffic-monitor.md#storage-failures). Report the gap. An empty result cannot establish success. |

For a handoff, record the UTC window, service, permitted correlation IDs,
client and upstream status, failure code and what remains unknown. Review
**Copy sanitized diagnostics** before sharing. Omit credentials, prompts,
payloads, task results and artifacts.
