# Changelog

All notable changes to Relayna Gateway are documented in this file.

## 1.13.0 - 2026-12-24

### Managed identity provisioning and Request log

- Added [Request log](https://relayna.github.io/relayna-gateway/operations/request-log/)
  for completed LLM and service calls. Redacted previews are **on by default**
  for seven days. Review **Settings → Request logging** before routing traffic
  to upgraded instances. Administrators can disable either side per provider,
  connection or service. Filter or group calls by key, project, provider
  or service in List, Compact and Details views. Encrypted originals and
  audited reveal are opt-in.
- Added a [service management API](https://relayna.github.io/relayna-gateway/operations/service-management/)
  at `/management/v1` on the private control listener. A managed identity
  needs a Gateway management grant and the Entra application roles for its
  operations. Use `gateway.services.read` for discovery, `gateway.projects.manage`
  for projects and their service links, and `gateway.keys.manage` for issuing
  virtual keys and managing their service assignments. Monitoring access alone
  grants no provisioning rights. Request `api://<gateway-application-id>/.default`.
  The [managed identity client guide](https://relayna.github.io/relayna-gateway/operations/management-client/)
  includes a [downloadable OpenAPI contract](https://relayna.github.io/relayna-gateway/assets/api/management-v1.yaml)
  and [Python client](https://relayna.github.io/relayna-gateway/assets/examples/gateway_management.py).
- Administrators can edit grants and inspect each grant's projects and keys
  under **People & identities**. Removing a service or project from a grant
  can block existing keys without revoking them. Upgrade every instance
  before creating grants. Remove grants to revoke their keys before rollback.
- **Projects** and **Virtual keys** show the issuing grant. The Projects page
  distinguishes the original creator from the current manager. Use **More**
  for secondary row actions on the project, service and key inventories.

### Runtime and dependency updates

- Excluded the CP1255 and CP1258 converters from the Debian runtime for
  [CVE-2026-146838](https://security-tracker.debian.org/tracker/CVE-2026-146838).
  The image check verifies the excluded files and locale data before applying
  a [temporary scanner assessment](https://relayna.github.io/relayna-gateway/runtime-image-security/#cp1255-and-cp1258).
  The assessment expires January 23, 2027 UTC. Rebuild and redeploy to
  remove the converters from running instances.
- Updated the Admin UI test dependency `parse5` to 8.1.1.

### Upgrade and validation

- Follow the [upgrade and rollback checklist](https://relayna.github.io/relayna-gateway/deployment/#upgrade-to-1130)
  for four PostgreSQL migrations, additional connection capacity and
  retention planning. Back up the database before upgrading. v1.12.1
  refuses to start with the new migration history. Restore a compatible
  backup and reconcile access changes and usage before returning to it.
- The [v1.13.0 body admission benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.13.0/)
  covered 204 fresh-pod trials from 5 to 100 MiB. All 18 confirmations ran
  without restarts or out-of-memory events. Clients lost 30 rejection
  responses across two confirmations under overload. All six results are
  tested lower bounds. The 40 MiB workload left just 0.19 MiB of headroom
  at 38 slots per pod. Keep a safety margin when tuning concurrency.
  [Interactive report](https://relayna.github.io/relayna-gateway/assets/releases/v1.13.0/gateway-1.13.0-benchmarks.html) ·
  [Report JSON](https://relayna.github.io/relayna-gateway/assets/releases/v1.13.0/gateway-1.13.0-benchmarks.json) ·
  [Trial CSV](https://relayna.github.io/relayna-gateway/assets/releases/v1.13.0/gateway-1.13.0-trials.csv)

## 1.12.1 - 2026-12-21

### Service token limits and 429 diagnostics

- Ordinary registered HTTP services, including uploads and legacy aliases,
  now skip tokens-per-minute and per-request token limits by default.
  Request rates, spend budgets and body-size limits still apply. Provider
  routes and provider-bound services such as Azure Foundry stay metered.
- To [keep token checks](https://relayna.github.io/relayna-gateway/operations/#budgets-and-rate-limits)
  for selected services, set `GATEWAY_TOKEN_METERED_SERVICES` to their
  comma-separated registration names. Use `*` to keep the previous behavior
  for all services. No database migration or Redis reset is needed.
- [Investigate a 429](https://relayna.github.io/relayna-gateway/operations/traffic-monitor/#investigate-a-429)
  in Traffic or Usage. Gateway shows the request estimate, effective token
  limit and minute total including the rejected attempt. Local policy,
  rate and budget denials keep their correct failure stage even after
  Gateway selects an upstream.

### Release validation

- The [v1.12.1 body admission benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.12.1/)
  covered 250 fresh-pod trials from 5 to 100 MiB. All 18 confirmations ran
  without restarts or out-of-memory events. Clients lost 75 rejection
  responses across five confirmations under overload. All six results are
  tested lower bounds.

## 1.12.0 - 2026-12-20

### Relayna Bridge

- [Register one private SDK service](https://relayna.github.io/relayna-gateway/relayna-task-services/#register-a-relayna-bridge)
  for portable HTTP tasks, SSE replay, optional WebSocket updates and
  agent-facing MCP Tasks. Existing task and general WebSocket registrations
  keep their current behavior.
- Gateway binds Bridge tasks to the verified user and tenant. Reconnects,
  cancellation and approvals require the owner. Configure a delegated Entra
  scope and keep the SDK credential separate from caller identity.
- Check saved capabilities in **Services**. Verify the optional SDK mounts
  before enabling them. Inspect upstream timing, retries, polling, streaming
  and approval outcomes in Traffic when the SDK supplies evidence.
- [Roll out Bridge on a fresh origin](https://relayna.github.io/relayna-gateway/deployment/#upgrade-to-1120).
  Existing task IDs stay with the original registration.

### Dependency maintenance

- Removed `chrono` ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html))
  from Gateway, SQLx and Pingora. Gateway uses `time` and the patched Pingora
  library uses `httpdate`. No database migration or Redis reset is needed.

### Release validation

- [v1.12.0 body admission benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.12.0/)
  covered 216 fresh-pod trials from 5 to 100 MiB. All 18 confirmations ran
  without restarts or out-of-memory events. In two confirmations under
  overload, clients lost 16 rejection responses at 10 MiB and two at 100 MiB.

## 1.11.1 - 2026-12-18

### Microsoft Decision

- Fixed Azure HTTP 400 `no_content_length_header` on
  [Microsoft Decision 1.1 requests](https://relayna.github.io/relayna-gateway/azure-foundry/#send-an-image-to-microsoft-decision-11)
  ([#198](https://github.com/Relayna/relayna-gateway/issues/198)). Gateway sends
  the final JSON byte count in `Content-Length` for both fixed-length and
  chunked uploads, including images and requests changed by guardrails.
- [Upgrade all replicas](https://relayna.github.io/relayna-gateway/deployment/#upgrade-to-1111)
  from v1.11.0. No client, configuration or database changes are required.

### Release validation

- The [v1.11.1 body admission benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.11.1/)
  covers 246 native amd64 trials from 5 to 100 MiB. All 18 confirmations
  completed without a restart or out-of-memory event. In seven confirmations
  the client lost some rejection responses under overload.

## 1.11.0 - 2026-12-18

### Route ownership and WebSockets

- [Assign a saved provider](https://relayna.github.io/relayna-gateway/admin-portal/#give-a-connection-exclusive-ownership-of-an-inference-route)
  to Responses, Messages, chat completions or embeddings. Each route and
  its aliases share an owner. Use `POST /messages` as an alias for `POST /v1/messages`.
- Enable [managed WebSockets](https://relayna.github.io/relayna-gateway/websocket-transport/#managed-responses-takeover)
  on a compatible Responses owner, including a Microsoft Foundry deployment.
  Gateway checks policy, rate limits and budget and records usage for each turn.

### Microsoft Foundry

- [Register a model deployment](https://relayna.github.io/relayna-gateway/admin-portal/#configure-a-microsoft-foundry-deployment)
  with a client-facing alias. Test the service before assigning it to a matching
  route. Policy and usage records use the alias.
- Send text, JSON and [inline image assets](https://relayna.github.io/relayna-gateway/azure-foundry/#send-an-image-to-microsoft-decision-11)
  to Microsoft Decision 1.1 at `POST /services/{name}/systemone` using an existing
  Azure Foundry connection. New Decision services default to **10 MiB** for the
  complete JSON request, including base64 data. Saved limits stay in effect.

### Upgrade

- Startup applies three PostgreSQL migrations. Upgrade all replicas before
  assigning owners or creating new Foundry bindings. Existing routing stays
  in place until an administrator assigns an owner. A disabled owner blocks
  requests unless fallback was explicitly enabled.
  See [upgrade and rollback](https://relayna.github.io/relayna-gateway/deployment/#upgrade-to-1110).

### Release validation

- The [v1.11.0 body admission benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.11.0/)
  covers 262 fresh-pod trials on native amd64 across six request sizes from
  5 to 100 MiB. Of 18 resource-stable confirmations, 15 completed without
  transport errors.

## 1.10.0 - 2026-12-17

### Relayna task services

- Submit an interaction at `POST /v1/tasks/{task_id}/interactions` or
  `POST /services/{service}/tasks/{task_id}/interactions`. Gateway applies
  the service grant and policy, preserves command targets across guardrail
  rewrites and records matching SDK acceptance receipts in task usage.
- Enable `access.relayna_conversation` on a task registration to require
  command revisions and validate messages and snapshot restores. Read worker
  measurements at `GET /v1/tasks/{task_id}/revisions/usage` or the matching
  service route. These measurements stay separate from Gateway billing.
- Use the [portable service guide](https://relayna.github.io/relayna-gateway/relayna-task-services/#portable-services-preview)
  to discover standard, interactive and conversational SDK services on
  Spooltail or RabbitMQ with Redis. Both Gateway route families use the
  same service permissions.

### Compatibility

- Existing task registrations accept interaction requests subject to
  policy and SDK authorization. Conversation validation is opt-in.
  No PostgreSQL or Redis migration is required from v1.9.1.
  See [upgrade and rollback](https://relayna.github.io/relayna-gateway/deployment/#upgrade-to-1100).

### Release validation

- The [v1.10.0 body admission benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.10.0/)
  covers 224 fresh-pod trials on native amd64. All six payload sizes had at
  least three resource-stable confirmations. Of 18 confirmations, 15 were HTTP-clean.

## 1.9.1 - 2026-12-14

### Performance

- Gateway reuses the policy selected after upload when the buffered request
  is unchanged. A guardrail rewrite still triggers a fresh policy lookup.
- Gateway releases request buffers earlier and avoids copying JSON strings
  when the PII redactor finds no matches.
- Admission returns slots before recording telemetry. Compact latency
  histograms reduce memory use while preserving the monitoring API.

### Compatibility

- No configuration changes or database migrations are required from v1.9.0.
  See the [upgrade and rollback guide](https://relayna.github.io/relayna-gateway/deployment/#upgrade-to-191).

### Release validation

- The [v1.9.1 benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.9.1/)
  covered 246 native amd64 trials with 5, 10, 20, 40, 80 and 100 MiB JSON.
  All six sizes met the resource stability requirement. Five of 18
  confirmations lost some HTTP denial responses under overload. Every
  admitted request completed and passed body verification.
- In a separate comparison with v1.9.0 across 9,216 verified uploads,
  median trial p95 fell 37.5% for 1 MiB PII scans without matches.
  Peak container memory fell 8.0% for unguarded 5 MiB requests.
  At 128 KiB, median p99 rose 3.2%. The delayed-upstream comparison had a
  24.8 ms increase in worst p95 and a 1.04 MiB increase in peak container
  memory. Use the results for your workload when sizing replicas.

## 1.9.0 - 2026-12-13

### Added

- Follow **View reliability** from an Overview alert to Health, then choose
  **Failed requests** to investigate individual requests in **Usage & cost**.
  The project and rolling time range follow you through each step.
- Create a virtual key or open [customer usage](https://relayna.github.io/relayna-gateway/admin-portal/#customer-usage)
  directly from a project. Choose **Test access** on a key to simulate its
  policy without contacting a provider. Review the export scope before
  downloading Gateway or LiteLLM customer reports.

### Changed

- Overview displays each panel when its data arrives. The embedded Admin
  console ships minified JavaScript and CSS.
- Gateway reuses response buffers and waits for the complete body before
  running post-call guardrails. It releases the original JSON bytes after
  parsing while keeping the memory reservation through serialization.

### Fixed

- Health distinguishes missing samples, unavailable data and stale readings
  from a measured zero. The Usage request-volume chart shows gaps for missing
  buckets.
- Closing **Add provider** preserves safe draft fields on the Providers page.
  Re-enter credentials when you reopen it. Creating a project-owned key from
  **All projects** now requires an explicit project choice.
- Narrow screens offer section and breakdown menus. Alert details and
  actions line up across severity levels.

### Security

- Streaming guardrails check the final buffered bytes even when the upstream
  signals completion separately. They reassemble UTF-8 characters split
  across chunks and discard pending output on a block or a failed
  `fail_closed` check.
- The Admin console restricts scripts and framing, disables content-type
  sniffing and omits referrers. Reverse proxies must preserve the
  [console HTML and headers](https://relayna.github.io/relayna-gateway/admin-portal/#serving-the-console-behind-a-reverse-proxy).
- Update `serde_json` to 1.0.157, refresh the Debian 13 Distroless image
  and retire the runtime image scan exceptions. CI now audits Admin build
  dependencies alongside runtime dependencies.

### Compatibility

- Upgrades from v1.8.0 require no PostgreSQL or Redis migration. Review the
  [upgrade guide](https://relayna.github.io/relayna-gateway/deployment/#upgrade-to-190)
  before rolling out to consoles embedded in another site.

### Release validation

- The [v1.9.0 benchmark](https://relayna.github.io/relayna-gateway/benchmarks/v1.9.0/)
  covered 241 native amd64 trials across 5, 10, 20, 40, 80 and 100 MiB JSON.
  All 18 confirmation trials completed without transport errors, out-of-memory
  events or restarts. The full search includes failures at resource limits.
  Leave memory headroom when choosing production settings.
- In a [matched 5 MiB comparison](https://relayna.github.io/relayna-gateway/benchmarks/v1.9.0/#same-runner-latency-and-memory-comparison)
  against v1.8.0, the highest trial p95 was 17.3 ms higher and peak RSS was
  0.14 MiB higher. Each version ran three trials with 12 seconds of mock
  service delay per successful request.

## 1.8.0 - 2026-12-03

### Added

- Configure OpenAI and Anthropic directly from Gateway Admin or run Gateway
  with registered services and no LLM provider. LiteLLM is optional.
- Register service routes automatically for vLLM, SGLang, Ollama, and LiteLLM.
  Use **Provider access** to grant configured endpoints when creating a virtual
  key. See [provider configuration](docs/admin-portal.md#4-create-the-provider-configuration).
- Govern registered Relayna SDK task services with virtual key grants and
  service-scoped usage. Submit and track tasks through `/v1/tasks`, retrieve
  terminal results, and list or download artifacts. Inspect status, results,
  and artifacts in Gateway Admin. See [Relayna task services](docs/relayna-task-services.md).
- Report and export Gateway customer usage using `x-customer-id`. LiteLLM
  customer cost reporting continues to use `x-litellm-customer-id`. See
  [customer usage](docs/admin-portal.md#customer-usage).

### Fixed

- Share in-flight verification across concurrent requests with the same
  operator token to reduce authentication overload during Admin navigation.
- Ship the updated `libzstd1` package in the Debian 13 runtime image.
- Replace the yanked `pin-project-lite` 0.2.17 with 0.2.19. See the
  [upstream release notes](https://github.com/taiki-e/pin-project-lite/releases/tag/v0.2.19).

### Compatibility

- Gateway applies PostgreSQL migrations for task usage, saved provider
  connections, customer attribution, and provider-managed services at startup.
  Existing LiteLLM connections keep their legacy paths until an operator
  explicitly moves them to service routes. See the
  [upgrade guide](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-180).

### Release validation

- Completed 226 audited native amd64 trials across 5, 10, 20, 40, 80, and
  100 MiB JSON, with three resource-stable confirmations per size. See the
  [benchmark results](https://sarattha.github.io/relayna-gateway/benchmarks/v1.8.0/).

## 1.7.1 - 2026-11-24

### Fixed

- Let **Require Entra** inherit the Gateway audience when the endpoint audience
  is blank, including when creating an Accessa service.
- Explain the inherited audience in both Entra editors.

### Release validation

- Completed 259 native amd64 trials across six JSON sizes, with three
  resource-stable confirmations per size. See the
  [audited benchmark results](https://sarattha.github.io/relayna-gateway/benchmarks/v1.7.1/).

## 1.7.0 - 2026-11-24

### Added

- Support Accessa Phase 1 channel metadata, named-agent routes and HTTP-only
  bindings for CAI. See [Accessa channels](docs/accessa-channels.md).
- Let an Entra authentication profile inherit the configured Gateway audience
  when its profile audience is blank.

### Compatibility

- Existing registrations work with the new Gateway. Upgrade all replicas
  before saving the new route patterns or inherited-audience profiles. See
  the [upgrade guide](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-170).

### Release validation

- Completed 254 native amd64 trials across 5, 10, 20, 40, 80, and 100 MiB JSON,
  with three resource-stable confirmations per size. See the
  [audited benchmark results](https://sarattha.github.io/relayna-gateway/benchmarks/v1.7.0/).

## 1.6.0 - 2026-11-24

### Added

- Manage LiteLLM audio transcription in **Discover → Routes**. The dedicated
  direct passthrough route configures enablement, endpoint identity, timeout,
  and request and response limits for `/v1/audio/transcriptions` and
  `/audio/transcriptions`.
- Enforce Relayna-key model and streaming policy on multipart transcription
  uploads while forwarding the original body to LiteLLM.

### Security

- Update the locked `url` dependency to 2.5.9 for RUSTSEC-2026-0592.
- Document two time-limited image-scan exceptions for OpenSSL QUIC findings.
  Gateway uses rustls for network TLS and uses OpenSSL for portal key and
  certificate handling.

### Compatibility and validation

- The migration preserves existing wildcard passthrough until an operator
  sets dedicated route enablement. See the
  [upgrade guide](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-160)
  and [release validation](https://sarattha.github.io/relayna-gateway/benchmarks/v1.6.0/).
- Complete 239 fresh-pod trials across six JSON sizes, with three clean
  confirmations per size. In the matched 5 MiB comparison, v1.6.0 and v1.5.0
  each verified 50 of 96 requests with eight slots per pod.

## 1.5.0 - 2026-11-19

### Added

- Add an opt-in, per-pod upload wait queue. Operators can set the maximum
  number of waiting requests and their deadline. Prometheus reports current
  waiters and counts queue-full and timeout rejections separately. A deadline
  releases a reserved slot while the gateway awaits the first body chunk.

### Fixed

- Prevent HTTP/1.1 upstreams from hanging when a guardrail rewrite changes the
  length of a buffered request. Providers and registered services must accept
  chunked uploads for nonempty buffered requests that can run an enabled
  guardrail, even when the request ultimately selects none.

### Changed

- Upgrade the PostgreSQL driver to SQLx 0.9.1 and remove the temporary SQLite
  dependency backport. The optional SQLite binding remains pinned at 0.39.1.

### Compatibility and validation

- Upload waiting defaults to disabled. Operators can enable a bounded queue
  per pod. Existing PostgreSQL and Redis state needs no data conversion.
  [Upgrade guide](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-150).
- The [release benchmark](https://sarattha.github.io/relayna-gateway/benchmarks/v1.5.0/)
  records 265 resource trials across six body sizes. In the matched 5 MiB test,
  v1.5.0 and v1.4.0 each verified 48 of 96 requests with eight slots per pod.
- With 192 waiters per pod, all 24,000 mixed-size burst requests verified across
  three trials. Verified p95 was 1.59 seconds and the busiest gateway container
  peaked at 406 MiB. The [earlier feature study](https://github.com/sarattha/relayna-gateway/pull/155#issuecomment-6998339170)
  covers sustained overload, socket memory and the LiteLLM comparison.

## 1.4.0 - 2026-11-14

### Added

- Let approved monitoring workloads discover projects with `GET /owner/v1/projects`
  using verified Entra tokens and enabled exact tenant/client/object/app-role bindings.
- Add `GET /owner/v1/projects/{project_id}/keys` for safe current virtual-key
  metadata, including unused, disabled, revoked and expired keys. Returned UUIDs
  work with existing project usage filters; raw keys and verifier hashes stay private.
- Document the [project, key and usage flow](https://sarattha.github.io/relayna-gateway/operations/entra-portal-and-owner-monitoring/#discover-projects-keys-and-usage-with-a-bearer-token).

### Changed

- Enforce locked, all-feature dependency policy and reject affected SQLite
  bindings. Align CI Gitleaks with the global allowlist syntax and scan complete
  publishing history without unrelated local checkpoint refs.
- Review published SQLx 0.9.0 and retain the SQLite binding backport because
  that release still excludes the patched 0.39 bindings.

### Compatibility and upgrade

- Preserve portal project responses and membership roles, proxy authentication,
  usage events and PostgreSQL/Redis state. No migration is required.
- Monitoring authorization remains project-wide; `key_id` filters results but
  adds no key-specific permission boundary. Inventory follows current membership;
  usage retains historical project attribution.
- See the [upgrade guide](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-140).

### Release validation

- Complete 263 fresh native amd64 resource trials across all six sizes, with
  three stable confirmations per selected setting. Audit all raw observations;
  conservatively label the settings tested lower bounds and retain failed
  trials, lost denial replies, image/harness provenance and checksums.
- Complete the controlled comparison against immutable v1.2.0 with three
  HTTP-clean fresh-pod trials per version and zero transport errors, OOMs or
  restarts. Preserve reports and original evidence in an immutable documentation
  archive. Final-head checks and required review remain merge gates. See the
  [1.4.0 validation record](https://sarattha.github.io/relayna-gateway/benchmarks/v1.4.0/).

## 1.3.0 - 2026-11-14

### Added

- Report LiteLLM cost and request count per customer ID in **Usage & cost** for
  Relayna keys with enabled LiteLLM credential mappings, including
  `managed_by_gateway` requests. Browse 50 registered customers per page
  (100 maximum), look up an exact ID and select up to 366 inclusive UTC days.
- Stream all currently registered customers' matching usage to CSV in bounded
  100-ID batches, with cancellation, spreadsheet-safe IDs and two concurrent
  exports per Gateway process. Export is independent of the current page or
  exact-ID filter and requires `usage:export`.
- Add a dedicated [customer usage and costs guide](https://sarattha.github.io/relayna-gateway/litellm-customer-usage/)
  covering setup, data ownership, pagination, permissions, APIs and exports.

### Changed

- Read customer directories and key-scoped aggregates from LiteLLM on demand;
  do not replicate customer records or customer-cost totals into Gateway's
  database. The browser retains at most three pages for 30 seconds.
- Refresh vulnerable optional SQLite/Quinn and JavaScript tooling dependencies.
  Retain the SQLx SQLite driver with a manifest-only binding compatibility
  backport outside Gateway's PostgreSQL runtime feature graph.

### Compatibility and upgrade

- Add report/export endpoints without changing v1.2.0 proxy, usage, budget,
  configuration or persisted-state contracts. No database or Redis migration
  is required. Reads require `usage:read`; exports require `usage:export`.
- Require bounded LiteLLM customer listing and complete daily customer
  aggregates. Shared mapped credentials include traffic outside Gateway;
  deleted customer IDs require exact lookup for retained history. Deep-page
  latency depends on LiteLLM's offset pagination and database performance.
- See [upgrade instructions](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-130).

### Release validation

- Complete 207 fresh native amd64 adaptive body-admission trials across all
  six sizes, with three stable confirmations per selected setting. Preserve
  audited HTML/JSON/CSV, provenance, failed trials and checksums in an immutable
  documentation archive. The 10 MiB setting establishes a repeated resource
  edge; other sizes remain tested lower bounds requiring production headroom.
- Complete the same-runner comparison against the immutable v1.2.0 image:
  three HTTP-clean fresh-pod trials per version, with no transport errors,
  OOMs or restarts. Preserve candidate/baseline HTML/JSON/CSV, original raw
  evidence, image manifests and the audit. Final-head CI and required reviews
  remain merge/release gates. See the [versioned validation record](https://sarattha.github.io/relayna-gateway/benchmarks/v1.3.0/).
  Synthetic million-row export checks do not replace release validation.

## 1.2.0 - 2026-11-06

### Added

- Add optional size-aware and elastic body admission. Estimated byte charges
  let small requests share available capacity, with a protected small-body
  reserve, bounded upload time and a separate upstream-request/stream limit.
  Elastic mode reserves parsing workspace when processing starts and releases
  excess scratch reservations across asynchronous waits.
- Expose fixed-cardinality authentication admission metrics for source limits,
  queue saturation, deadlines, verification sharing and warm-proof hits.

### Changed

- Reuse complete-body JSON analysis, effective policy reads, guardrail HTTP
  connections and multiplexed Redis connections within their existing policy
  and accounting contracts. Bound serialization and retain body reservations
  until the last forwarded buffer reference is released.
- Reuse successful virtual-key secret proofs for at most 60 seconds while
  reading current key state for every request. Concurrent identical cold
  proofs share one verification job; each successful subscriber independently
  rechecks current key state before authorization.
- Bound authentication to 64 active HTTP admissions and 128 FIFO waiters with
  a 250 ms deadline. Crypto work uses two workers, eight waiting leaders
  and bounded proof subscribers. Cancellation releases queued capacity without
  abandoning followers or releasing a running verifier early.

### Security

- Apply credential syntax/size checks and actual-peer source limits before
  database or crypto work. Bound unauthenticated denial persistence, redact
  key debug output, zeroize owned secret buffers and disable Linux core dumps
  and process dumpability by default.
- Retain the v1.0.2 digest-pinned Debian 13 Distroless runtime and image gates
  covering all High/Critical vulnerability dispositions.
- Replace its affected zlib with Debian's checksum-pinned
  `1:1.3.dfsg+really1.3.2-4` package for amd64/arm64, fixing CVE-2026-76844 and
  CVE-2026-85091. Remove the old library and retain the genuine package inventory.
  A documented scanner exception applies only to this exact fixed package on
  amd64/arm64 and expires 6 December 2026; unpatched versions remain blocked.

### Fixed

- Preserve the live input allocation and processing workspace while serializing
  guardrail rewrites, including chunked and underestimated-length bodies. Charge
  output growth separately and retain its allocation through forwarding.
- Keep simultaneous replicas using the same configured bootstrap operator token
  from failing startup on a duplicate prefix. The winning token remains unchanged;
  a collision without an active operator still fails closed.
- Wait for PostgreSQL TCP readiness in CI/benchmark fixtures and prefer repeated
  stable settings over one-off discoveries in capacity summaries.

### Compatibility and upgrade

- Preserve public routes, key formats, policy/accounting contracts, PostgreSQL
  schemas and Redis state. No data migration is required. Default body
  admission remains eight retained bodies and 512 MiB per process; size-aware,
  elastic and upstream limits require explicit configuration.
- Capacity exhaustion can return `503 authentication_overloaded`; source
  exhaustion returns `429 source_rate_limit_exceeded`, with `Retry-After: 1`.
  Review ingress/NAT aggregation and the default 100 requests/s, burst 200
  actual-peer limit. Linux startup fails if required dump protection cannot
  be installed. See the [upgrade guide](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-120).
- Byte estimates are not RSS bounds. Elastic workspace upgrades may reject
  already-uploaded bodies; bounded waiting can increase successful-request
  tail latency. Warm proofs do not cache authorization or remove state reads.

### Release validation

- Complete fresh native amd64 adaptive validation of the corrected runtime at
  5, 10, 20, 40, 80 and 100 MiB: 254 fresh-pod trials, with three resource-stable
  confirmations per selected setting. All sizes establish tested lower bounds,
  not production slot recommendations. The 10 MiB confirmations include one
  trial with two lost denial replies, reconciled to server admission counters.
  The [versioned validation record](https://sarattha.github.io/relayna-gateway/benchmarks/v1.2.0/)
  links audited HTML/JSON/CSV, raw/failed trials, provenance and checksums.
- Include a separate same-runner comparison against immutable v1.0.2 at 5 MiB,
  eight slots/pod and three trials per version. Its small sequential cohort and
  deliberate upstream pauses do not establish general throughput improvements.
- Preserve all three preceding attempts, including the completed 239-trial
  pre-review study, through immutable evidence archives and pinned documents.
  Earlier uniform/mixed-body and controlled HTTP/SSE/WebSocket/LiteLLM studies
  remain attributable to their original candidate commits.

## 1.0.2 - 2026-11-04

### Fixed

- Remediate the runtime OS-package findings tracked in
  [#149](https://github.com/sarattha/relayna-gateway/issues/149) with a
  digest-pinned Debian 13 Distroless runtime and matching Debian 13 builder.
  Omit unused distribution utilities while retaining glibc, OpenSSL, CA roots
  and GCC runtime libraries. Document applicability of all 12 reported CVEs.

### Changed

- Test the actual production image with fresh PostgreSQL/Redis, portal RSA
  certificate loading, HTTP/SSE/WebSocket/TLS forwarding, authentication
  denials, Usage, monitoring and graceful shutdown. Block CI and release image
  scans on all High/Critical dispositions, including unfixed findings.
- Mount digest-pinned static sampler tools only in benchmark pods so release
  measurements continue to use the production image without an embedded shell.
  Record the changed sampler method and timestamp resolution in provenance.

### Compatibility and upgrade

- Preserve public routes, authentication, policy, usage, configuration, ports,
  UID/GID 10001 and glibc allocator tuning. No database or Redis migration is
  required. Body-admission defaults remain eight slots and 512 MiB per process.
- The runtime has no shell or package manager; use external debug containers
  for diagnostics. The existing five-minute Pingora SIGTERM grace exceeds the
  deployment manifest's 45-second grace; this separate mismatch is documented.
- Earlier packaging scans cleared all 12 reported CVE IDs and all High/Critical
  records, with 36 Medium and 8 Low records retained per image. Full scan
  evidence and current results accompany release validation.

### Release validation

- The owner explicitly waived benchmark completion for v1.0.2 on 4 November
  2026 and requested stopping the remaining runs. No completed six-size resource
  study, new capacity limit or release-to-release performance claim is made.
  The completed same-runner comparison and interrupted work remain identified
  in [v1.0.2 validation](https://sarattha.github.io/relayna-gateway/benchmarks/v1.0.2/).
- Full repository verification, UI checks, actual-image protocol/TLS/auth checks,
  image vulnerability gates and continuous ten-minute monitoring/Usage checks
  pass on the runtime candidate. Final-head CI and merge gates still apply.

## 1.0.1 - 2026-10-27

### Changed

- Adopt self-hosted Manrope 4.505 throughout the Admin/Owner console,
  sign-in, charts and documentation. Regenerate every product wordmark and
  banner from the official font and include its SIL Open Font License 1.1.
- Upgrade Pingora to 0.9.0 to address RUSTSEC-2026-0388, RUSTSEC-2026-0389
  and RUSTSEC-2026-0390. Patch its unchanged header-codec source to use
  zstd 0.14.3 / zstd-safe 8.2.0, removing the vulnerable compression bindings.
  Update the yanked spin lockfile entry to 0.9.9.

### Fixed

- Align recorded-reliability metrics, creation-drawer action rows and square
  icon controls in both themes and on narrow screens.
- Replace the unlabeled compact sparkline with a visible, labeled arrival-rate
  chart showing requests per second, observation times and missing samples.
- Label body-capacity meters as buffered body slots and reserved body bytes;
  explain how requests remain in flight after buffer reservations are released.

### Compatibility and upgrade

- Keep released application URLs and font URLs available. Retired font URLs
  serve Manrope; no authentication, policy, usage or database migration is
  required. Body-admission defaults remain eight slots and 512 MiB per process.
- Pingora's patched HTTP/2 handling rejects authority/Host mismatches and bounds
  default header/stream resources. No compression format or cached-header
  serialization code is changed by the dependency-only header-codec patch.

### Release validation

- Complete 212 fresh native amd64 body-admission trials across all six sizes,
  with three clean fresh-pod confirmations per selected setting. Publish
  audited HTML/JSON/CSV, raw and failed trials, hardware/image/harness provenance
  and checksums in [v1.0.1 validation](https://sarattha.github.io/relayna-gateway/benchmarks/v1.0.1/).
  Near-boundary settings need production headroom; differing hardware prevents
  a release-to-release performance claim. Full local verification and the
  continuous ten-minute protocol/Usage monitoring CI check pass.

## 1.0.0 - 2026-10-25

### Added

- Scale all-project Usage with a visible 24-hour default, independent summary
  and event loading, lazy breakdowns, prefix suggestions, snapshot cursors,
  page-first guardrail enrichment, and bounded-memory exports.
- Separate active HTTP/SSE requests and WebSocket sessions from recent
  completions. Add completion-time history, protocol filters, bounded active
  registries, and explicit saturation and reconnect coverage.
- Monitor per-instance and fleet request rates, protocol counts, body-buffer
  occupancy/vacancy, admission and recording failures, rolling latency
  distributions, and nullable process diagnostics without requiring a collector.
- Update every Admin and Owner page, access screen, action drawer and
  policy-layer view with consistent light/dark themes, charts,
  configuration diagrams, accessible help and responsive layouts.
- Add the native two-pod adaptive body-admission CLI with retained HTML, JSON,
  CSV, failed trials and immutable runtime/harness provenance. Record the fixed
  180-second observation window and retain earlier deadline-censored failures.

### Fixed

- Run virtual-key Argon2 verification on at most two blocking workers per
  process so bursts do not starve async I/O and database pool progress. Preserve
  hashing parameters, key-state checks and cancellation-safe worker bounds.
- Keep PostgreSQL analytics separate from forwarding queries and use
  parameter-specific plans. Preserve native historical percentiles and default
  numeric cost-threshold semantics.
- Preserve cursor membership through transaction-ID epochs and repricing;
  apply the insertion boundary to guardrail counts and retain legacy rows.
- Preserve detailed active investigations and older pages across Pause/Resume;
  mark stale, missing and incompatible fleet observations explicitly.
- Keep all Usage page reads within one three-request browser budget, prioritizing
  summary/events before optional Show all sections and cancelling superseded work.
- Apply explicit Active Traffic windows to request start time across loading,
  pagination and polling; preserve unbounded visibility of old open sessions.
- Parse bounded Usage suggestions with numeric/boolean filters, classify
  response-detected event streams as SSE, and complete terminal monitoring
  before Accessa Redis cleanup.
- Release the previous Health pulse poller, requests and charts before direct
  Health rerenders, including repeated checks and debug-bundle actions.
- Upgrade Tokio to the patched LTS version for RUSTSEC-2026-0386.

### Compatibility and upgrade

- The major version marks the expanded operational console.
  Released v0.1.49 HTTP/authentication, provider, streaming, Usage and accounting
  contracts remain supported; existing Admin UI asset paths remain stable.
- Apply three additive migrations for chronological indexes, Traffic completion
  and protocol fields, and immutable insertion markers. No historical backfill
  or ledger rewrite is performed. Schedule index-build I/O and locks.
- Budget up to 14 PostgreSQL connections per store/replica (10 primary + 4
  analytics). Redis observation keys expire independently of admission/budgets.
  Body-admission defaults remain eight slots and 512 MiB per process.
- Follow the [1.0 upgrade guide](https://sarattha.github.io/relayna-gateway/deployment/#upgrade-to-100),
  [console tour](https://sarattha.github.io/relayna-gateway/v1.0.0/), and [monitoring guide](https://sarattha.github.io/relayna-gateway/operations/gateway-monitoring/).

### Release validation

- Native ARM64 [v1.0.0 validation](https://sarattha.github.io/relayna-gateway/benchmarks/v1.0.0/)
  completed 179 resource trials across all six body sizes, a matched observer
  latency comparison and a continuous 600-second local protocol check. The
  full verification stack passed with 479 Nextest tests. Final-head CI and
  required GitHub approval gate merge and release; CI requires ten continuous
  minutes of mixed-protocol observation. Extended 24-hour soaks are optional
  manual runs. Versioned evidence records finite bounds and retained failures.

## 0.1.49 - 2026-10-22

### Benchmarks

- Record the initial [per-version benchmark results](docs/benchmarks/v0.1.49.md):
  six native amd64 JSON sizes, 217 primary trials, resource edges, memory,
  latency and failure evidence. Results describe this exact released runtime;
  observed edges require production headroom.

### Fixed

- Require patched Node.js 24.22.1+ on 24.x or 26.12.1+ on 26.x for build/test
  tooling, including Node launched by Rust integration tests. Enforce npm
  engine requirements and pin local helper, test-harness, and benchmark images
  to Node.js 22.23.4 to address CVE-2026-111497.

### Verified

- Reject vulnerable Node versions during npm installation; build the Admin UI,
  run frontend/OIDC regressions, and start both helper containers on patched
  runtimes. All 437 workspace tests and 437 Nextest tests pass with real
  PostgreSQL and Redis; Nextest skips none.

### Compatibility

- Development builds and tests require patched 24.x or 26.x Node.js. Rebuild
  and recreate existing Node helper containers. The production gateway remains
  a Rust binary with embedded UI assets; no database migration or Redis/API
  format change is required. See [upgrade guidance](docs/deployment.md#upgrade-to-0149).

## 0.1.48 - 2026-10-21

### Fixed

- Preserve custom LiteLLM credential headers on caller-owned WebSocket upgrades
  while also supplying Bearer Authorization with the same caller key for LiteLLM's
  initial socket authentication. Retain HTTP/service credential behavior and
  LiteLLM model restrictions; no configuration or migration is required.

### Verified

- Real LiteLLM 1.100.1 and pinned 1.106.0 each pass 16 custom-header checks,
  including actual native WebSocket frames, two-turn Responses sessions,
  spoofed credentials and denied-model query/first-frame controls. All 437
  workspace tests pass with real PostgreSQL and Redis; Nextest skips none.

### Compatibility

- Additive upstream Authorization only for caller-owned LiteLLM WebSocket
  handshakes. Preserve custom raw/bearer values, HTTP/service credentials,
  caller-only admission and model restrictions. No migration or new settings.
  Upgrade all replicas; rollback restores the old handshake behavior. See
  [upgrade guidance](docs/deployment.md#upgrade-to-0148).

## 0.1.47 - 2026-10-21

### Changed

- Release buffered request admission when the last forwarded buffer reference
  is consumed, retaining bounds for queued writes and enforcing rewritten-body
  capacity before budget reservation.
- Pin the Debian container's glibc mmap threshold to 128 KiB so freed large
  allocations can return to the operating system under concurrent traffic.
- Add a repeatable two-pod, 5 MiB JSON benchmark with per-pod memory, timing,
  throughput, rejection, and before/after evidence at five admission limits.

### Verified

- Repeat all improved controlled and burst conditions on native Linux amd64
  after rebasing onto current main. All 2,700 controlled requests succeeded
  at limits 8/16/24/32/64 with 62.0–63.3 MiB peak RSS per pod and approximately
  12.05-second p95 including a 12-second mock delay. The separate 64 RPS burst
  had no OOMs or transport failures; 64 slots completed 320/320 requests at
  314.5 MiB peak RSS per pod. Lower limits returned valid overload responses.
- Keep native amd64 confirmation separate from the original ARM64 before/after
  experiment. Preserve raw data, architecture/image provenance, and reproduction
  commands; these finite workloads do not establish maximum sustained RPS.

### Fixed

- Patch Rustls WebPKI and trusted root data while preserving SQLx's compatible
  root bridge. Isolate the WebSocket E2E idle-timeout check from unrelated
  assertions so CI timing does not cause spurious failures.

### Compatibility

- No new PostgreSQL migration, Redis format, or public response shape. Defaults
  remain eight body slots and 512 MiB serialized bytes. Native glibc deployments
  should set `MALLOC_MMAP_THRESHOLD_=131072` before startup to match the Debian
  image; other allocators may ignore it. See [upgrade guidance](docs/deployment.md#upgrade-to-0147)
  and [native amd64 measurements](https://github.com/sarattha/relayna-gateway/blob/8903a62191d461f12c53d10108b1c880452945eb/internal/test-reports/body-admission-5mib/amd64/README.md).

## 0.1.46 - 2026-10-20

### Added

- Opt-in WebSockets alongside HTTP for registered services and caller-owned
  LiteLLM passthrough, including Realtime and canonical direct Responses routes.
- Admin controls for connection, frame/message, idle and session limits, with
  bidirectional transport diagnostics and preserved upstream subprotocols.
- Regression coverage for credentials, policy, limits, streaming, cancellation
  and HTTP coexistence. Live interoperability checks pass against the official
  LiteLLM v1.106.0 image with local provider fixtures.

### Compatibility

- HTTP-only defaults and existing Accessa bindings remain unchanged. LiteLLM owns
  caller-key session policy, usage and spend. Relayna-governed LiteLLM WebSocket
  sessions remain deferred; service sockets record metadata-only usage without
  token or HTTP pricing charges.
- No new PostgreSQL migration or Redis format. Upgrade every replica before
  enabling `access.websocket`. Before rollback, drain sockets and remove the
  field from saved service/route access objects using the new binary; `null`
  still contains the unknown field. See
  [WebSocket transport](docs/websocket-transport.md) and
  [deployment](docs/deployment.md#upgrade-to-0146).

## 0.1.45 - 2026-10-15

### Added

- Opt-in Accessa forwarding of the Gateway-verified user JWT under an adjustable
  header, defaulting to `x-access-token`, with create/edit Admin UI controls (#133).
- Regression tests for HTTP PUT, WebSocket handshakes, Broker token verification,
  spoofing, invalid/Apigee identities, header collisions, response reflection,
  diagnostics/session leakage, provisioning and UI save/readback/conversion.

### Fixed

- Include PUT, PATCH and DELETE in new Accessa app/channel presets and bootstrap
  registrations; reused registrations fail clearly when required methods are
  missing and require an explicit operator update (#134).
- Reject changes to the Relayna key header that collide with saved forwarding
  destinations, including disabled configurations. Reveal Accessa controls
  immediately when converting an existing service in the editor.
- Patch Rustls to 0.23.46 and Quinn Proto to 0.11.18. Document the dated,
  maintenance-only unsafe-libyaml exception inherited through Pingora.
- Align the Admin UI version display with release metadata.

### Compatibility

- No new PostgreSQL migration or Redis format. Token forwarding remains off
  unless explicitly enabled; service Authorization and trusted identity headers
  retain their existing contracts. Only verified JWT identities can forward.
- Upgrade every replica before saving the new strict access field. Drain affected
  routes and remove the field with the new binary before rolling back; disabled
  configuration still contains the field. See
  [Accessa](docs/accessa-channels.md#verified-user-token-forwarding) and
  [deployment](docs/deployment.md#upgrade-to-0145).

## 0.1.44 - 2026-10-11

### Fixed

- Restore complete-body model, streaming/tool, token-rate and budget admission
  before Relayna-authenticated canonical direct forwarding (#132).
- Enforce positive provider-recognized output maxima before generation, including
  streaming, chat multiplicity, batch totals and model-specific caps. Reject
  conflicting/duplicate maxima and unsafe provider extensions; nested model
  overrides cannot change the model after its policy has been selected.
- Deny Relayna-key Anthropic batch listing, retrieval, results and cancellation
  through shared or mapped upstream credentials. Preserve governed creation and
  caller-owned LiteLLM delegation.
- Record supported passthrough service cost fields beyond the response prefix
  with bounded incremental JSON observation and identity encoding, preserving
  chunk delivery and durable budget reconciliation.
- Reuse effective policy per distinct batch model and validate aggregate limits
  once, avoiding quadratic full-body parsing during batch admission.
- Preserve standard Responses `max_tool_calls` and `top_logprobs` under output
  caps while retaining the required generation maximum.

### Added

- Regression coverage for direct/managed admission, explicit streaming maxima,
  mixed-model batch caps, nested model overrides, encoded batch paths, a
  3,000-entry batch and large streamed service-cost accounting.

### Compatibility

- No new database migration, Redis format or credential format. Canonical direct
  mode retains status-only usage and no guardrail rewriting. New denials use
  `403 policy_denied`; token-rate and budget denials retain their existing codes.
- Upgrade every replica and review capped client payloads and batch lifecycle
  callers. Older binaries reopen these gaps. See
  [deployment](docs/deployment.md#upgrade-to-0144) and
  [LiteLLM admission](docs/litellm-passthrough.md#output-token-admission).

## 0.1.43 - 2026-10-08

### Fixed

- Require per-event pricing-rule selector fingerprints for historical body and
  endpoint recalculation, preventing earlier new-request-only selector changes
  from corrupting old reporting costs (#127). Legacy/unproven rule records stay
  unchanged; original budget charges remain preserved. Eligible endpoint edits
  refresh selector proof even when the reporting charge stays the same.
- Limit service default, body-rule and endpoint amounts to eight decimal places
  and below USD 1 trillion, matching the usage ledger. USD 0.00000001 remains
  valid; positive sub-ledger charges are rejected in API saves and Admin UI
  controls instead of disappearing in reporting and budget recovery (#128).
  Preserve accepted decimal values across JSON reloads and numeric ledger writes.
  Reject submitted decimal values that would round during numeric conversion,
  including large fractional amounts, before API or Admin UI saves.
- Validate Foundry providers using the existing service-edit transaction,
  avoiding connection-pool exhaustion and supporting one-connection pools (#129).

### Compatibility

- Additive `20261008000100_usage_pricing_fingerprint.sql` migration adds a
  nullable selector-proof column without backfilling historical rows. Upgrade
  every replica before historical saves and keep the column on rollback.
  Public usage responses, credentials and Redis formats are unchanged.
- Named-rule usage without proof counts as unchanged. New validation rejects
  service amounts outside durable precision; review older configurations before
  saving edits. See [pricing](docs/openapi-service-pricing.md#price-precision)
  and [deployment](docs/deployment.md#upgrade-to-0143).

## 0.1.42 - 2026-10-08

### Added

- Choose new requests only (default) or historical reporting-cost recalculation
  when editing ordinary, Studio-imported and Foundry service pricing, with
  confirmation, changed/unchanged counts and a `services:reprice` audit event.
- Recalculate safely attributed service defaults, endpoint prices and retained
  named body rules in one transaction. Update Usage reports, owner dashboards,
  exports and correlated persisted Traffic snapshots while retaining original
  budget charges, including after Redis recovery.

### Fixed

- Accept nonnegative prices below USD 0.001 throughout service defaults, body
  rules, OpenAPI endpoint prices and shared Foundry edits. Policy monetary limits
  and Usage filters accept the same precision; tiny positive costs stay visible.
- Pin local and CI/release verification to Rust 1.98.0, avoiding a new Clippy
  false positive on `async-trait` generated code without disabling lint checks.

### Compatibility

- Additive `reprice_existing_usage` PATCH option defaults to false. Historical
  saves return an optional `historical_usage_repricing` summary; existing clients
  retain new-request-only behavior.
- Startup applies `20261007000100_historical_service_pricing.sql` without a
  backfill. Index creation takes a write lock; plan a maintenance window for
  large usage tables. Upgrade all budget readers before opting in and preserve
  the original-charge column during rollback. Older readers cannot safely be
  restored after repricing unless report costs are first restored to original
  charges. Redis accounting formats and counters are unchanged from 0.1.41.
- Upstream, Accessa, unnamed/ambiguous and unresolved rule charges stay unchanged;
  request bodies are not replayed. Requests recorded after the transaction
  snapshot retain their resolved price. Live Traffic caches may retain original
  snapshots. See [historical pricing](docs/openapi-service-pricing.md#changing-prices-for-recorded-requests)
  and [deployment](docs/deployment.md#upgrade-to-0142).

## 0.1.41 - 2026-09-30

### Fixed

- Enforce complete request and model policy before forwarding governed bodies, including nested batches, registered-service pricing, model rate limits, and retry admission.
- Admit projected daily/monthly spend atomically, preserve outstanding reservations during reconciliation, and finalize private request reservations once.
- Require secure LiteLLM operator cookies, coordinate and throttle JWT signing-key refreshes, bound UI response collection, and propagate guardrail-policy storage failures.
- Add live proxy, Redis/PostgreSQL, key-rotation, response-streaming and legitimate-request regression coverage.

### Compatibility

- Drain old gateway replicas and in-flight requests before upgrading the Redis accounting writer; do not mix writer versions. After Redis state loss or rollback, use drained recovery and restart all replicas. See [budget operation and recovery](docs/operations.md#budgets-and-rate-limits).
- Operator UI cookies require HTTPS. JWT refreshes have a 30-second minimum interval. Oversized UI resources stream unchanged; public error shapes and caller correlation IDs remain stable.

## 0.1.40 - 2026-09-29

### Added

- Explicit `litellm_bearer` wildcard API authentication forwards caller-owned LiteLLM keys without a Relayna key or stored-credential fallback, independently of dashboard exposure (#123).
- Persisted `blocked_paths` with deny precedence across wildcard/trusted-ingress passthrough and canonical direct LiteLLM routes; ambiguous path forms fail closed.
- Admin UI authentication and deny controls, documented profile/Entra conflicts, rollout/rollback guidance, and real proxy regression tests for credential isolation, local denies and hot settings reload.

### Compatibility

- Additive migration defaults to existing `gateway` authentication and no explicit denies. Upgrade every replica before opting in; old binaries cannot enforce the new settings.
- Caller mode rejects mandatory Gateway identity conflicts with `503 litellm_authentication_conflict`; disabled/denied paths return `403 policy_denied`. The authenticated operator UI proxy retains its existing contract.

## Unreleased

### Added

- Add a source-controlled body-admission benchmark CLI for native amd64 and
  arm64, including Apple Silicon. Run fixed slot sweeps or adaptive resource
  searches for 5–100 MiB JSON against two pods, each with 2 CPUs / 1 GiB and
  a 512 MiB body budget. Completed, failed and interrupted runs retain
  interactive HTML, JSON and CSV reports with memory, timing and failure
  evidence. See the [benchmark guide](benches/body-admission/README.md).
- Require a full benchmark run and versioned results documentation for every
  version bump starting with v0.1.49; publish the initial
  [release benchmark history](docs/benchmarks/index.md).

## 0.1.39 - 2026-09-20

### Added

- One Create provider flow for LiteLLM, Internal service and Azure Foundry, with
  provider-specific fields and shared Azure identity controls.

- Azure Foundry connection verification with fresh workload/managed/client-secret
  token acquisition, a read-only project probe, actionable staged diagnostics and
  per-instance results in Providers. Checks also work for disabled connections.

- Azure Foundry connections with renewable client-secret, AKS workload and Azure VM
  managed identities; governed registered-agent and project Responses passthrough
  services, JSON/SSE forwarding, mock end-to-end tests and an illustrated setup guide.

- Admin UI 4.0: React/TypeScript/Vite shell and identity/key dialogs, shared
  Tailwind/Radix component foundation, consistent compact styling across all
  Admin/Owner pages, and the existing Rust-embedded static-asset deployment.
- Route-local authentication profiles with explicit virtual-key assignments,
  separate Entra and key-only policies, revision-checked edits, and Traffic/Usage
  snapshots. Opted-in routes require an assigned Relayna key in every forwarding
  mode; Accessa revalidates its Entra profile on each turn.
- Optional virtual-key names (aliases), searchable alongside prefix, UUID,
  project and service in an isolated key-selection popup with Apply/Cancel.
- Optional UI-generated profile IDs, dynamic Entra fields, accessible tooltips,
  actionable validation errors and reversible draft profile removal.
- Automatic five-second refresh of persisted gateway Entra settings across
  replicas, with immediate local application and last-valid state on failures.
- Illustrated profile setup and maintenance guide for both authentication types,
  credential headers, forwarding modes, key assignment and error recovery.

### Fixed

- Use database-incremented provider revisions for Foundry token caching, avoiding
  repeated Azure exchanges when overlapping edits move timestamps backward.

- Reject Foundry service route patterns without `/*` on create and update, so
  saved routes can match the Responses endpoint.
- Coalesce concurrent Azure token refreshes per connection, preventing duplicate
  acquisitions during startup and expiry without blocking other connections.

- Honor explicit `foundry: null` service patches, allowing conversion to a normal
  upstream without deleting the service or its authentication assignments.

- Reserve Foundry tokens per minute once per request using the full rewritten
  body, avoiding duplicate header-stage charges and premature quota denials.
  Responses token estimates also reserve the requested `max_output_tokens`.

- Reject key project changes that would invalidate saved service-profile bindings,
  including direct database writes; explain how to remove assignments first.
- Serialize provider edits so overlapping renames cannot restore stale identity
  settings after a credential change.
- Discard unused Foundry client secrets when creating workload or managed identity
  connections, and clear stored secrets when switching to those identities.
  Returning to client-secret authentication requires a new credential.
- Keep valid Foundry token-cache reads independent of slow refreshes for other
  connections, and prevent old refreshes from replacing newer revisions.

- Simplify per-key route assignments with searchable profile routes, collapsed
  existing-settings routes, contextual authentication guidance, per-route save
  and error feedback, and confirmation before discarding unsaved selections.

- Applied Traffic filters are normalized; project/key selections stay consistent,
  stale live reads cannot replace saved history, and filter changes reset paging.
- Clear empty key searches and searches after adding a key; preserve selected
  keys and exclude assignments already used by another profile on the route.
- Distinguish Route authentication mode from Profile authentication. Explain
  saved-mode and removal restrictions, identify invalid fields and conflicting
  keys, and scroll errors into view after rendering.
- Align status codes and route configuration actions; prevent clipped focus
  highlights and keep dialog actions visible at desktop and mobile widths.

### Upgrade notes

- Startup adds Foundry provider/service configuration and a foreign key that
  prevents deleting connections still used by services. Upgrade all replicas
  before registering Foundry services; see the illustrated Foundry guide.
- Startup applies additive key-name storage and authentication-profile revision
  guards. Existing routes retain their prior authentication until opted in.
- Upgrade every replica to 0.1.39 before saving profiles. 0.1.37 cannot read the
  new profile configuration; profile-enabled routes cannot return to legacy
  mode through the editor or old writers. Keep database guards during rollback.
- Saved profile edits apply on each new request's policy read. Gateway-wide
  Entra settings propagate on the next successful refresh (normally within five
  seconds); startup environment/OIDC deployment changes still need a rollout.
- See the [profile guide](docs/operations/authentication-profiles.md) and
  [deployment notes](docs/deployment.md) before enabling profiles.

## 0.1.37 - 2026-09-17

### Added

- Accessa app/channel HTTP and WebSocket registration, preserving public paths
  and opening the channel adapter connection through the registered `/run` route.
  BFF, adapter, Router and agent integration includes fresh per-turn admission,
  bounded frames, connection limits, expiry, cancellation and reconnect replay.
- Per-service and per-route Entra requirements for audience, scopes, roles and
  groups, including canonical OpenAI/Anthropic passthrough and separate LiteLLM
  UI policy. Endpoints can inherit gateway settings or explicitly omit Entra;
  Accessa requires endpoint identity and an explicitly bound service key.
- Service creation presets, HTTP/WS protocol labels and endpoint identity editors.
- Traffic and Usage investigations show WebSocket duration, directional bytes,
  average transfer rates, activity, frame counts, close cause and timeout estimates.
  Bounded verified Entra claims appear beside the endpoint policy requirements;
  raw tokens and frame payloads are never retained.

### Fixed

- Strip caller-supplied admission context from every upstream route before
  inserting gateway-issued Accessa credentials. Endpoint JWT verification honors
  the configured clock skew without relaxing scope or role requirements.
- Align route configuration and identity actions; make drawer action bars opaque
  and consistently spaced across service and provider forms.
- Stabilize database timestamp assertions, OIDC expiry fixtures and isolated
  budget test scopes. CI runs integration tests against PostgreSQL and Redis.
- Update vulnerable Rustls/webpki and event-listener dependencies.

### Upgrade notes

- Startup applies additive endpoint-access and route-identity migrations. Existing
  registrations retain legacy HTTP rewriting and inherited authentication until
  explicitly configured. Diagnostic JSON fields remain optional for old records.
- Deploy adapter/Router admission support before enabling Accessa channels.
  Router owns durable turns, deduplication and replay; gateway owns admission.
- WebSocket byte counts exclude handshake/TLS overhead. Idle countdowns are
  estimates, and session expiry is checked on frame activity. Usage stores final
  session measurements; Traffic provides live samples.
- See [Accessa channels](docs/accessa-channels.md) for registration, rollout,
  per-turn authorization and monitoring details.

## 0.1.36 - 2026-09-10

### Fixed

- Route `POST /embeddings` through the canonical `/v1/embeddings` LiteLLM
  operation when no registered service matches, avoiding the previous
  `missing_service` error. Both paths share routing mode, policy, limits, and
  usage identity while preserving the requested path upstream.
- Preserve the legacy policy identity and precedence of explicitly registered
  `/embeddings` services, keeping linked service keys authorized.

### Compatibility

- Alias requests require canonical `/v1/embeddings` permission in every applicable
  restrictive policy layer. Existing service policies remain readable, and no
  database migration is introduced. Managed and direct LiteLLM modes have live
  proxy regression coverage for both paths and registered-service precedence.

## 0.1.35 - 2026-09-09

### Added

- LiteLLM-reported spend for mapped Relayna keys in Virtual keys and key-filtered
  Usage & cost, with retrieval time, mapping scope and explicit shared/resettable
  counter semantics. Reads use hashed key identifiers, configured authentication,
  bounded response size/time and sanitized output; estimates and budgets stay separate.
- Regression coverage for spend, slow analytics, dialog behavior, portal storage
  failures, scoped project access and malformed OIDC inputs. Complete all-features
  Rust workspace line coverage exceeds 95%.

### Fixed

- Show-once credentials close only through explicit Close, preventing accidental
  dismissal by backdrop clicks or Escape.
- Overview loads only its required usage aggregates in parallel, allows bounded
  30-second analytics reads and preserves independent stale/unavailable states.
  Rolling charts include both partially filled boundary buckets.

## 0.1.34 - 2026-09-09

### Added

- Opt-in `unverified_bearer_enabled` auth setting and
  `GATEWAY_UNVERIFIED_BEARER_ENABLED` environment fallback. Gateway-managed
  requests require both a nonempty bearer and the configured Relayna key header
  while Entra verification is paused. Only the Relayna virtual key is authenticated;
  bearer claims never establish identity or authorization.
- Admin Settings control and active-mode warning, with saved Entra configuration
  retained for restoration. Trusted Apigee headers cannot be combined with this
  mode. Existing native and direct LiteLLM authentication defaults are unchanged.
- Additive false-default auth-settings migration, operator setup/restore guidance,
  and regressions for JWT verification restoration, credential stripping/mapping,
  key rejection, provider policy, persistence and UI saves.

### Fixed

- Synchronize live proxy test startup with its listener and serialize shared
  singleton auth settings across integration tests to avoid nextest fixture races.

## 0.1.33 - 2026-09-06

### Added

- Shared Usage and Traffic request investigation with safe diagnostic snapshots,
  exact internal request correlation, and per-attempt DNS, TCP, TLS, response
  headers, first body byte and first content token timings.
- Persistent field labels and explanations, including blank/zero semantics,
  plus accessible help tooltips that support keyboard, hover, click and Escape.
- Recorded routing mode in request diagnostics and terminal logs. Usage, Traffic
  and investigation explicitly identify LiteLLM passthrough and gateway metering.

### Fixed

- Enable Pingora's verified Rustls upstream HTTPS backend and resolve retry
  decisions on connection/proxy failures.
- Keep sidebar session controls at the viewport bottom, space adjacent controls
  and align table headings and filter actions.
- Allow Traffic failure filters and Usage breakdown selections to be cleared
  by clicking the selected button again; preserve unrelated filters and the
  all-breakdowns choice on refresh.
- Install frontend dependencies in CI, verify rebuilt static assets, and run
  the complete frontend test suite on clean runners.

### Changed

- Workspace, portal indicators and deployment examples target `0.1.33`.
- New diagnostic fields are additive and older records remain readable. Exact
  Traffic ID lookup can retrieve records outside the default history window.
  Existing routes, database schemas and Admin UI asset URLs remain unchanged;
  no migration is required.

## 0.1.32 - 2026-09-05

### Added

- Admin UI 3.0 with grouped navigation, project scope, contextual creation and
  editing drawers, usage breakdown tabs and request investigation drawers.
- Regression coverage for request-body timeouts, canceled navigation, scope
  changes, key expiration, reliability signals and identity deletion.

### Fixed

- Readiness failures no longer erase independently available monitoring data;
  failed sources show unavailable or timestamped stale results with retry.
- Expired keys no longer count as active, and reliability selects the strongest
  sampled error, timeout or fallback signal separately from current availability.
- Obsolete requests cannot replace newer views. Canceled navigation preserves
  workspace, drafts and scope; project changes clear incompatible key filters.
- Service-name validation and service/project identity deletion after confirmation.

### Changed

- Workspace, Admin UI indicators and deployment examples target `0.1.32`.
- Existing admin/owner APIs, authorization, database schemas, usage formats and
  `/admin-ui` asset paths are preserved. This release requires no migration.

## 0.1.31 - 2026-09-03

### Added

- Admin UI Monitor → Traffic with authenticated live updates, pause/resume,
  filters, failure reason counts, request/attempt timelines, and saved history.
- Bounded metadata diagnostics from request arrival, including anonymous and
  unresolved-route failures, per-process identity, replay gaps and disconnections.
- Additive request history storage and usage failure stage/code/source, outcome,
  upstream status and instance attribution.

### Fixed

- Early proxy failures no longer disappear from diagnostics when no route or
  virtual key is available.
- Failed or timed-out usage, debug-bundle and diagnostic writes emit structured
  errors and appear in live recording status. Failure logs precede database writes.
- Interrupted streams remain failures even when HTTP 200 was already delivered.
- Body-processing rejections finish promptly and close non-reusable HTTP/1
  connections before the client sends its next request.
- Gateway errors include request-ID headers and generic proxy failures use a
  correlated JSON envelope; upstream bodies remain passthrough.

### Changed

- Release metadata and deployment examples target `0.1.31`.
- Live diagnostics are instance-scoped and bounded; database history spans
  instances and uses operator-managed retention. No credentials or bodies are
  captured by the monitor.

## 0.1.30 - 2026-08-28

### Added

- Added governed LiteLLM reranking for `POST /rerank`, `POST /v1/rerank`, and
  `POST /v2/rerank`. All aliases share the canonical `/v1/rerank` policy and
  operator route setting while preserving the requested path upstream.
- Added exact export-only start and end timestamps to the Admin UI Usage view.
- Added bounded **All rows** CSV and JSON downloads that retrieve matching
  usage events in ordered 10,000-row API batches without raising the released
  server-side maximum.

### Changed

- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.30` and `v0.1.30`.
- Usage exports now use a total PostgreSQL order of creation time, request ID,
  and internal unique usage-event ID so repeated offset batches cannot omit or
  duplicate tied rows.
- All-row export mode requires a bounded time window and is download-only;
  Preview, Copy URL, and Copy curl remain single-request operations.

### Fixed

- Entra-authenticated Admin UI sessions now send their session CSRF token on
  usage export requests, while break-glass sessions continue to send the
  operator bearer token.
- Export-specific timestamps are validated before inherited Usage timestamps,
  so a valid export override is independent of stale or invalid custom Usage
  fields.
- Usage export controls now use a responsive desktop and narrow-screen layout,
  and incompatible controls are disabled when All rows is selected.

### Security

- Client and provider credential handling is unchanged for rerank aliases;
  governed requests retain policy, rate-limit, budget, guardrail, credential
  stripping/injection, and usage-accounting boundaries.
- Each all-row export request remains capped at 10,000 rows, and the browser
  requires an explicit bounded start and end time before issuing repeated
  requests.

## 0.1.29 - 2026-08-26

### Added

- Added the opt-in `ENTRA_AUTH_DEBUG` structured incident trail for direct
  request-plane Entra JWTs, trusted Apigee identity, browser portal OIDC,
  service/project owner managed identities, and portal cookie sessions.
- Added precise discovery, JWKS, key selection, signature, issuer, tenant,
  audience, timestamp, scope, role, group, binding, session-persistence,
  cookie-emission, browser-return, membership, CSRF, logout, and Relayna-key
  phase/reason diagnostics correlated by Gateway request ID.
- Added a full operator runbook with event schemas, all emitted evidence,
  Docker and Kubernetes procedures, cookie-failure interpretation, sensitive
  data boundaries, retention guidance, and local request examples.

### Changed

- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.29` and `v0.1.29`.
- Local Compose accepts explicit debug, direct request-plane Entra, and trusted
  Apigee overrides so all authorization surfaces can be exercised against the
  development issuer.
- Clarified the Entra/DevOps handoff checklist so every bootstrap administrator
  must match both the verified email and immutable object-ID allowlists before
  those temporary values are removed.

### Fixed

- Portal session and CSRF cookie headers are now constructed atomically and
  fail closed instead of silently creating a durable server session with
  missing or partially emitted browser credentials.
- Portal diagnostics now distinguish database-session creation, header
  construction, header emission, browser return, session resolution, stale or
  mixed cookies, and CSRF failures.

### Security

- Debug mode defaults off and is enabled only by the process environment. Its
  dedicated warning-level target works independently of ordinary `LOG_LEVEL`
  filtering, while startup logs warn that decoded claims can contain personal
  data.
- Compact access/ID tokens and client assertions, signature bytes, OAuth codes,
  state, nonce values, PKCE material, cookie/CSRF values and hashes, private
  keys, trusted Apigee headers/signatures, raw Relayna keys, credentials,
  prompts, and bodies are never logged. OAuth transaction claim values are
  redacted, and Entra provider errors use an explicit safe-field allowlist.
- Authorization-debug detail payloads are bounded to 64 KiB, public error
  responses remain stable, and no diagnostic field is added to Prometheus
  labels or browser-visible session responses.

## 0.1.28 - 2026-08-18

### Added

- Added exact Owner and Viewer project memberships for Entra-authenticated
  portal users, with read-only project cards, dashboards, request logs,
  sanitized request details, endpoint views, and usage exports.
- Added exact project bindings for managed identities. Project monitoring
  reuses the existing `gateway.monitor.read` Entra application role and still
  requires a matching enabled Relayna binding.
- Added `/owner/v1/projects/{project_id}/*` APIs and administrator controls for
  human project assignments and project-monitoring workloads.
- Added regression coverage for server-enforced project scoping, cross-project
  request concealment, durable PostgreSQL access state, and the shared-role
  Entra workload flow.
- Added an isolated local Compose inspection stack with Entra-shaped test
  personas, a mock upstream, and idempotent project-owner usage fixtures.

### Changed

- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.28` and `v0.1.28`.
- Renamed the portal's Service owner workspace label to Owner because the same
  read-only workspace now supports service and project ownership.

### Security

- Project owner queries overwrite caller-supplied `project_id` filters with the
  authorized route project before reading usage. Request IDs from other
  projects use the same not-found response as missing IDs.
- Debug bundles now retain project attribution and are included in project
  request details only when that attribution exactly matches the authorized
  project. Legacy or otherwise unattributed bundles remain operator-only.
- Guardrail block and action counts now join usage on request, virtual key, and
  project attribution so a reused client request ID cannot cross project
  boundaries in dashboards, event rows, or exports.
- Project visibility follows the usage event's persisted `project_id`, not
  service links, so a service shared by multiple projects cannot expose another
  project's traffic.

## 0.1.27 - 2026-08-18

### Added

- Added an additive project, virtual-key, and service usage breakdown to the
  admin usage dashboard so operators can identify which services each project
  consumes through each safe virtual-key prefix.
- Added a compact expandable Project → Virtual key → Service hierarchy that
  honors the existing usage filters, sort order, and top-result limit.
- Added backend aggregation, filter, and Admin UI regression coverage for the
  new hierarchy.

### Changed

- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.27` and `v0.1.27`.

### Security

- The hierarchy resolves virtual-key IDs to stored prefixes only and never
  renders raw virtual-key material. Existing `usage:read` authorization remains
  required, and the change adds no new route or persisted data shape.
- Updated the transitive `h2` dependency to `0.4.16` to address
  `RUSTSEC-2026-0258` (unbounded empty DATA frames).

## 0.1.26 - 2026-08-09

### Added

- Added a shared Entra application contract with separate `gateway.invoke` and
  `gateway.monitor.read` application roles for least-privilege request-plane
  and service-monitoring managed identities.
- Added development OIDC coverage for two distinct workload identities that
  request the same API resource and receive only their assigned role.

### Changed

- Portal OIDC, direct Entra front-door authorization, and owner monitoring now
  use one confidential Web/API application ID through
  `ENTRA_APPLICATION_ID`, following Arcweft's single-registration pattern.
- Replaced `ENTRA_AUDIENCE`, `PORTAL_OIDC_CLIENT_ID`, and
  `OWNER_ENTRA_AUDIENCE`; operators must merge the former Web and API
  configuration before upgrading and request workload tokens for
  `api://<application-id>/.default`.
- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.26` and `v0.1.26`.

### Security

- Entra v2 access tokens remain subject to exact tenant, issuer, signature,
  timestamp, and application-ID audience validation. The invoke identity still
  requires Relayna virtual-key policy, while monitoring identities still
  require an enabled exact service binding.
- Portal client authentication remains certificate-backed PS256
  `private_key_jwt`; no client secret or delegated product scope is introduced
  by the shared registration.

## 0.1.25 - 2026-08-09

### Added

- Added a responsive service-owner incident chart that plots error rate and P95
  latency while marking validated `X-Relayna-Service-Version` transitions at
  the time Gateway first observes them.
- Added All, Success, and Failure request outcomes; exact status-code filters;
  6-hour, 24-hour, and 7-day ranges; and offset pagination to the service-owner
  request log.
- Added an exact-service request-details API and accessible details drawer that
  return sanitized usage metadata with an optional matching redacted debug
  bundle.

### Changed

- Usage events now persist an optional bounded service version, and usage
  summaries and time-series buckets include P95 latency.
- Service-owner request actions now say **View details** and remain useful when
  demo or historical usage rows do not have a debug bundle.
- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.25` and `v0.1.25`.

### Fixed

- Fixed the service-owner dashboard's missing incident visualization and
  failure-only request list.
- Fixed reversed request status badges so `success` and `failure` are visible
  labels while `good` and `bad` remain visual tones only.
- Fixed owner request actions that were rendered without click handlers and
  incorrectly depended on the administrator-only debug route.

### Security

- Owner request details require exact service membership, return identical 404
  responses for absent and cross-service request IDs, and exclude request
  bodies, prompts, credentials, raw headers, and unredacted provider errors.
- Invalid or oversized service-version headers are ignored without failing or
  altering proxied responses, including streaming responses.

## 0.1.24 - 2026-08-09

### Added

- Added Microsoft Entra confidential-client OIDC sign-in for the browser portal
  with server-side sessions, pending-member approval, administrator roles, and
  exact Owner or Viewer assignments for registered services.
- Added service-owner views under `/admin-ui` and scoped
  `/owner/v1/services/{service_name}/*` APIs for dashboard aggregates, usage,
  sanitized request and error logs, endpoint breakdowns, and exports.
- Added administrator member management and managed-identity registration for
  workload monitoring. Workload tokens require the configured tenant,
  audience, application role, and an enabled exact service binding.
- Added a development-only OIDC issuer with pending, administrator, and
  service-owner personas for repeatable local authentication testing.
- Added an operations guide for Entra portal rollout, first-administrator
  bootstrap, managed identities, and the development issuer.
- Added a DevOps handoff that inventories the two Entra applications, the
  `gateway.monitor.read` application role, managed-identity count and binding
  rules, issuer settings, raw Kubernetes inputs, and certificate lifecycle.

### Changed

- Existing operator tokens remain supported as emergency break-glass access,
  while normal human administration and service ownership can use Entra.
- The Admin UI now derives navigation and command-palette entries from the
  server-authorized principal, keeps all browser pages under `/admin-ui`, and
  uses Microsoft's official sign-in branding.
- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.24` and `v0.1.24`.
- Portal confidential-client authentication now uses certificate-backed PS256
  `private_key_jwt` assertions instead of a client secret, following Arcweft's
  short-lived assertion and `x5t#S256` pattern.

### Fixed

- Pending and blocked members can keep emergency operator access available or
  sign out and switch accounts without manually clearing cookies.
- Portal OIDC state is bound to the initiating browser, abandoned login
  transactions and expired portal sessions are pruned, and sign-out completes
  at the identity provider.
- Portal cookies are stripped at the proxy boundary before requests reach
  LiteLLM or registered upstream services.
- Service-owner command navigation is role-scoped, and the owner sidebar keeps
  compact normal-sized navigation items across desktop and mobile layouts.
- The production control Ingress now routes `/owner/v1`, and its NetworkPolicy
  admits only namespaces explicitly labeled for control-plane access.

### Security

- Entra tokens remain server-side; browsers receive opaque HttpOnly sessions,
  and cookie-authenticated mutations require a session-bound CSRF token.
- OIDC callbacks validate state, nonce, PKCE S256, issuer, tenant, audience,
  signature, not-before, and expiry before creating a Relayna session.
- Service visibility is enforced by server-side membership and managed-identity
  binding checks; client-supplied service filters cannot broaden access.
- First-admin ConfigMap bootstrap requires the configured tenant, immutable
  Entra object ID, and email; invalid or mismatched certificate/key material
  fails startup.

## 0.1.23 - 2026-08-06

### Added

- Added endpoint-level usage metadata for authenticated registered-service
  traffic: uppercase HTTP method, query-free upstream-relative concrete path,
  and the most-specific matching synced OpenAPI template.
- Added exact `method`, `endpoint`, and numeric `status_code` usage filters,
  endpoint filter discovery, `METHOD /path` endpoint breakdowns, and matching
  JSON/CSV export fields.
- Added Admin Usage controls and request tables for filtering and inspecting
  successful and failed service endpoints, including concrete fallback paths
  for operations outside the synced OpenAPI catalog.

### Changed

- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.23` and `v0.1.23`.
- Endpoint matching is independent of pricing, so free and unpriced OpenAPI
  operations remain observable.

### Fixed

- Numeric status-code filters now deserialize consistently when embedded in
  flattened filter-value discovery queries.
- The endpoint lookup index uses a bounded digest of the effective endpoint
  while queries retain full-value equality verification.

### Security

- Endpoint usage metadata excludes query strings, credentials, bodies, and
  prompt data. Prometheus metrics remain free of endpoint labels.
- The migration is additive and idempotent; historical usage rows remain
  readable with nullable endpoint metadata and are not heuristically backfilled.

## 0.1.22 - 2026-07-25

### Added

- Added process-wide admission control for requests and responses that retain
  complete bodies in memory. Operators can bound both simultaneous buffered
  work and aggregate serialized body bytes with
  `GATEWAY_MAX_BUFFERED_REQUESTS` and
  `GATEWAY_MAX_INFLIGHT_BUFFER_BYTES`.
- Added bounded Prometheus gauges and rejection counters for buffered body
  admission, plus a stable retryable `503 gateway_overloaded` response when
  process capacity is exhausted.
- Added a streaming-safe request path for registered non-JSON services whose
  pricing and effective pre-call guardrails do not require the complete body.

### Changed

- Managed JSON metadata is analyzed without repeatedly materializing ignored
  payload fields, and unchanged buffered request bodies are moved into Pingora
  without an additional full-body copy.
- Body-admission defaults allow eight simultaneously buffered requests and
  512 MiB (`536870912` bytes) of aggregate buffered request and response data.
- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.22` and `v0.1.22`.

### Fixed

- Response-side admission now occurs before downstream headers are committed,
  preserving the structured overload response instead of returning a truncated
  upstream success or generic proxy failure.
- Admission leases release request and byte reservations on completion,
  rejection, error, and request-context drop.

### Security

- Process-wide body limits reduce the risk that concurrent large managed
  requests exhaust pod memory while preserving route-level payload limits,
  credential stripping, policy enforcement, and usage accounting.
- Streaming-safe service uploads remain restricted to routes that require no
  body-dependent pricing or pre-call guardrail inspection.

## 0.1.21 - 2026-07-22

### Added

- Added authenticated OpenAPI 3.x endpoint discovery for registered services.
  Operators can preview and explicitly sync a relative `/openapi.json` source,
  review endpoint drift, and persist a durable method/path catalog without
  adding OpenAPI fetches to the proxy request path.
- Added per-endpoint service billing with `none`, `fixed`, and `passthrough`
  cost modes. Relayna runtime, status, event, DLQ, failed-task, execution, and
  health operations default to `none`, while operators can override every
  discovered operation.
- Added multipart request-body pricing selectors so non-file UTF-8 fields such
  as `engine=docint` can select an existing JSON Pointer pricing rule such as
  `/engine`, while uploaded files stay outside pricing metadata.
- Added a dedicated OpenAPI service pricing reference covering Admin UI and API
  workflows, cost precedence, budgets, drift, troubleshooting, and security.

### Changed

- Billable endpoint prices compose with existing service body selectors, so
  OCR `POST /ocr` can retain its service base price while `engine=docint`
  resolves to a fixed `$0.50` rule. An endpoint explicitly set to `none` skips
  unrelated body-selector budget ceilings.
- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.21` and `v0.1.21`.
- Workspace line coverage is enforced at 95% through dependency-backed Admin
  API, PostgreSQL, Redis, Pingora, startup, policy, and telemetry contracts.

### Fixed

- Multipart service requests no longer fall back to the default fixed price
  when a bounded non-file form field matches a configured pricing selector.
- Filtered guardrail execution queries now build valid PostgreSQL predicates
  for all supported filter combinations.

### Security

- OpenAPI discovery is limited to a relative path on the registered upstream
  origin, disables redirects, omits service credentials, accepts only bounded
  JSON documents, ignores external references, requires `services:update`, and
  audits successful syncs.
- Endpoint billing does not grant endpoint access; virtual-key service policy,
  registered allowed methods, rate limits, budgets, and credential stripping
  remain enforced independently.

## 0.1.20 - 2026-07-18

### Added

- Added inline registered-service timeout controls to the Admin UI Routes view.
  Routes and Services now edit the same persisted `timeout_ms` value with the
  existing `1..=600000` millisecond validation.
- Added structured HTTP 504 `upstream_timeout` JSON responses when a configured
  upstream timeout expires before response headers are committed.

### Changed

- Committed streams retain their original response status when a later
  upstream timeout terminates the stream, while debug bundles record
  `terminal_error=upstream_timeout` for diagnosis.
- Workspace crate versions, Admin UI release indicators, deployment examples,
  and release documentation now target `0.1.20` and `v0.1.20`.

### Fixed

- Terminal timeout failures now create exactly one usage event with status 504
  instead of allowing Pingora's repeated completion callback to insert a
  duplicate row.
- Structured Gateway proxy errors now explicitly return
  `Content-Type: application/json` with no-store caching semantics.

### Security

- Service credentials remain write-only and stripped before upstream calls;
  timeout debug evidence contains bounded operational metadata without raw
  request bodies, responses, virtual keys, or provider credentials.

## 0.1.19 - 2026-07-10

### Added

- Added a live Admin UI Overview that combines usage charts, gateway posture,
  provider-health attention signals, recent operations, and governed-change
  shortcuts from existing Admin APIs.
- Added hash-backed deep links, command navigation, responsive drawer
  navigation, and accessible modal focus, Escape, and restoration behavior.
- Added Chart.js and Tabler Icons Webfont to the embedded Vite bundle, including
  explicit immutable-cache responses for generated font assets.

### Changed

- Refreshed Admin UI 2.0 with the Aurora Teal palette, denser shared components,
  progressive disclosure for long forms, and clearer pending/action feedback.
- Workspace crate versions now share the `0.1.19` release version.
- Deployment examples and release documentation now target the `0.1.19`
  gateway image and `v0.1.19` release tag.

### Fixed

- Statusless provider-health rows with no failure signal no longer inflate the
  Overview risk count.
- Modal close operations now select the top matching dialog independently of
  later notification sections in the page.

### Security

- The redesign preserves operator-token authorization, write-only and
  show-once secret handling, destructive-action confirmation, and all existing
  Admin API contracts.

## 0.1.18 - 2026-07-05

### Added

- Added independent Admin UI pagination for Usage Recent requests, Timeseries,
  and Service timeseries sections so large usage logs stay scannable.
- Added dashboard time-series pagination query parameters and response metadata
  while preserving existing `timeseries` and `service_timeseries` response
  fields for existing dashboard consumers.

### Changed

- The Admin UI Usage filters now expose a shared rows-per-page control used by
  the three paged Usage sections, and applying filters resets each section to
  the first page.
- Workspace crate versions now share the `0.1.18` release version.
- Deployment examples and release documentation now target the `0.1.18`
  gateway image and `v0.1.18` release tag.

### Security

- Usage pagination does not change virtual-key authentication, operator-token
  authorization, provider credential handling, or usage export permissions.

## 0.1.17 - 2026-07-05

### Added

- Added a structured Admin UI pricing-rule editor for service registrations so
  operators can add and remove rules without hand-editing JSON.
- Added operator-facing pricing-rule guidance and examples that clarify
  `json_pointer` values use JSON Pointer selectors such as `/model` and
  `/payload/page_count`; request bodies still use normal key names.

### Changed

- The Admin UI Services page now stacks Create service and Edit service panels
  vertically and wraps pricing-rule controls inside the service form to avoid
  horizontal overflow.
- Workspace crate versions now share the `0.1.17` release version.
- Deployment examples and release documentation now target the `0.1.17`
  gateway image and `v0.1.17` release tag.

### Security

- Service credentials remain write-only while pricing-rule edits continue to use
  the existing service registration payload contract.

## 0.1.16 - 2026-07-04

### Added

- Added configurable timeout, request payload size, and response payload size
  limits for canonical OpenAI-compatible and Anthropic-compatible direct
  LiteLLM passthrough routes.
- Added matching wildcard LiteLLM passthrough limits so operators can raise the
  route-level 1 MiB default for long-context Codex and model harness traffic
  without changing virtual-key policy.
- Added Admin UI controls and Admin API route config endpoints for editing
  passthrough route mode and payload limits in one flow.

### Changed

- Route-level response byte limits are now enforced while response chunks pass
  through the proxy, avoiding full-response buffering.
- Workspace crate versions now share the `0.1.16` release version.
- Deployment examples and release documentation now target the `0.1.16`
  gateway image and `v0.1.16` release tag.

### Security

- Virtual-key policy request and response payload limits remain stricter when
  configured, so operators can set large route defaults for Codex while still
  constraining individual keys or policy layers.

## 0.1.15 - 2026-07-02

### Added

- Added native Anthropic-compatible LiteLLM route settings for Claude and
  Claude Code traffic, including `/v1/messages`,
  `/v1/messages/count_tokens`, `/v1/messages/batches`,
  `/v1/messages/batches/*`, `/v1/messages/batches/*/results`,
  `/v1/messages/batches/*/cancel`, and `/v1/models`.
- Added Admin API and Admin UI route controls for Anthropic Claude routes with
  clear OpenAI and Anthropic sections on the Routes page.
- Added PostgreSQL seed data for Anthropic route settings so operators can
  enable, disable, and switch direct LiteLLM passthrough mode per route.

### Changed

- Direct LiteLLM passthrough mode now applies to both OpenAI-compatible and
  Anthropic-compatible canonical LiteLLM routes while preserving Relayna auth,
  policy, rate-limit, budget, and credential translation behavior.
- Workspace crate versions now share the `0.1.15` release version.
- Deployment examples and release documentation now target the `0.1.15`
  gateway image and `v0.1.15` release tag.

### Security

- Client Relayna, Entra, Apigee, and non-Relayna LiteLLM credentials remain
  stripped or translated before upstream forwarding; Anthropic direct
  passthrough records status-only usage like OpenAI direct passthrough.

## 0.1.14 - 2026-06-20

### Changed

- The Admin UI Policy simulator now blocks incomplete internal-service
  simulations before they reach the backend. Service simulations must use a
  concrete path matching the selected service's configured route pattern or a
  `/services/service-name/...` path, and selected service names must match the
  service segment when the `/services/*` route is used.
- The Policy simulator now clears stale route/provider results before
  validation failures and before new simulation requests, avoiding misleading
  LiteLLM denial output after an operator selects an internal service.
- Workspace crate versions now share the `0.1.14` release version.
- Deployment examples and release documentation now target the `0.1.14`
  gateway image and `v0.1.14` release tag.

### Security

- The service-path validation is client-side only and does not change gateway
  policy enforcement, provider credential handling, persisted schemas, or
  runtime route behavior.

## 0.1.13 - 2026-06-20

### Added

- The Admin UI sidebar now shows the current Relayna Gateway version as a
  persistent `v0.1.13` indicator.
- Policy simulation now returns operator-facing warnings and applied-layer
  details when effective allowlists exclude a simulated request.

### Changed

- The real LiteLLM passthrough fixture now mirrors production topology by
  connecting Relayna Gateway directly to LiteLLM without the test-only
  front-door service.
- Trusted-ingress LiteLLM passthrough now classifies the current LiteLLM
  dashboard route groups, including provider, guardrails, MCP, prompts, files,
  model hub, utility, and v2 dashboard APIs, once operators explicitly
  allowlist the matching methods and paths.
- The Admin UI now makes raw versus bearer custom LiteLLM header values clearer,
  including the common `x-litellm-key: Bearer <key>` deployment shape.
- Active docs, skills, CI/release guidance, Admin UI release posture text, and
  tests no longer reference the obsolete freeze-perimeter workflow.
- Workspace crate versions now share the `0.1.13` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.13` gateway image.
- Release documentation, workflow checks, and operational checklists now target
  `v0.1.13`.

### Security

- Direct LiteLLM fixture validation now proves Gateway injects the configured
  LiteLLM credential header itself when forwarding to LiteLLM.
- Release validation continues through release metadata checks, Admin UI tests,
  and the standard gateway verification stack.

## 0.1.12 - 2026-06-19

### Added

- Added `credential_header_value_format` for LiteLLM provider configs with
  `raw` and `bearer` values. Custom LiteLLM credential headers can now send
  `x-litellm-key: Bearer <credential>` for deployments that require a bearer-
  prefixed custom header value.

### Changed

- Existing custom LiteLLM credential headers keep the `raw` value format by
  default, preserving `x-litellm-api-key: <credential>` behavior for current
  deployments.
- LiteLLM service fallback credentials, key/project credential mappings, direct
  LiteLLM bearer delegation, and the LiteLLM UI proxy all use the configured
  custom-header value format consistently.
- Workspace crate versions now share the `0.1.12` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.12` gateway image.
- Release documentation, workflow checks, and operational checklists now target
  `v0.1.12`.

### Security

- Gateway still strips client-supplied Relayna, Authorization, API-key, worker,
  Apigee/Entra, and configured LiteLLM credential headers before injecting the
  resolved upstream LiteLLM credential.
- Credential values remain write-only in Admin API responses and the Admin UI.

## 0.1.11 - 2026-06-19

### Added

- Added direct LiteLLM bearer delegation for canonical
  `direct_litellm_passthrough` routes. Non-Relayna `Authorization: Bearer ...`
  credentials can now be translated to the configured LiteLLM upstream header
  instead of being rejected by Gateway virtual-key auth.
- Added trusted-ingress LiteLLM dashboard/admin API passthrough coverage for
  explicitly exposed, allowlisted admin paths so browser sessions can remain
  governed by LiteLLM when an external identity-aware ingress already protects
  access.

### Changed

- Updated the freeze perimeter check and related workflow/docs references to the
  new `v0.1.11` baseline test file `tests/freeze-v0.1.11-perimeter.test.mjs`.
- Workspace crate versions now share the `0.1.11` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.11` gateway image.
- Release documentation and operational checklists now treat `v0.1.11` as the
  current release target and production freeze baseline.

### Security

- Relayna `rk_live_...` bearer credentials still use the Relayna-authenticated
  direct passthrough path with mapping lookup, policy checks, rate limits,
  budgets, credential stripping, and status-only usage.
- Direct LiteLLM bearer delegation applies only to non-Relayna bearer
  credentials on canonical direct-mode routes; those credentials are forwarded
  using the configured upstream LiteLLM header mode/name.
- Trusted-ingress dashboard/admin passthrough remains opt-in behind enabled
  passthrough, `trusted_ingress` UI exposure, `explicitly_exposed` admin API
  exposure, and configured method/path allowlists.

## 0.1.10 - 2026-06-19

### Added

- Added a browser-safe LiteLLM UI access path at
  `/admin-ui/litellm-ui/{*path}` that requires a valid operator token and
  proxies directly to LiteLLM with upstream credential injection only.
- Added a new LiteLLM UI exposure mode: `trusted_ingress` for trusted identity-
  aware ingress flows that should allow browser-safe access to `/ui` and its
  support endpoints without Relayna credential headers.
- Added a complete setup walkthrough for LiteLLM passthrough options, including
  wildcard path/method allowlists, `ui_exposure` and `admin_api_exposure` modes,
  canonical route modes, and verified browser access patterns.
- Added captured real-environment LiteLLM passthrough screenshots to
  `docs/litellm-passthrough.md` to document setup and access options.

### Changed

- Updated the freeze perimeter check and related workflow/docs references to the
  new `v0.1.10` baseline test file `tests/freeze-v0.1.10-perimeter.test.mjs`.
- Workspace crate versions now share the `0.1.10` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.10` gateway image.
- Release documentation and operational checklists now treat `v0.1.10` as the
  current release target and production freeze baseline.

### Security

- Operator-only LiteLLM `/ui` flows remain protected by Entra/Apigee + Relayna
  auth; they are still sensitive by default.
- `trusted_ingress` mode intentionally allows `/ui` browser access through trusted
  ingress while keeping `/v1/*` and other non-ui wildcard passthrough paths bound
  to normal Relayna proxy authentication and policy checks.

## 0.1.9 - 2026-06-18

### Added

- LiteLLM wildcard passthrough can now be enabled as a single-ingress mode for
  Gateway deployments that sit in front of LiteLLM. Operators configure path
  and method allowlists, with `/v1/*` `GET` and `POST` as the safe default
  when passthrough is enabled.
- Admin APIs, PostgreSQL storage, and the Admin portal now expose LiteLLM
  passthrough settings for enablement, path/method allowlists, `/ui` exposure,
  and LiteLLM admin API exposure.
- Canonical OpenAI-compatible routes now support per-route mode selection:
  `managed_by_gateway` or `direct_litellm_passthrough`.
- The real LiteLLM harness now verifies wildcard `/v1/models` passthrough,
  path/query preservation, route-mode switching, credential stripping, and
  LiteLLM custom header injection against a real `litellm/litellm` container.

### Changed

- Workspace crate versions now share the `0.1.9` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.9` gateway image.
- Release documentation now treats `v0.1.9` as the current release target while
  establishing `v0.1.9` as the production freeze baseline.

### Security

- Gateway continues to accept Relayna credentials from clients and translate
  them to internal LiteLLM credentials. Client `Authorization`, Relayna key
  headers, Entra/Apigee identity headers, proxy auth, `x-api-key`, and
  client-supplied LiteLLM credential headers are stripped before forwarding.
- Canonical `direct_litellm_passthrough` still enforces route enablement,
  Relayna policy, provider/model permissions, rate limits, and budgets before
  forwarding to LiteLLM. Wildcard non-canonical passthrough records reduced
  status-only usage.
- Sensitive LiteLLM `/ui` and admin-like paths remain blocked by default.
  `operator_only` exposure requires the Gateway Entra/Apigee identity layer;
  `explicitly_exposed` makes the allowlisted sensitive path reachable to
  authenticated Relayna virtual-key clients.

## 0.1.8 - 2026-05-31

### Added

- LiteLLM provider configuration now supports operator-managed credential
  header mode. Operators can keep the default `Authorization: Bearer <key>`
  behavior or send the selected LiteLLM credential through a custom header such
  as `x-litellm-api-key`.
- Admin APIs, PostgreSQL storage, and the Admin portal now support write-only
  LiteLLM virtual-key mappings by Relayna key or project. Runtime credential
  resolution prefers key mapping, then project mapping, then the active
  LiteLLM provider default credential.
- Operator documentation now explains how to configure LiteLLM custom headers
  and key/project credential mappings with captured Admin UI screenshots.

### Changed

- Workspace crate versions now share the `0.1.8` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.8` gateway image.
- Release documentation now treats `v0.1.8` as the current release target while
  preserving `v0.1.8` as the production freeze baseline.

### Security

- LiteLLM mapping secrets are write-only in Admin API responses, audit
  snapshots, and the Admin portal. Gateway strips client credentials before
  forwarding LiteLLM traffic and only sends the resolved internal LiteLLM
  credential upstream.

## 0.1.7 - 2026-05-30

### Added

- The Admin portal Settings page now exposes Entra ID and Apigee front-door
  auth controls that were previously deployment-env only, including enablement
  toggles, tenant and issuer configuration, audience, OIDC discovery URL,
  scope, role, group allowlist, accepted JWT algorithms, JWKS cache TTL, clock
  skew, Relayna key header, and write-only Apigee HMAC secret management.
- Gateway now persists Admin-saved front-door auth settings in PostgreSQL and
  applies them immediately to proxy runtime authentication while preserving
  environment-variable bootstrap behavior.
- Operator documentation now includes a field-by-field Admin UI walkthrough
  with screenshots for the Entra ID and Apigee front-door settings panel.

### Changed

- Workspace crate versions now share the `0.1.7` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.7` gateway image.
- Release documentation now treats `v0.1.7` as the current release target while
  preserving `v0.1.0` as the production freeze baseline.

### Fixed

- The Admin portal sidebar now scrolls independently so the `Sign out` action
  remains reachable on small monitors.

## 0.1.6 - 2026-05-30

### Added

- LiteLLM passthrough now includes canonical OpenAI-compatible
  `POST /v1/embeddings` requests alongside `POST /v1/chat/completions` and
  `POST /v1/responses`.
- OpenAI route settings and PostgreSQL seed data now include the `embeddings`
  route so operators can enable or disable embeddings passthrough with the
  existing route controls.
- The real LiteLLM passthrough report now validates chat completions,
  responses, and embeddings through the Entra/Apigee front-door test path.

### Changed

- Workspace crate versions now share the `0.1.6` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.6` gateway image.
- Release documentation now treats `v0.1.6` as the current release target while
  preserving `v0.1.0` as the production freeze baseline.

### Fixed

- The LiteLLM real-environment report harness now uses a short non-secret
  operator-token fixture so committed test configuration does not trip the
  `relayna-live-token` secret scanning rule.

## 0.1.5 - 2026-05-30

### Added

- Opt-in Microsoft Entra ID front-door authorization for provider traffic.
  Gateway can now validate Entra JWTs before Relayna virtual-key
  authentication while preserving the existing virtual-key-only path when
  Entra mode is disabled.
- Trusted Apigee gateway mode for deployments that terminate Entra at Apigee
  and forward a signed, sanitized identity header to Relayna Gateway.
- Configurable Relayna virtual-key header for Entra and Apigee gateway modes
  through `ENTRA_RELAYNA_KEY_HEADER`, defaulting to `X-Relayna-Key`.
- Dedicated Entra ID and Apigee gateway path documentation, including request
  contracts, config tables, validation behavior, failure modes, Kubernetes
  rollout guidance, and verification steps.

### Changed

- Workspace crate versions now share the `0.1.5` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.5` gateway image.
- Release documentation now treats `v0.1.5` as the current release target while
  preserving `v0.1.0` as the production freeze baseline.

### Security

- Entra mode strips `Authorization`, the configured Relayna key header, legacy
  `X-AIH-API-Key`, `X-Relayna-Key`, Apigee identity proof headers, and other
  sensitive client credentials before forwarding upstream.
- Entra token validation fails closed for malformed bearer headers, unknown
  `kid`, invalid metadata or JWKS, unsupported algorithms, invalid signature,
  wrong issuer, wrong audience, expired or not-yet-valid timestamps, group
  overage, and missing required scope, role, or group.
- Trusted Apigee header mode is disabled by default and requires
  `APIGEE_TRUSTED_HEADER_SECRET`; unsigned or incorrectly signed identity
  headers are rejected with stable Entra/Apigee error codes.

## 0.1.4 - 2026-05-25

### Added

- Registered services can now define `health_check_path` and
  `health_check_method` so active health checks probe a service-specific
  endpoint instead of only the upstream root.
- The Admin portal service create/edit flows expose health-check path and
  method fields, and Studio service imports preserve configured Gateway-owned
  health-check settings on re-import.
- The Admin portal policy simulator can evaluate registered service policy by
  explicit `service_name` for `/services/<service-name>/*` routes.

### Changed

- Workspace crate versions now share the `0.1.4` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.4` gateway image.
- Release documentation now treats `v0.1.4` as the current release target while
  preserving `v0.1.0` as the production freeze baseline.

### Fixed

- Database-backed policy simulation now decodes stored policy layers with the
  expected SQL aliases instead of returning store-state errors.
- The Admin portal policy simulator no longer submits stale hidden service
  selections after an operator switches back to non-service routes/providers.
- Admin portal notices now auto-dismiss after successful async actions.

## 0.1.3 - 2026-05-24

### Changed

- Workspace crate versions now share the `0.1.3` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.3` gateway image.
- Release documentation now treats `v0.1.3` as the current release target while
  preserving `v0.1.0` as the production freeze baseline.

### Fixed

- Release images now apply available Debian runtime package security upgrades
  before installing runtime dependencies. This lets the Trivy image scan pick
  up fixed Debian security packages such as `libgnutls30` during tag releases.

## 0.1.2 - 2026-05-24

### Added

- First-time Admin portal setup manual with step-by-step provider, service,
  project, policy, and key setup guidance.
- Real Admin UI screenshots for every first-time setup step, captured with demo
  values and redacted credentials.

### Changed

- Workspace crate versions now share the `0.1.2` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.2` gateway image.
- Release documentation now treats `v0.1.2` as the current release target while
  preserving `v0.1.0` as the production freeze baseline.

## 0.1.0 - 2026-05-24

### Added

- Admin UI 2.0 source package and design system, with Monitor, Discover, and
  Govern navigation, reusable operator-console components, responsive layout
  rules, and floating message boxes.
- Scoped operator governance with role/scope metadata, scope-aware admin
  authorization, `insufficient_operator_scope` failures, and append-only audit
  event reads.
- Policy governance workflows for safe key presets, lifecycle metadata,
  inherited policy layers, policy simulation, stricter per-request limits, and
  stable request/response size-limit errors.
- Provider intelligence orchestration with routing strategies, provider health
  state, circuit breaker state, retry-safe fallback policy, redacted debug
  bundles, and service import preview, activation, version history, and
  rollback.
- Observability analytics for trace-aware usage records, usage breakdowns,
  timeseries data, unused-key discovery, task drilldowns, JSON/CSV exports, and
  low-cardinality Prometheus metrics.
- Supply-chain and deployment hardening, including strict CI security scans,
  release metadata validation, SBOM, signing, provenance, hardened Kubernetes
  defaults, and documented temporary security exceptions.
- Current Feature Highlights documentation with sanitized Admin UI screenshots
  for the new operator workflows.

### Changed

- Workspace crate versions now share the `0.1.0` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.1.0` gateway image.
- Release documentation now treats `v0.1.0` as both the feature release target
  and the production freeze baseline for future compatibility checks.

### Security

- Admin UI and provider-intelligence documentation now call out write-only
  credential handling, show-once token behavior, redacted debug bundles,
  sanitized audit snapshots, and bounded metric labels.

## 0.0.14 - 2026-05-22

### Changed

- Workspace crate versions now share the `0.0.14` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.0.14` gateway image.

### Fixed

- Pingora proxy requests now replace the stripped downstream `Host` header with
  the selected upstream host and port before forwarding. This keeps HTTP/1.1
  registered service traffic valid for strict upstream servers such as
  Uvicorn/FastAPI services.

## 0.0.13 - 2026-05-22

### Added

- Redis budget counter rehydration from PostgreSQL usage events during startup
  and periodic reconciliation. Budgeted keys can recover daily and monthly
  spend counters after Redis loss without treating Redis as the billing ledger.
- Token-per-minute enforcement for virtual key `tpm_limit` policy settings
  using Redis minute buckets and the stable `token_rate_limit_exceeded` error.
- Protected admin usage export endpoints:
  `/admin-ui/admin/usage/export.json` and
  `/admin-ui/admin/usage/export.csv`.
- Integration coverage for empty-Redis budget recovery, invalid cost filtering,
  unbudgeted key skipping, reservation preservation, and shared TPM counters.

### Changed

- Workspace crate versions now share the `0.0.13` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.0.13` gateway image.
- Budget reservations now apply to requests with configured preflight estimated
  cost, including non-streaming registered service traffic.
- Usage exports use the same admin usage filters and summary totals as the
  usage dashboard, with default pagination and a maximum page-size clamp.

### Security

- CSV usage exports neutralize spreadsheet formula prefixes before escaping
  cells to reduce spreadsheet injection risk for operator-downloaded reports.
- The new usage export routes require the existing operator token and do not
  expose provider credentials, LiteLLM service keys, or raw virtual keys.

## 0.0.12 - 2026-05-21

### Added

- AKS-safe admin/control base path support under `/admin-ui/*`, including
  relocated health, readiness, metrics, Admin API, and guardrail control
  routes.
- Documentation and deployment examples for operating Relayna Gateway when
  another cluster gateway owns `/`, `/healthz`, `/readyz`, and `/metrics`.

### Changed

- Workspace crate versions now share the `0.0.12` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.0.12` gateway image.
- Root-level admin/control routes are no longer registered; runtime proxy
  routes such as `/services/*`, `/v1/chat/completions`, and `/v1/responses`
  remain unchanged.
- Admin portal requests now use `/admin-ui/admin/*` and `/admin-ui/readyz`.

### Fixed

- Architecture documentation now renders Mermaid diagrams instead of showing
  raw diagram source.
- Admin portal async action failures are surfaced in the notice area, and the
  Services form validates DNS-style service names before submit.

## 0.0.11 - 2026-05-21

### Added

- Optional `GATEWAY_ADMIN_TOKEN` first-start bootstrap seeding for fresh
  databases. When set to a valid `op_live_...` operator token before first
  startup, Gateway stores only its hash and does not print the raw token.

### Changed

- Workspace crate versions now share the `0.0.11` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.0.11` gateway image.
- Operator-token documentation now clarifies that PostgreSQL remains
  authoritative after bootstrap: later `GATEWAY_ADMIN_TOKEN` changes are
  ignored once an active token exists, and Admin portal rotation is the
  supported post-bootstrap change path.

## 0.0.10 - 2026-05-19

### Added

- PostgreSQL database reference documentation covering gateway tables, keys,
  required operational data, and secret-handling expectations.
- Redis key reference documentation covering request rate-limit counters,
  budget counters, reservation keys, TTLs, and operational handling.

### Changed

- Workspace crate versions now share the `0.0.10` release version.
- Deployment examples and the baseline Kubernetes image now target the
  `0.0.10` gateway image.

## 0.0.9 - 2026-05-17

### Added

- Guardrail catalog, policy, discovery, test, and proxy enforcement support for
  JSON requests and responses.
- Built-in `pii-redact` guardrail with pre-call, post-call, and during-call
  modes, sanitized execution records, and opt-in key policy controls.
- Admin portal guardrail catalog CRUD for custom HTTP guardrails, protected
  built-in editing, and key-level mandatory, optional, and forbidden guardrail
  selection.
- Global guardrail runtime config and per-key
  `guardrail_config_overrides`, including support for tuning each selected
  guardrail differently per virtual key.

### Changed

- Workspace crate versions now share the `0.0.9` release version.
- Deployment examples and the baseline Kubernetes image now target the `0.0.9`
  gateway image.
- Key create and edit forms now use guardrail picker controls and only show
  per-key override editors after mandatory or optional guardrails are selected.

### Security

- Guardrail execution records persist sanitized metadata only and never include
  raw request bodies, response bodies, bearer tokens, or PII mappings.
- HTTP guardrail bearer tokens remain write-only; guardrail API responses expose
  sanitized schema and runtime config fields only.

## 0.0.8 - 2026-05-16

### Added

- Protected Admin API endpoints for reading, updating, testing, and clearing
  the Relayna Studio connection after Gateway startup.
- Admin portal Settings controls for Studio backend URL, write-only bearer
  token replacement, token clearing, persisted settings clearing, and connection
  testing.
- PostgreSQL-backed Studio connection settings with environment-variable
  fallback from `RELAYNA_STUDIO_BASE_URL` and `RELAYNA_STUDIO_TOKEN`.

### Changed

- Workspace crate versions now share the `0.0.8` release version.
- Deployment examples and the baseline Kubernetes image now target the `0.0.8`
  gateway image.
- Studio service import now resolves the effective Studio connection at request
  time, so admin-saved settings take effect without restarting Gateway.

### Security

- Studio bearer token values are write-only in Admin API responses and portal
  fields.

## 0.0.7 - 2026-05-14

### Added

- Project-first service ownership in the admin API and portal. Projects can now
  link multiple services, and project-owned virtual keys inherit access through
  those service links.
- Individual virtual key ownership for keys that should access selected
  services without belonging to a project.
- Usage drilldown filters for project, virtual key, service, route, provider,
  model, and task, with project, key, and service breakdown tables.
- Admin portal service picker modals for Project service links and Individual
  key service links, matching the Studio import modal flow.

### Changed

- Workspace crate versions now share the `0.0.7` release version.
- Deployment examples and the baseline Kubernetes image now target the `0.0.7`
  gateway image.
- Usage and upstream metadata now preserve `individual` ownership when a key is
  not linked to a project.

### Fixed

- Studio import and service picker modals now constrain wide service tables so
  long route and upstream URL columns scroll instead of overlapping.

## 0.0.6 - 2026-05-13

### Added

- Admin portal `Import from Studio` flow that fetches Relayna Studio service
  exports from `GET /studio/gateway/services` and imports selected services
  into Gateway's service registry.
- Optional Studio connection configuration through `RELAYNA_STUDIO_BASE_URL`
  and `RELAYNA_STUDIO_TOKEN`.
- Explicit `No expiration` controls for virtual key creation and editing in the
  admin portal.
- Documentation for connecting Gateway to Relayna Studio, testing the Studio
  export path, importing services, and operating non-expiring virtual keys.

### Changed

- Workspace crate versions now share the `0.0.6` release version.
- Deployment examples and the baseline Kubernetes image now target the `0.0.6`
  gateway image.
- Studio service re-imports preserve Gateway-owned runtime fields by default,
  including credentials, enabled state, route overrides, project links, limits,
  fallback services, and cost settings.

### Fixed

- Persisted wildcard service route aliases now strip the matched alias prefix
  before forwarding upstream while preserving query strings.
- Studio catalog fetches now use a bounded request timeout so unavailable or
  stalled Studio backends return `studio_unavailable` instead of leaving the
  admin portal import action stuck.

## 0.0.5 - 2026-05-12

### Added

- Admin project management APIs and portal view for creating project UUIDs and
  linking virtual keys and services to projects.
- Admin provider configuration APIs and portal view for LiteLLM and internal
  service endpoints with write-only credentials.
- Persisted service route-pattern resolution so registered internal routes can
  be selected and used consistently by the proxy.
- Admin portal provider selectors, service route choices, and cost-mode help
  text for fixed and passthrough pricing.

### Changed

- Workspace crate versions now share the `0.0.5` release version.
- Deployment examples and the baseline Kubernetes image now target the `0.0.5`
  gateway image.

### Fixed

- Overview, Usage, project usage, and key usage cost summaries now report
  numeric zero-cost aggregates instead of `n/a` when no cost rows are present.
- Fixed-cost service requests now record the configured estimate when upstream
  responses do not include passthrough cost fields.

## 0.0.4 - 2026-05-11

### Added

- `GET /services/<service-name>/*` wildcard routing for registered services,
  with forwarding still constrained by each service registration's allowed
  methods.
- PostgreSQL-backed admin controls for globally enabling and disabling
  `/v1/chat/completions` and `/v1/responses`, enabled by default for upgrade
  compatibility.
- Admin portal route controls for OpenAI-compatible routes and registered
  service routes.

### Changed

- Service method editing in the admin portal now uses explicit method
  checkboxes instead of free-form text entry.
- Release publishing now validates that the Git tag, workspace version, and
  matching changelog section agree before Docker login, image publishing, or
  GitHub release creation.
- Workspace crate versions now share the `0.0.4` release version.
- Deployment examples and the baseline Kubernetes image now target the `0.0.4`
  gateway image.

### Fixed

- Service wildcard `GET` requests can now resolve as service wildcard traffic
  instead of being rejected as unsupported routes.
- Disabled OpenAI-compatible routes return a stable `403 disabled_route` error
  after authentication and record terminal usage for the denied call.

## 0.0.3 - 2026-05-10

### Added

- GitHub Container Registry publishing in the tag-based release workflow.
- Release image tags for full semver, major-minor, and latest aliases.

### Changed

- Workspace crate versions now share the `0.0.3` release version.
- Deployment examples and the baseline Kubernetes image now target the `0.0.3`
  gateway image.

## 0.0.2 - 2026-05-10

### Added

- Release-ready container packaging for the gateway proxy and embedded admin UI in a single Docker image.
- Material for MkDocs documentation covering architecture, local setup, Docker, Kubernetes, operations, and release flow.
- Admin portal static asset tests and CI coverage for the operator console.
- GitHub Pages documentation deployment and release-note extraction from this changelog.

### Changed

- Workspace crate versions now share the `0.0.2` release version.
- README now describes the implemented gateway, admin portal, dependencies, and deployment entry points instead of MVP targets.

### Notes

- `v0.0.2` should be created after these release-prep changes are committed so the tag points at the release content.
