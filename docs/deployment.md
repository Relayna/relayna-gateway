# Deployment

Relayna Gateway ships as one binary and one Docker image. The image serves both the core proxy and the admin portal because the admin UI is embedded in the `gateway-api` binary.

Use BuildKit with the Dockerfile 1.7 frontend. The image excludes the
[CP1255 and CP1258 converters](runtime-image-security.md#cp1255-and-cp1258).
Keep external locales and conversion modules out of the container. Rebuild
and redeploy the image to apply the change. Existing image digests retain
their original files.

Source builds now use a digest-pinned Debian 13 Distroless runtime for
[issue #149's OS-package remediation](runtime-image-security.md). UID/GID
10001, listeners, configuration and data contracts are preserved. The image has
no shell or package manager; use an external debug container for diagnostics.
Published v1.0.1 images retain their original contents. Use the current released
image; see the
[triage and verification procedure](runtime-image-security.md).

## Upgrade to 1.13.0

Before routing production traffic, review the new capture defaults and plan
for four PostgreSQL migrations. **Back up the database and rehearse a
restore before starting the first upgraded instance.** v1.12.1 refuses to
start once SQLx records the new migrations. Keep a compatible database
available for [rollback](#roll-back-1130).

Startup applies [service management and project migrations](database.md#service_management_grants-and-management_grant_services)
`20261221000100`, `20261221000200` and `20261222000100`, followed by
[Request log storage](database.md#request-log-storage) in `20261224000100`.
Keep Redis state. Rebuild the runtime image to pick up the
[Debian converter change](runtime-image-security.md#cp1255-and-cp1258).

### Request log rollout

Upgrading to a build with [Request log](operations/request-log.md) turns on
redacted request and response previews for eligible traffic. Keep the proxy
out of service until an administrator reviews **Settings → Request logging**.
Budget up to four additional PostgreSQL connections per replica and provision
retention and backup capacity. Follow the
[rollout checklist](operations/request-log.md#rollout-and-operations).

No extra environment variables are needed for previews. For optional encrypted
originals, mount the read-only keyring at `GATEWAY_REQUEST_LOG_KEYS_FILE` and
set `GATEWAY_REQUEST_LOG_REVEAL_MEMBERS` to approved portal administrator UUIDs.
Read the [key setup and rotation procedure](operations/request-log.md#enable-encrypted-originals)
before enabling retention or reveal. Keep all replicas consistent.

### Enable provisioning after the rollout

1. Confirm `/admin-ui/readyz` succeeds on **every** new instance. Check an
   approved test call and a service excluded from capture in **Request log**.
   Remove old instances before granting management access. Older proxies
   can ignore key restrictions and inherit extra project services.
2. If using the [management API](operations/service-management.md), route
   `/management/v1` to the private control listener. Configure the owner
   verifier, assign only the required Entra application roles and create a
   grant. Provisioning is optional. Existing monitoring access stays separate.
3. Have the [calling application](operations/management-client.md) confirm
   an allowed action and a denied one. Use a short-lived test key, verify
   its service boundaries through the proxy, revoke it and confirm denial.

### Roll back 1.13.0

Rolling back the binary alone fails. The v1.12.1 SQLx migrator rejects
applied migration `20261221000100` because that version predates it.

1. Stop provisioning and drain traffic. While the v1.13.0 control plane is
   available, [remove management grants](operations/service-management.md#rollback)
   to revoke their keys and verify rejection. Disable capture and reveal.
2. Preserve the upgraded database for reconciliation and audit. Arrange
   [expiry of stored bodies](operations/request-log.md#rollout-and-operations)
   because older workers cannot purge them. Never delete migration
   bookkeeping or drop columns to make a previous binary start.
3. Restore the pre-upgrade backup into an isolated database. Reconcile
   subsequent key revocations, access changes, usage, spend and audit data
   with the database owner. A restore can re-enable a credential revoked
   after the backup. Keep both databases isolated from active writers
   during the cutover.
4. Point v1.12.1 at the compatible database. Check readiness, a known
   working key, a revoked key and a previously managed key before
   admitting traffic. If the new writes cannot be reconciled safely,
   keep v1.13.0 and disable the affected feature while preparing a fix.

## Upgrade to 1.12.1

Before rolling out, identify any ordinary HTTP services that rely on the
key's token limits. Choose the same setting for **every replica**.

- Leave `GATEWAY_TOKEN_METERED_SERVICES` unset to exempt ordinary services.
- Set it to registration names such as `summary,translation` to keep token
  checks for those services, including calls through custom paths.
- Set it to `*` to keep the v1.12.0 behavior for all services.

During a rolling upgrade, v1.12.0 replicas still count service calls. To
avoid inconsistent enforcement, roll out v1.12.1 with `*` first, then apply
the chosen setting and restart all replicas together. No database migration
or Redis reset is required. Existing token counts still apply to metered
requests until the next UTC minute.

Check `/admin-ui/readyz` on each replica. Send a test upload with an
authorized key and check its request ID in [Traffic](operations/traffic-monitor.md#investigate-a-429).
If the key also serves a model route, verify that the route still enforces
its [token policy](operations.md#budgets-and-rate-limits).

To restore the previous token checks, set `GATEWAY_TOKEN_METERED_SERVICES`
to `*` and restart. If rolling the binary back to v1.12.0, remove the new
setting. The older version meters all services automatically.

[Release benchmark results](benchmarks/v1.12.1.md).

## Upgrade to 1.12.0

From v1.11.1, keep the existing database, Redis state and service settings.
Roll out v1.12.0 to **every replica** and check `/admin-ui/readyz` on each
before creating a Bridge. Existing portable and generic WebSocket services
keep their access rules. No migration is required.

To opt in to [Bridge](relayna-task-services.md#register-a-relayna-bridge),
start a new private SDK 1.19.0 origin with isolated task state. Keep the
old registration serving its own IDs while those tasks drain.

1. Configure the Entra verifier on every replica. Grant a test key access
   to the new service and enable streaming. Start with HTTP and SSE.
2. [Check the saved capabilities](relayna-task-services.md#configure-bridge-in-the-admin-ui).
   Verify the SDK mounts before adding WebSocket or MCP Tasks. For MCP,
   authenticate Gateway at the SDK and persist the principal for each task.
3. Use the prefix from discovery to submit a task. Replay from its last
   event ID as the same user. Verify a second user sharing the key cannot
   read or cancel that task. Check [Traffic](relayna-task-services.md#inspect-bridge-activity)
   for the outcome and reconcile usage before moving more callers.

For rollback, stop new submissions and drain Bridge work on v1.12.0.
Disable the new registration, drain open sockets and remove
`access.relayna_bridge` while the registration stays disabled. Keep that
origin isolated. Then restore the previous binaries and route callers to
the original service. Legacy registrations cannot resume Bridge task IDs.

[Release benchmark results](benchmarks/v1.12.0.md).

## Upgrade to 1.11.1

From v1.11.0, keep the existing database, Redis state, service bindings
and request limits. If upgrading from an older release, follow the
[v1.11.0 migration steps](#upgrade-to-1110) as well.

1. Roll out v1.11.1 to every replica and check `/admin-ui/readyz` on each.
   During a mixed rollout, v1.11.0 replicas can still trigger Azure's
   `no_content_length_header` error.
2. If you use [Microsoft Decision](azure-foundry.md#send-an-image-to-microsoft-decision-11),
   send a small test image through the service with an allowed key. Confirm
   that Azure accepts the request and Gateway records usage. Check that a
   key without the service grant is denied.

To roll back to v1.11.0, redeploy the previous binary or image. No schema
rollback is needed. This restores the Decision request length bug.

[Release benchmark results](benchmarks/v1.11.1.md).

## Upgrade to 1.11.0

From v1.10.0, keep the existing Redis configuration. For older deployments,
review the [v1.10.0 upgrade steps](#upgrade-to-1100) first.

1. Back up PostgreSQL and verify that you can restore it. Allow time for
   three startup migrations. They create [route ownership records](database.md#provider_route_takeovers),
   pin Foundry bindings and add the Responses WebSocket flag. No route
   is assigned automatically.
2. Upgrade every replica and check `/admin-ui/readyz` on each one before
   saving new bindings or assigning owners. Review ingress rules for the
   new `POST /messages` alias. Check that both Messages paths enforce
   the intended policy.
3. For [Decision](azure-foundry.md#2c-register-microsoft-decision-11), check
   ingress, key and service limits against the complete encoded request.
   For a [model deployment](azure-foundry.md#2d-register-a-model-deployment),
   verify the alias on the service route with an allowed key and a denied key.
4. [Assign an owner](admin-portal.md#give-a-connection-exclusive-ownership-of-an-inference-route)
   one route at a time. Confirm the selected provider and model in Usage.
   If enabling [managed WebSockets](websocket-transport.md#managed-responses-takeover),
   allow upgrades through the ingress and check two sequential turns.

To undo a routing change, choose **Restore default** and re-enable any
connection you disabled globally. Drain existing WebSockets because they
retain their original owner. To roll back the binary, stop writes, reconcile
usage and configuration changes since the backup, then restore the matching
v1.10.0 database and binaries together. The previous binary lacks the new
SQLx migrations and Foundry binding types.

[Release benchmark results](benchmarks/v1.11.0.md).

## Upgrade to 1.10.0

From v1.9.1, keep the existing PostgreSQL schema, Redis configuration and
service origins. No broker change is required. For older deployments, review
the [v1.9.1 upgrade steps](#upgrade-to-191) first.

1. Review registrations with `access.relayna_tasks`. The new interaction
   route shares their POST grant. Require SDK authorization for every
   interaction and verify that standard services reject unsupported actions.
2. Upgrade every Gateway replica before advertising interactions. Check
   `/admin-ui/readyz` on each instance. With a test registration, verify
   discovery, a permitted command, a denied caller and SSE reconnection.
3. Set `access.relayna_conversation` to `true` only on compatible
   conversational task registrations. Check a stale command at the worker
   and a missing revision at Gateway. Compare the [revision report](relayna-task-services.md#read-revision-usage)
   with retained snapshots. Check accepted requests separately in task usage.

To roll back, stop new interactions, reconcile outstanding decisions and
clear `relayna_conversation` on each opted-in service before restoring
v1.9.1. Keep the SDK and its task state available. Older Gateway replicas
cannot serve interaction or revision usage routes.

[Release benchmark results](benchmarks/v1.10.0.md).

## Upgrade to 1.9.1

From v1.9.0, deploy `ghcr.io/relayna/relayna-gateway:1.9.1` with your existing
configuration. PostgreSQL and Redis need no migration. For earlier versions,
review the [v1.9.0 upgrade steps](#upgrade-to-190) first.

1. Verify `/admin-ui/readyz` on each replica. Send a permitted request and
   confirm a denied request still stops before the upstream.
2. Compare p95 response time, peak container memory and admission rejections
   at the same request size and concurrency. Check guarded traffic separately.
   Keep your existing limits until you have measured headroom on your workload.
3. To roll back, redeploy the previous v1.9.0 image with the same settings.

[Release benchmark results](benchmarks/v1.9.1.md).

## Upgrade to 1.9.0

Upgrading from v1.8.0 needs no PostgreSQL or Redis migration. If you run
an earlier version, review the [v1.8.0 migration and rollback steps](#upgrade-to-180)
before rollout.

1. Check how operators reach Gateway Admin. Pages on another origin can
   no longer embed the console in a frame. Link directly to `/admin-ui` or
   serve the parent page on the same origin. Configure your reverse proxy to
   preserve the [console HTML, content types and response headers](admin-portal.md#serving-the-console-behind-a-reverse-proxy).
2. Roll out `ghcr.io/relayna/relayna-gateway:1.9.0` with your existing
   configuration. Check `/admin-ui/readyz` on each replica, then verify that
   sign-in, theme selection and navigation work through your public URL.
3. If you use [streaming guardrails](guardrails.md#concepts), check a
   permitted stream and a test stream that triggers a block near the end.
   Gateway discards pending output on a block or a failed `fail_closed`
   check. Clients may have received earlier chunks before the stream stops.

To roll back to v1.8.0, drain the updated replicas and redeploy the previous
image with the same data stores. Rolling back also removes the final stream
check and the console's new security headers.

[Runtime image changes](runtime-image-security.md#current-runtime-packages) ·
[Release validation](benchmarks/v1.9.0.md).

## Upgrade to 1.8.0

1. Back up PostgreSQL before rollout. After publication, roll out
   `ghcr.io/relayna/relayna-gateway:1.8.0` with your existing PostgreSQL and
   Redis settings. Gateway applies
   [bundled migrations](database.md) at startup for task usage, provider
   connections, customer attribution, and provider-managed services.
2. Upgrade all replicas before saving new provider settings or issuing keys
   that use the new service routes. Configure OpenAI or Anthropic in
   **Providers** for the canonical API endpoints. For vLLM, SGLang, Ollama,
   or LiteLLM, confirm the registered `/services/<name>/*` path. Use
   **Virtual keys → Create virtual key → Provider access** to grant access.
3. Keep existing LiteLLM settings during rollout. If you decide to use a
   namespaced route for an existing LiteLLM connection, follow the
   [migration steps](litellm-passthrough.md#litellm-service-routes) to update clients and service
   grants before retiring legacy paths.
4. For a registered SDK task service, verify that a key with the service grant
   can submit, track, fetch a result, and download an artifact. On the global
   API, new task IDs use the `<registration>~<task-id>` format. Clients with
   existing unqualified IDs can continue using the service-scoped routes.

The v1.7.1 binary rejects the newer PostgreSQL migration history on startup.
For rollback, return clients to the routes and credentials supported by v1.7.1
and restore the pre-upgrade database snapshot. Preserve the upgraded database
for recovery and account for writes made since the snapshot before restoring it.
[Task API](relayna-task-services.md) · [Release validation](benchmarks/v1.8.0.md).

## Upgrade to 1.7.1

Roll out `ghcr.io/sarattha/relayna-gateway:1.7.1` after publication. This
patch requires no database migration. After all replicas are upgraded, leave
**Entra audience** blank in **Require Entra** mode to inherit the Gateway
audience. Before rolling back to v1.7.0, save an explicit audience on any
endpoint policy that uses the new fallback. See [endpoint verification](accessa-channels.md#endpoint-specific-entra-requirements).
[Release validation](benchmarks/v1.7.1.md).

## Upgrade to 1.7.0

1. After publication, roll out `ghcr.io/sarattha/relayna-gateway:1.7.0` with your
   existing PostgreSQL, Redis and Entra settings. This release requires no
   database migration.
2. Once all replicas are upgraded, register the Accessa Phase 1 routes served
   by your adapter. Assign the channel key to each registration and enable
   verified user token forwarding where the adapter needs it. For CAI, select
   HTTP-only transport. See [Accessa channel registration](accessa-channels.md#register-a-channel).
3. Leave an Entra profile audience blank to use the Gateway audience from
   Settings. Enter an explicit audience for Accessa tokens issued to a
   different application. Verify that an assigned key and a token for the
   effective audience can reach the new routes.

Before rolling back to v1.6.0, remove new route registrations and the
`http_only` setting from retained bindings, and restore an explicit audience
on any profile that inherits it. [Release validation](benchmarks/v1.7.0.md).

## Upgrade to 1.6.0

1. After publication, roll out `ghcr.io/sarattha/relayna-gateway:1.6.0` with your
   existing PostgreSQL, Redis, and LiteLLM settings. Gateway applies the
   PostgreSQL migration at startup and seeds the transcription route.
2. In **Discover → Routes**, find `/v1/audio/transcriptions`. Existing uploads
   follow LiteLLM wildcard settings while the row shows **Uses wildcard settings**.
3. To activate dedicated routing, review **Edit identity** and **Configure**.
   Set **Max request bytes** above the largest complete multipart upload you
   expect, including the form overhead. For Relayna-key clients, add the
   canonical route to any restrictive route allowlists. Select **Enable**.

The dedicated route and its limits apply to both transcription paths.
[Transcription setup and example](litellm-passthrough.md#audio-transcriptions) ·
[Release validation](benchmarks/v1.6.0.md).

## Upgrade to 1.5.0

1. After publication, roll out `ghcr.io/sarattha/relayna-gateway:1.5.0` with your
   existing configuration. The database schema, migration history and Redis keys
   are compatible with 1.4.0. SQLx 0.9.1 uses PostgreSQL with Tokio and rustls.
2. Check that any HTTP/1.1 provider or registered service receiving buffered
   requests eligible for a guardrail rewrite accepts chunked uploads. The
   gateway can use chunked framing even if the selected request body passes
   through with its original bytes.
3. To evaluate waiting, canary `GATEWAY_MAX_BODY_WAITERS` above its default
   of zero and set `GATEWAY_BODY_WAIT_TIMEOUT_MS` within the caller’s latency
   budget. Compare verified throughput, p95 latency, queue-full and timeout
   denials, and total pod memory. Include routes with post-call guardrails in the
   canary because their response buffers share admission capacity with uploads.
   [Operating the queue](operations.md#waiting-for-upload-capacity).

Set the waiter limit to zero and roll the pods to return to immediate admission.
Rolling back the binary to 1.4.0 also restores the earlier guardrail framing
behavior. [Release validation](benchmarks/v1.5.0.md).

## Upgrade to 1.4.0

Version 1.4.0 adds project discovery and current virtual-key metadata for approved
monitoring identities. Existing routes, portal responses, key formats, usage
fields and PostgreSQL/Redis state remain compatible; no migration is required.

1. After [release validation](benchmarks/v1.4.0.md) and publication, drain and
   replace replicas with `ghcr.io/sarattha/relayna-gateway:1.4.0`, retaining
   PostgreSQL, Redis, secrets and configuration.
2. Enable owner Entra authentication and assign the monitoring app role plus
   an enabled exact project binding. Follow the [workload configuration](operations/entra-portal-and-owner-monitoring.md#workload-monitoring-configuration).
3. List `/owner/v1/projects`, then `/owner/v1/projects/{project_id}/keys` with
   the owner's API access token. Use returned key UUIDs as `key_id` on existing
   project usage endpoints; no raw virtual-key secret is needed.
4. Verify another project's inventory is denied and unused keys appear in their
   current project. Moving keys does not move historical usage. Project access
   still permits monitoring all keys within that project.

Rollback to v1.3.0 needs no data conversion. Clients must configure or retain
project/key UUIDs because the new discovery surfaces are unavailable after
rollback; existing usage queries continue to work.

## Upgrade to 1.3.0

Version 1.3.0 adds customer-level LiteLLM reporting and CSV export. Public
v1.2.0 routes, request accounting, budgets, key formats, database schemas and
Redis state remain compatible; no migration or state reset is required.

1. After [release validation](benchmarks/v1.3.0.md) and publication, drain and
   replace replicas with `ghcr.io/sarattha/relayna-gateway:1.3.0`, retaining
   database, Redis, secrets and existing configuration.
2. Follow the dedicated [customer usage guide](litellm-customer-usage.md) to
   enable a LiteLLM credential mapping and upstream analytics permissions.
   LiteLLM must already record customer IDs; Gateway does not create or mirror
   its customer directory.
3. Check Usage & cost with a mapped key, an exact customer ID and explicit UTC
   dates. Test CSV export with an operator authorized for `usage:export`.
4. Keep existing admission limits. Customer reports use bounded page/batch
   reads, but their latency depends on LiteLLM's database and availability.

Rollback to v1.2.0 needs no data conversion and removes the new report/export
endpoints and UI. Dependency updates include a manifest-only compatibility
backport for the optional SQLite driver; Gateway continues using PostgreSQL.

## Upgrade to 1.2.0

Version 1.2.0 adds bounded authentication, reusable secret proofs and optional
size-aware/elastic admission. It advances two minor versions from v1.0.2 for
the combined request-processing and admission changes. Public routes, key
formats, policy, usage, PostgreSQL schemas and Redis accounting state remain
compatible with v1.0.2; no migration or state reset is required.

1. After release validation and publication, drain and replace replicas with
   `ghcr.io/sarattha/relayna-gateway:1.2.0`. Retain the existing database, Redis
   counters, secrets and mounted certificates. UID/GID 10001 and the Distroless
   layout remain unchanged. The image replaces zlib with a pinned Debian security
   fix; see [runtime image security](runtime-image-security.md#v120-zlib-update).
2. Review [authentication abuse and memory protection](#authentication-abuse-and-memory-protection).
   Limits use the actual transport peer, so ingress/NAT can aggregate clients
   into one 100 requests/s, burst 200 bucket. Use the documented source-rate
   controls for your ingress. Authentication may queue for 250 ms, then return
   a capacity 503; source exhaustion returns 429. Both include `Retry-After: 1`.
3. Verify Linux permits core-dump and process-dumpability protection at startup.
   Debuggers and process dumps are intentionally restricted. These controls do
   not protect secrets from a host administrator or arbitrary in-process code.
4. Keep the default eight body slots and 512 MiB serialized-body budget until
   workload-specific measurements justify changes. To enable size-aware or
   elastic mode, follow [mixed-body configuration](operations.md#mixed-body-sizes).
   The elastic request ceiling is a safety bound, not a guaranteed simultaneous
   request count; byte estimates require process-memory headroom.
5. Check readiness, valid/invalid/disabled key behavior, HTTP/SSE and configured
   WebSocket routes, Usage and the authentication admission counters. Warm
   proofs still read current key state on every request. Distinguish request
   queue decisions from overlapping legacy denial counters.

Rollback to v1.0.2 requires no data conversion. Drain requests and remove the
new optional admission/source settings before restoring the earlier binary;
its authentication limits and proof reuse differ. The existing five-minute
Pingora grace and example manifest's 45-second termination grace still require
care when draining. See [1.2.0 validation](benchmarks/v1.2.0.md) for measured
limits and evidence; previous PR studies do not establish this release's capacity.

## Upgrade to 1.0.2

There is no database or Redis migration relative to v1.0.1. After release
validation and publication, roll out `ghcr.io/sarattha/relayna-gateway:1.0.2`
through the existing deployment process. UID/GID 10001, listeners, secrets,
configuration and body-admission defaults are preserved. Retain existing
database, virtual-key, rate and budget state.

The Debian 13 Distroless runtime retains glibc, OpenSSL and CA trust but has no
shell or package manager. Use an external debug container for diagnostics.
Verify readiness, authenticated Usage and instance monitoring, configured
HTTP/SSE/WebSocket forwarding, custom TLS trust and mounted portal RSA files.
The [versioned validation](benchmarks/v1.0.2.md) records completed checks and the
owner's release-specific benchmark waiver. No new capacity result is claimed;
previous releases' resource results do not validate this image.

The existing Pingora SIGTERM grace is five minutes, exceeding the example
manifest's 45-second termination grace. Account for that known shutdown mismatch
when draining replicas; the packaging release preserves its existing behavior.
Rollback to v1.0.1 needs no data conversion and restores its reported package
findings.

Version **1.0.0** adds protocol-aware monitoring, scalable Usage and the Natural
Connection console. The UI remains embedded; no separate frontend service or
metrics collector is required. See the [illustrated console tour](v1.0.0.md).

## Upgrade to 1.0.0

The major release preserves v0.1.49 public authentication, proxy, streaming,
Usage and budget contracts. The visible Usage default becomes Last 24 hours;
explicit All time and absent-date API queries keep their existing meaning.

1. Back up PostgreSQL and plan an index-build maintenance window. Startup applies
   `20261023000100_usage_chronological_paging`,
   `20261023000200_traffic_completion_protocol`, and
   `20261023000300_usage_insertion_visibility` using the normal SQLx migration
   mechanism. Indexes use normal build locks; large ledgers can increase startup
   time and database I/O. Nullable columns are added without historical backfill.
2. Budget **14 connections per PostgreSQL store/replica**, plus migrations and
   operations: ten primary and four analytics. Usage connections use custom
   plans, a two-second acquisition bound and fifteen-second statement deadline.
3. Roll out `ghcr.io/sarattha/relayna-gateway:1.0.0` after its release image is
   published. Keep control endpoints private. Drain and replace old replicas;
   active observations are process-local until new snapshots are published.
4. Verify readiness, one selected-instance and one fleet observation, a bounded
   all-project Usage query, HTTP/SSE forwarding and the configured WebSocket
   path. Unknown legacy completion times and partial/stale publishers are
   explicit; a missing publisher is not proof of zero traffic.
5. Confirm final body capacity returns to zero after drain. Defaults remain
   eight request slots and 512 MiB retained serialized bodies per process.
   Leave memory headroom; the [versioned benchmark](benchmarks/v1.0.0.md)
   describes a synthetic resource study, not a safe production capacity.

Redis adds bounded, expiring `gateway:monitor:v1:` observation keys. Do not flush
Redis for an upgrade: existing budgets, rates and reservations must be preserved.
No external Prometheus deployment is necessary; existing metrics remain usable.

Rollback requires draining the new processes and restoring the pre-upgrade
database backup together with the prior image. The old SQLx migrator rejects
applied migrations it does not know, so switching only the binary back to
v0.1.49 is insufficient. Do not delete migration history to bypass this check.
Reconcile writes made since the backup before any database restore; test the
exact procedure against a restored copy first. The new completion view cannot
retrospectively invent end timestamps for historical rows. Process snapshots
expire independently; historical Usage remains authoritative.

## Upgrade to 0.1.49

This release patches Node.js tooling and helper containers for
[CVE-2026-111497](https://nodejs.org/en/blog/vulnerability/october-2026-security-releases).
The production gateway is a Rust binary and serves embedded static UI assets;
Node.js is used by build/test tooling and development helpers.

Before building or testing, use Node.js 24.22.1 or newer on 24.x, or 26.12.1 or
newer on 26.x. npm installation rejects unsupported versions. Rust integration
tests also launch Node, so use the patched runtime on PATH for Cargo checks.
Rebuild and recreate existing local helpers to adopt Node.js 22.23.4; see the
[local stack instructions](https://github.com/sarattha/relayna-gateway/blob/main/deploy/local/README.md).
Runnable Compose test harnesses and benchmark pods use the same patched image.

Roll out `ghcr.io/sarattha/relayna-gateway:0.1.49` through the existing deployment
process after the release image is published. No PostgreSQL migration, Redis
format change, API change, or new gateway setting is introduced relative to
0.1.48. A gateway rollback needs no data conversion; keep patched Node tooling
and helper images when rolling back application binaries.

## Upgrade to 0.1.48

There is no PostgreSQL migration, Redis format change, or new configuration
relative to 0.1.47. Roll out `ghcr.io/sarattha/relayna-gateway:0.1.48` through the
existing deployment process. Keep the LiteLLM provider's custom header name and
raw/bearer value format configured as required by LiteLLM, including
`general_settings.litellm_key_header_name: x-litellm-key` when applicable.

Caller-owned LiteLLM socket handshakes now include the configured custom
credential header and `Authorization: Bearer <same caller-owned LiteLLM key>`.
LiteLLM 1.100.1 needs both when general auth requires a custom header. Existing
HTTP translation, registered-service socket credentials, admission restrictions
and LiteLLM model permissions retain their contracts. The fix does not enable
Relayna-governed LiteLLM sessions or stored-key fallback. See
[WebSocket setup](websocket-transport.md#caller-owned-litellm-passthrough).

Upgrade all replicas before expecting custom-header socket compatibility on
all connections. Existing sockets can drain normally. Rollback to 0.1.47 needs
no data conversion, but restores the custom-header handshake failure; the
standard Authorization configuration workaround remains available if both
Gateway and LiteLLM use it consistently.

## Upgrade to 0.1.47

There is no PostgreSQL migration, Redis format change, or new request/response
schema relative to 0.1.46. Roll out `ghcr.io/sarattha/relayna-gateway:0.1.47`
through the existing deployment process. Body-admission defaults remain eight
slots and 512 MiB of serialized retained bodies per process.

The improvement releases request admission with the last forwarded body-buffer
reference. Queued or backpressured writes retain their capacity; completed
uploads can wait for service response headers without occupying body slots.
Complete-body policy and guardrails still finish before forwarding, and expanded
bodies must fit before budget reservation. `gateway_buffered_requests` therefore
counts retained bodies rather than every outstanding service call.

The official Debian image sets `MALLOC_MMAP_THRESHOLD_=131072` before process
startup so large freed allocations remain eligible for OS reclamation. Set the
same environment variable before launching a native glibc binary for matching
behavior. Other allocators may ignore it; operator overrides remain supported.

Native amd64 validation used two pods, exact 5 MiB JSON bodies, all five slot
limits, three controlled repetitions and a separate burst sweep. All 2,700
controlled requests succeeded at 62.0–63.3 MiB peak RSS per pod. In the 64 RPS
burst, 64 slots completed 320/320 at 314.5 MiB peak RSS per pod; lower settings
returned valid overload responses. These finite cohorts do not establish
sustained capacity. Keep the defaults until representative measurements justify
a change, and leave memory headroom beyond serialized body reservations.
See [operations](operations.md#configuration) and the
[full native amd64 report](https://github.com/sarattha/relayna-gateway/blob/8903a62191d461f12c53d10108b1c880452945eb/internal/test-reports/body-admission-5mib/amd64/README.md).

During rollout, check pod RSS/cgroup memory, admission rejections, request timing,
and upstream behavior. Rollback uses the previous image without data conversion;
it restores the older admission lifetime and allocator default unless overridden.

## Upgrade to 0.1.46

There is no PostgreSQL migration or Redis format change relative to 0.1.45.
The optional `access.websocket` object enables WebSockets alongside HTTP for a
registered service or the supported LiteLLM route identities. Existing services
stay HTTP-only when the field is absent; Accessa retains its separate binding.
Upgrade **every replica** before saving this field: older binaries reject it,
including when its value is `null`.

For service sockets, allow GET, retain the intended authentication contract and
enable streaming in the key policy. Admission enforces policy, request rate and
budget eligibility; mandatory HTTP content guardrails reject opaque sockets.
Socket usage is metadata-only, without tokens or cost. For LiteLLM sockets,
select caller-key passthrough and configure path/method allows. Responses must
also use the enabled canonical direct route. LiteLLM owns session/model policy,
usage and spend; Relayna-governed sessions remain deferred. See
[configuration, limits and identity](websocket-transport.md).

Configure ingress to forward HTTP/1.1 upgrades and choose idle timeouts suitable
for persistent connections. Limits are per gateway process. Verify ordinary HTTP,
socket upgrade, streaming, close, key rejection and recorded Traffic diagnostics
after rollout. LiteLLM v1.106.0 interoperability was verified with the actual
container and local provider fixtures; deployment-specific provider behavior
still needs its own validation.

To roll back, stop new socket connections at ingress and drain existing sessions.
Using the new binary, remove `websocket` from every affected service and route
access object while retaining all other fields. Confirm the saved objects omit
the field entirely: older strict readers also reject `"websocket": null`. Roll
back only after those settings are readable by the older binary. Saving configuration alone does not close
existing sockets.

## Upgrade to 0.1.45

There is no PostgreSQL migration or Redis format change relative to 0.1.44.
Existing registrations keep token forwarding off when the new configuration is
absent. Upgrade **every replica** before saving `access.user_token_forwarding`:
older binaries use strict configuration readers and reject the new field.

After upgrading, enable forwarding only for the intended Accessa registration
and trusted adapter/Broker. Select the header agreed with that upstream, keep the
existing access policy and binding when patching, and verify HTTP and WebSocket
flows. Gateway accepts only its verified JWT identity for this feature; Apigee
assertions cannot supply the forwarded token. See
[configuration and constraints](accessa-channels.md#verified-user-token-forwarding).

New Accessa channel presets and development bootstrap registrations permit
GET, POST, PUT, PATCH and DELETE. Existing registrations are never widened
silently: explicitly update their method policy to allow PUT where feedback and
settings require it. Identity-discovery registrations remain GET-only.

To roll back, first drain/disable affected Accessa registrations and coordinate
with the adapter. Using the new binary, remove `user_token_forwarding` from each
saved access object while retaining all other fields, then roll back replicas.
Setting `enabled: false` alone retains the field and does not make it readable
by older binaries. Older binaries also lack custom-header stripping; do not
re-enable a route that relies on that protection until its upstream contract is
safe. This release also updates Rustls and Quinn Proto security patches.

## Upgrade to 0.1.44

There is no new PostgreSQL migration or Redis format relative to 0.1.43. Upgrade
**every replica** to enforce the security fixes consistently; older replicas
retain the policy and accounting gaps. Verify permitted and denied requests on
each replica before restoring normal traffic.

Relayna-authenticated canonical direct routes now enforce body-selected model,
streaming/tool, token-rate and budget policy before forwarding. They retain
status-only usage and no guardrail rewriting. Generation with an output cap
requires a positive supported provider maximum; chat multiplicity and batch
entries count toward the total. Unsupported or ambiguous capped formats fail
with `403 policy_denied`. Nested `extra_body.model` is rejected even without a
model allowlist or output cap. Review client payloads before rollout; see
[output-token admission](litellm-passthrough.md#output-token-admission).

Relayna-key Anthropic batch listing, retrieval, results and cancellation return
`403 policy_denied`, including project/key credential mappings. Creation remains
governed, and caller-owned LiteLLM credentials retain delegated access. Use
caller-owned credentials for lifecycle operations when ownership cannot be
established by Gateway. Passthrough-priced JSON service responses negotiate
identity encoding and record supported cost fields beyond the response prefix
without buffering the entire response. See [service pricing](openapi-service-pricing.md).

Rollback reopens these gaps. Restrict affected routes at ingress before serving
traffic through an older binary, and retain the existing database and Redis
state. There is no security exemption for mixed-version traffic.

## Upgrade to 0.1.43

Startup applies `20261008000100_usage_pricing_fingerprint.sql`, adding nullable
`usage_events.pricing_rule_fingerprint` without a backfill. Keep the column on
rollback. Upgrade every replica before historical recalculation: older writers
cannot record selector proof and older repricers cannot verify it. Named body
and endpoint records written without proof, including records from 0.1.42, stay
unchanged and count toward `unchanged_requests`. Service default attribution
retains the existing safety checks. Do not infer fingerprints for old rows from
current configuration. Original budget charges and Redis formats are unchanged.

Service charges now accept at most eight decimal places, with values below
USD 1 trillion. Review existing prices with greater precision before editing
those services; requests that try to save such amounts fail validation. Foundry
provider validation uses the existing edit transaction and works with a
one-connection pool. See [service pricing](openapi-service-pricing.md).

Rolling back to 0.1.42 reintroduces unsafe historical selector matching. Disable
historical recalculation during a rollback; retain all budget-preservation
requirements described below.

## Upgrade to 0.1.42

Startup applies `20261007000100_historical_service_pricing.sql`, adding nullable
`usage_events.budget_estimated_cost` and a service/record-ID index for historical
batches. There is no backfill. Index creation takes a write lock; schedule the
migration in a maintenance window for large usage tables and verify readiness
before resuming traffic.

Upgrade **every replica** before selecting **Recorded costs and new requests**
in the service editor. New-request-only saves remain the default. Historical
saves update reports atomically while preserving original budget charges;
Redis accounting formats and counters do not change relative to 0.1.41. Keep
the added column on rollback. After repricing, do not deploy older budget
readers unless reporting costs have first been restored to original charges;
those readers ignore the preserved-charge column. See
[historical pricing semantics](openapi-service-pricing.md#changing-prices-for-recorded-requests).

## Upgrade to 0.1.41

Drain old replicas and in-flight requests before deploying the new Redis
accounting writer. Do not mix old and new writers. Preserve Redis state during
active traffic; loss or rollback requires drained recovery and restarting all
replicas. There is no new PostgreSQL migration. Serve the operator UI over HTTPS.
See [budget operation and recovery](operations.md#budgets-and-rate-limits).

## Upgrade to 0.1.40

Startup applies `20260929000100_litellm_caller_policy.sql`. Defaults preserve
existing authentication and add no explicit denies. Upgrade **every replica**
before selecting `litellm_bearer` or saving blocked paths; older binaries cannot
enforce either. These settings apply to subsequent requests without restarting.
Before rolling back, establish equivalent ingress restrictions, switch back to
`gateway` authentication and clear blocked paths. Keep the additive columns.
See [caller-key policy](litellm-passthrough.md#caller-key-apis-with-the-dashboard-disabled-0140).

## Earlier 0.1.39 migrations

1. Back up PostgreSQL and deploy the updated binary/image to **every replica**.
   Startup applies `20260919000100_authentication_profile_revisions.sql`,
   `20260920000100_virtual_key_names.sql` (nullable key aliases),
   `20260920000200_foundry_connections.sql` (Foundry provider/service configuration
   and a foreign key preventing deletion of connections used by services), and
   `20260920000300_profile_key_project_guard.sql` (service-profile ownership
   checks when a key changes projects), and
   `20260920000400_provider_config_revision.sql` (monotonic provider revisions
   for token-cache invalidation, independent of timestamps).
   Existing routes keep their previous policy.
2. Verify readiness and existing traffic on each replica before enabling profiles.
   A saved profile is unreadable by 0.1.37, so mixed versions cannot safely serve
   a profile-enabled route.
3. Follow the [illustrated profile guide](operations/authentication-profiles.md)
   to configure a nonproduction route, assign keys and test both allowed and
   denied callers before configuring production routes.
4. Preserve database revision guards during rollback. Old binaries may leave
   opted-in routes unavailable; restore 0.1.39 to regain access. Do not erase
   profile JSON or drop guards to bypass this protection.

Create Foundry providers and services only after every replica is upgraded.
Older binaries do not support these configurations. Before rolling back, disable
Foundry services and remove their registrations before removing their provider;
retain the additive migration. Follow the [Foundry guide](azure-foundry.md) to
configure workload identity and verify the connection on each replica.

Profile configuration is read from PostgreSQL for each new request and Accessa
turn. Gateway-wide Entra settings saved in Admin Settings refresh independently
on each replica every five seconds; the writer applies its change immediately.
A failed or timed-out refresh retains the last valid policy, so propagation is
not guaranteed within five seconds during an outage. Check each replica after an
urgent change. Startup environment variables, portal OIDC settings and mounted
secrets still require the relevant rollout. See
[authentication synchronization](entra-id-auth.md#saved-settings-and-multiple-replicas).

The `/embeddings` alias introduced in 0.1.36, Accessa channels introduced in
0.1.37, existing service/project memberships and operator recovery access remain
available. Accessa adapter/Router admission support must be deployed before
channel bindings are enabled; see [Accessa channels](accessa-channels.md).

## Docker Image

Build the image:

```bash
docker build -t relayna-gateway:1.0.0 .
```

Run it with required dependencies:

```bash
docker run --rm \
  -p 8080:8080 \
  -p 8081:8081 \
  -e DATABASE_URL="postgres://user:password@host.docker.internal:5432/relayna_gateway" \
  -e REDIS_URL="redis://host.docker.internal:6379" \
  -e LITELLM_BASE_URL="http://host.docker.internal:4000" \
  -e LITELLM_SERVICE_KEY="sk-litellm-service-key" \
  -e GATEWAY_ADMIN_TOKEN="op_live_replace_with_secret_value" \
  -e RELAYNA_STUDIO_BASE_URL="http://host.docker.internal:8000" \
  -e GATEWAY_BIND_ADDR="0.0.0.0:8080" \
  -e GATEWAY_CONTROL_BIND_ADDR="0.0.0.0:8081" \
  -e GATEWAY_MAX_BUFFERED_REQUESTS="8" \
  -e GATEWAY_MAX_INFLIGHT_BUFFER_BYTES="536870912" \
  -e LOG_LEVEL="gateway_api=info,gateway_proxy=info" \
  relayna-gateway:1.0.0
```

The proxy listens on port `8080`. The control API, admin portal, readiness, and metrics listen on port `8081`.

Existing portal members, service/project memberships, workload bindings and
opaque portal sessions are preserved. Upgrading does not grant new memberships.

The body-admission defaults reserve no memory at startup. They cap concurrent
managed body buffering at eight requests and 512 MiB of aggregate serialized
body data. Keep this byte budget below the container memory limit to leave
headroom for JSON parsing, guardrails, connection pools, and normal runtime
state. [Request log](operations/request-log.md) has a separate capture budget.
At the default limit, 64 pairs of 64 KiB buffers can hold up to 8 MiB of raw
input across active and queued captures. Allow additional space for processing,
encryption and query results. To let a pod absorb short upload bursts, set
`GATEWAY_MAX_BODY_WAITERS` to the number of extra requests it can hold and
`GATEWAY_BODY_WAIT_TIMEOUT_MS` to their maximum wait. See
[waiting for upload capacity](operations.md#waiting-for-upload-capacity).

`GATEWAY_ADMIN_TOKEN` is optional. Set it only for the first startup against a
fresh database when you want to seed a known `op_live_...` operator token. Omit
it to let Gateway generate and print a one-time operator token. After an active
operator token exists in PostgreSQL, env changes are ignored; rotate the token
from the Admin portal to change it.
Concurrent replicas using the same configured token retain the first successful
bootstrap without replacing it. A prefix collision with only a disabled or
revoked historical token still fails startup; use a fresh bootstrap token.

## PostgreSQL Container

For local container testing:

```bash
docker run --rm --name relayna-postgres \
  -p 5432:5432 \
  -e POSTGRES_USER=relayna_gateway \
  -e POSTGRES_PASSWORD=relayna_gateway \
  -e POSTGRES_DB=relayna_gateway \
  postgres:16
```

Use:

```text
postgres://relayna_gateway:relayna_gateway@host.docker.internal:5432/relayna_gateway
```

## Redis Container

```bash
docker run --rm --name relayna-redis -p 6379:6379 redis:7
```

Use:

```text
redis://host.docker.internal:6379
```

## Kubernetes

The repository includes a production-hardened example manifest at
`deploy/kubernetes/relayna-gateway.yaml`. It keeps public proxy traffic and the
private control plane on separate Services.

1. Use the image published by the tag-based release workflow:

   ```text
   ghcr.io/sarattha/relayna-gateway:1.0.0
   ```

   To build and publish manually to another registry:

   ```bash
   export RELAYNA_GATEWAY_IMAGE="<your-registry>/<your-org>/relayna-gateway:1.0.0"
   docker build -t "$RELAYNA_GATEWAY_IMAGE" .
   docker push "$RELAYNA_GATEWAY_IMAGE"
   ```

2. Update the Deployment image when you use a different registry or tag:

   ```yaml
   image: <your-registry>/<your-org>/relayna-gateway:1.0.0
   ```

3. Store secrets through your cluster secret manager:

   ```bash
   kubectl create secret generic relayna-gateway-secrets \
     --from-literal=DATABASE_URL='postgres://user:password@postgres:5432/relayna_gateway' \
     --from-literal=REDIS_URL='redis://redis:6379' \
     --from-literal=LITELLM_BASE_URL='http://litellm:4000' \
     --from-literal=LITELLM_SERVICE_KEY='sk-litellm-service-key' \
     --from-literal=GATEWAY_ADMIN_TOKEN='op_live_replace_with_secret_value' \
     --from-literal=RELAYNA_STUDIO_BASE_URL='http://relayna-studio-backend:8000' \
     --from-literal=RELAYNA_STUDIO_TOKEN='studio-gateway-token' \
     --from-literal=ENTRA_AUTH_ENABLED='false' \
     --from-literal=ENTRA_RELAYNA_KEY_HEADER='X-Relayna-Key' \
     --from-literal=APIGEE_TRUSTED_HEADER_ENABLED='false' \
     --from-literal=APIGEE_TRUSTED_HEADER_SECRET=''
   ```

   For Entra portal sign-in, also create the dedicated
   `relayna-gateway-portal-oidc` Secret with the matching
   `portal-private-key.pem` and `portal-certificate.pem` values. Put portal and
   owner Entra identifiers, issuer URLs, redirect URLs, and the temporary
   `PORTAL_ADMIN_EMAILS` plus `PORTAL_ADMIN_OBJECT_IDS` allowlists in
   `relayna-gateway-config`. See
   [Entra Integration Requirements](operations/entra-integration-requirements.md).

4. Apply the manifest:

   ```bash
   kubectl apply -f deploy/kubernetes/relayna-gateway.yaml
   ```

5. Verify readiness:

   ```bash
   kubectl rollout status deployment/relayna-gateway
   kubectl port-forward svc/relayna-gateway-control 8081:8081
   curl http://127.0.0.1:8081/admin-ui/readyz
   ```

6. Validate the manifest before applying cluster-specific edits:

   ```bash
   kubectl apply --dry-run=client -f deploy/kubernetes/relayna-gateway.yaml
   ```

7. For an Entra-enabled deployment, run the read-only raw-manifest verifier:

   ```bash
   scripts/entra/verify-deployment.sh \
     --namespace <gateway-namespace> \
     --control-ingress-namespace <internal-ingress-namespace> \
     --certificate-file <approved-public-certificate.pem>
   ```

## Network Exposure

Expose only `relayna-gateway-proxy` to clients that need LLM traffic. Keep
`relayna-gateway-control` private or protected by internal ingress, VPN,
identity-aware proxy, or strict network policy.

Browser and administrator control-plane paths are rooted under `/admin-ui`,
workload monitoring uses `/owner/v1`, and the optional
[service management API](operations/service-management.md) uses
`/management/v1`. Route the enabled prefixes to the private control Service even when another gateway
owns `/`, `/healthz`, `/readyz`, and `/metrics`. Use
`/admin-ui/healthz`, `/admin-ui/readyz`, and `/admin-ui/metrics` for probes and
scrapers.

The Kubernetes example uses restricted pod security defaults:

- non-root UID/GID `10001`
- `readOnlyRootFilesystem: true`
- `seccompProfile: RuntimeDefault`
- `allowPrivilegeEscalation: false`
- all Linux capabilities dropped

The supply-chain work also adds strict CI security checks, release
metadata validation, SBOM generation, image signing, provenance, and documented
temporary security exceptions. Treat failures in those checks as blocking
unless an exception is explicitly documented in
[Security Exceptions](security-exceptions.md).

The included NetworkPolicy is intentionally restrictive. Replace the example
namespace labels, service selectors, and provider egress CIDR with values that
match your cluster. The placeholder provider egress block uses documentation
CIDR `203.0.113.0/24` and will not reach real providers until you replace it or
route provider traffic through an approved egress gateway.

For local development, port-forward the control Service or run the container
directly. Do not expose `/admin-ui/admin/*`, `/admin-ui/metrics`, or operator
token workflows on a public ingress.

## Authentication Abuse and Memory Protection

`GATEWAY_PREAUTH_SOURCE_RPS` (default `100`) and
`GATEWAY_PREAUTH_SOURCE_BURST` (default `200`) accept integers from 1 to
1,000,000. They limit requests per actual peer IP per Gateway process before
routing/authentication store work. Both listeners share the same limiter. Set
these for the expected aggregate behind NAT or an ingress: Gateway intentionally
does not interpret `X-Forwarded-For`, `X-Real-IP`, or `Forwarded` as a source
identity. Source limits are per pod; replica counts multiply aggregate capacity.
The 64-active-request admission cap permits 128 additional waiters for at most
250 ms. This queue retains headers and connections but does not consume request
bodies. It is independent of body slots and the two-worker/eight-waiter/250-ms
Argon2 bounds. Identical virtual-key proofs share a verification job, with at
most ten jobs, 63 followers per proof, 64 followers globally, and a one-second
subscriber deadline. Current key state is still checked separately per request.
These bounds can reject sustained traffic or many distinct cold keys; they do
not reserve capacity for control-plane readiness. Liveness and metrics remain
exempt. Monitor the cause-specific `gateway_auth_admission_events_total`
counter alongside per-listener denials. Clients should honor `Retry-After` and
add jitter.

Enforce original-client request and connection limits at the trusted ingress as
well. The existing nginx-compatible Ingress example sets 100 RPS, burst
multiplier 2, and 64 connections per source per controller replica. Merge these
values into the **existing controller's** ConfigMap, for both public and internal
controllers; they are controller settings, not Ingress annotations:

```yaml
data:
  limit-req-status-code: "429"
  limit-conn-status-code: "429"
  use-forwarded-headers: "false"
  enable-real-ip: "false"
  allow-snippet-annotations: "false"
```

This direct-peer example assumes the ingress sees the client source IP. Behind a
load balancer, configure real-IP/PROXY protocol only for its explicit trusted
CIDRs, restrict controller access to that load balancer, and verify that spoofed
forwarded headers cannot change the limiting key. Do not use a trust-all CIDR.
Tune limits for NAT clients and active streams. Limits and error formatting at
the edge depend on the controller; Gateway's JSON/Retry-After contract applies
to Gateway-generated denials. See the controller's
[rate-limit settings](https://kubernetes.github.io/ingress-nginx/user-guide/nginx-configuration/annotations/#rate-limiting)
and [status/trust settings](https://kubernetes.github.io/ingress-nginx/user-guide/nginx-configuration/configmap/).

The community ingress-nginx controller was
[retired in March 2026](https://kubernetes.io/blog/2026/03/30/kubernetes-v1-36-sneak-peek/).
The existing manifest is a legacy compatibility example, not a recommendation to
install that controller. Use a maintained controller and translate these limits
and trust settings to its supported policy API. Validate the effective policy
with repeated requests, parallel connections, and forged forwarding headers
before exposing the service. Direct-pod benchmarks do not validate ingress policy.

On Linux, Gateway disables process dumping with `PR_SET_DUMPABLE=0` and sets
both soft and hard `RLIMIT_CORE` to zero **before loading configuration**. It
reads the settings back and aborts startup if either protection fails. Both are
needed because [piped core collectors can ignore RLIMIT_CORE](https://man7.org/linux/man-pages/man5/core.5.html).
Normal same-user debugger/ptrace access is also restricted by the
[dumpable attribute](https://man7.org/linux/man-pages/man2/PR_SET_DUMPABLE.2const.html).
Non-Linux development builds do not apply these Linux controls; configure the
platform's crash-report and debugger policy separately.

The pod example also disables service-account token automounting, alongside
non-root execution, dropped capabilities, read-only root filesystem, and
RuntimeDefault seccomp. Keep `hostPID` and privileged containers disabled.
Operator RBAC must not grant `pods/exec`, `pods/attach`,
`pods/ephemeralcontainers`, secret reads, or node debugging to ordinary observers.
Kubernetes RBAC grants are additive: omitting these permissions in one Role does
not revoke permissions from another binding. Restrict and audit break-glass
access and access to node crash collectors and diagnostics storage. Do not retain
process dumps in support bundles.

These controls reduce accidental dump exposure and ordinary peer-process access;
they cannot protect live credentials from host administrators, privileged
container access, or arbitrary code execution inside Gateway. Zeroization covers
owned short-lived verifier buffers, not every parser/library/allocator copy.

## Guardrail Configuration

Database migrations create the guardrail catalog, key policy, execution event,
and per-key override tables/columns on startup. The built-in `pii-redact`
catalog entry is enabled but not default-on, so existing keys keep unguarded
behavior until an operator selects guardrails for the key.

Use Admin portal Guardrails to manage global catalog defaults:

- `runtime_config` is the actual default config used when a guardrail runs.
- `config_schema` documents the shape operators should use for runtime config.
- HTTP guardrail endpoint URL, timeout, and bearer token are separate catalog
  fields. Bearer tokens are write-only and are never returned by the API.

Use Admin portal Keys to manage each key:

- `mandatory_guardrails` always run for that key.
- `optional_guardrails` may run when the client requests them.
- `forbidden_guardrails` are hidden from discovery and rejected if requested.
- `guardrail_config_overrides` tunes selected guardrails per key.

Per-key overrides are shallow-merged over the catalog runtime config. They must
be JSON objects, and they only take effect when the guardrail is applied by
mandatory, optional, default-on, or client-requested policy. For example, one
key can restore `pii-redact` placeholders in responses while another leaves
redacted placeholders in the final output:

```json
{
  "guardrail_policy": {
    "mandatory_guardrails": ["pii-redact"],
    "optional_guardrails": [],
    "forbidden_guardrails": [],
    "guardrail_config_overrides": {
      "pii-redact": {
        "restore_output": false
      }
    }
  }
}
```

When guarded traffic may stream, ensure every selected response guardrail
supports `during_call`; otherwise Gateway fails closed with
`guardrail_unavailable` instead of buffering an unsupported stream.

## Studio Import Connectivity

Gateway imports Studio services by calling the Studio backend endpoint
`GET /studio/gateway/services`. The configured Studio base URL should therefore
be the backend base URL. `RELAYNA_STUDIO_BASE_URL` and `RELAYNA_STUDIO_TOKEN`
remain startup fallbacks; operators can override them in Admin portal Settings
without restarting Gateway. Clearing the persisted base URL returns Gateway to
the environment fallback.

| Deployment shape | Example value |
| --- | --- |
| Gateway and Studio on the same host | `http://127.0.0.1:8000` |
| Gateway in Docker, Studio on host | `http://host.docker.internal:8000` |
| Gateway and Studio in Kubernetes | `http://relayna-studio-backend:8000` |
| Gateway to protected Studio over TLS | `https://studio.internal.example.com` |

Test Studio directly:

```bash
curl -sS "$RELAYNA_STUDIO_BASE_URL/studio/gateway/services"
```

Test through Gateway after startup:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -X POST \
  http://127.0.0.1:8081/admin-ui/admin/studio/connection/test

curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  http://127.0.0.1:8081/admin-ui/admin/studio/services
```

If Gateway returns `studio_unavailable`, check that the backend URL is reachable
from the Gateway process, that the path `/studio/gateway/services` exists, that
the effective token matches Studio's expected token when authentication is
enabled, and that Studio returns valid service names and route patterns.

## Azure Foundry identities

Foundry provider connections are saved in PostgreSQL. Each gateway replica obtains
and refreshes separate tokens for project Responses and resource-level Decision. AKS workload identity requires the
projected assertion file at `AZURE_FEDERATED_TOKEN_FILE` on every replica. Azure VM
managed identity uses IMDS directly. Client-secret connections use the provider's
write-only credential field. Changing a saved connection invalidates its token on
the next request; changing deployment environment or identity mounts still needs
a rollout. Upgrade all replicas before adding Foundry services. See the
[illustrated Foundry guide](azure-foundry.md) for integration modes, networking,
Azure roles, supported API scope and rollback notes.
