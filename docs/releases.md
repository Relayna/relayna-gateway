# Releases

## 1.13.0 Managed provisioning and Request log

Provisioning applications can discover services, create projects, assign
services to a project or key and manage the keys they issue. Request
`api://<gateway-application-id>/.default` with a managed identity.
Assign `gateway.services.read`, `gateway.projects.manage` and
`gateway.keys.manage` only as needed. A [Gateway grant](operations/service-management.md)
limits each caller to approved resources and quotas. A monitoring role gives
no provisioning access.

[Client guide](operations/management-client.md) ·
[OpenAPI 3.1](assets/api/management-v1.yaml) ·
[Python client](assets/examples/gateway_management.py)

Administrators can edit grants without revoking keys and trace a project
or key to its creator. The [Request log](operations/request-log.md) adds
three views, grouped searches and inspection of LLM and service calls.
**Redacted previews are on by default for seven days.** Review provider,
connection and service exclusions before routing traffic. Storing encrypted
originals and revealing content require separate opt-in steps. Reveal
requires confirmation and an audit record.

Allow for four migrations and up to four extra PostgreSQL connections per
replica. Take a backup first. [Rollback to v1.12.1](deployment.md#roll-back-1130)
requires a compatible database restore. Upgrade every instance before enabling
provisioning.
Rebuild for the [Debian runtime mitigation](runtime-image-security.md#cp1255-and-cp1258).

**Capacity planning.** In the 40 MiB upload test, the selected setting of
38 slots left only 0.19 MiB below a 1 GiB container limit at peak. Gateway
defaults to eight slots. Keep a safety margin and measure your own payload
mix before raising [buffer limits](operations.md#mixed-body-sizes).

[Upgrade and rollback](deployment.md#upgrade-to-1130) ·
[Release benchmark results](benchmarks/v1.13.0.md)

## 1.12.1 Service token limits and 429 diagnostics

Gateway previously estimated tokens from ordinary service requests, so a
large upload could exhaust the same key's minute allowance for model calls.
Ordinary registered HTTP services now skip token rate and per-request token
limits by default. Provider routes and provider-bound services such as Azure
Foundry keep their token checks. Request rates, spend budgets, guardrails
and body-size limits still apply.

For a Gateway token rate rejection, **Traffic** and **Usage** show how many
tokens the request would use, which limit applied and the minute total
including the attempt. Clients keep the same HTTP error response.

[Upgrade and rollback](deployment.md#upgrade-to-1121) ·
[Investigate a 429](operations/traffic-monitor.md#investigate-a-429) ·
[Release benchmark results](benchmarks/v1.12.1.md)

## 1.12.0 Relayna Bridge

You can now [register one private SDK service](relayna-task-services.md#register-a-relayna-bridge)
for portable HTTP tasks, SSE replay, WebSocket updates and agent-facing
MCP Tasks. Bridge requires a delegated Entra identity and a virtual key
with access to the service. Each user can resume, approve and cancel only
their own work, even when several users share an application key.

[Check saved capabilities](relayna-task-services.md#configure-bridge-in-the-admin-ui)
in Services. SDK 1.19.0 reports the portable profile. Confirm the WebSocket
router and MCP task server separately before enabling either one. An
`MCPBridge` worker calls a tool upstream. Agents connect to `task_server`.

[Traffic diagnostics](relayna-task-services.md#inspect-bridge-activity) show
Gateway attempts and timing, plus polling, stream progress and approval
evidence when available. These observations create no extra usage charges.

Gateway removed the unmaintained `chrono` dependency
([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)).
The HTTP API retains its timestamp formats. Rust consumers of the workspace
crates should use `gateway_time::Timestamp` for fields that previously took
`chrono::DateTime<Utc>`.

[Upgrade and rollback](deployment.md#upgrade-to-1120) ·
[Release benchmark results](benchmarks/v1.12.0.md) ·
[Reproduce the SDK checks](https://github.com/Relayna/relayna-gateway/tree/v1.12.0/tests/bridge)

## 1.11.1 Microsoft Decision request length

Azure could reject `POST /services/{name}/systemone` with HTTP 400
`no_content_length_header` even when the client supplied a length. Gateway
v1.11.0 forwarded the request to Azure using chunked transfer encoding.

Gateway now sends Microsoft Decision the exact length of the validated JSON
after guardrail changes. Clients can keep sending fixed-length or chunked
requests. The [image upload limits](azure-foundry.md#send-an-image-to-microsoft-decision-11)
and other Foundry routes are unchanged.

[Upgrade and rollback](deployment.md#upgrade-to-1111) ·
[Release benchmark results](benchmarks/v1.11.1.md).

## 1.11.0 Route ownership, Responses WebSockets and Microsoft Foundry

Administrators can [assign one provider per route](admin-portal.md#give-a-connection-exclusive-ownership-of-an-inference-route)
for Responses, Messages, chat completions and embeddings. For example,
moving Messages also moves the new `POST /messages` alias. Other Anthropic
routes keep their current providers unless you disable the connection globally.

[Register a Foundry deployment](azure-foundry.md#2d-register-a-model-deployment)
to use an alias across policy, clients and usage. Test it on its service
path before assigning it to a route. For compatible Responses owners,
[enable WebSockets](websocket-transport.md#managed-responses-takeover)
to run multiple sequential turns with a policy and budget check per turn.

For [Microsoft Decision 1.1](azure-foundry.md#2c-register-microsoft-decision-11),
register a service on the same Foundry connection. Send typed questions and
optional image `assets` to `POST /services/{name}/systemone`. The default
for new Decision services is 10 MiB including base64 and JSON overhead.

[Upgrade and rollback](deployment.md#upgrade-to-1110) ·
[Release benchmark results](benchmarks/v1.11.0.md).

## 1.10.0 Task interactions and revision usage

Callers can [send an interaction](relayna-task-services.md#send-an-interaction)
through either task route and follow the worker's decision over status,
history or SSE. A 202 confirms receipt. Only the worker can apply the command.
Use a stable interaction ID and the same body when retrying.

Operators can [enable conversation validation](relayna-task-services.md#enable-conversation-commands)
per registration. Gateway requires the expected revision and preserves
restore targets across guardrail rewrites. Use [revision usage](relayna-task-services.md#read-revision-usage)
for worker measurements and task usage for Gateway charges.

The [portable SDK preview](relayna-task-services.md#portable-services-preview)
uses the same HTTP contract on Spooltail and RabbitMQ with Redis.
A service's advertised actions and the task's current state determine which
controls clients can offer. Existing SDKs can keep their current discovery
format and backend.

[Upgrade and rollback](deployment.md#upgrade-to-1100) ·
[Release benchmark results](benchmarks/v1.10.0.md).

## 1.9.1 Buffered request performance

Gateway checks policy after upload and reuses that decision when the
request stays unchanged. If a guardrail rewrites the body, Gateway resolves
policy again before forwarding it. No decision is shared across requests.

The proxy releases the original JSON bytes after parsing and keeps the
admission reservation through serialization. The PII redactor leaves
unmatched strings in place. Monitoring uses smaller latency histograms
and spends less time holding the lock that protects them.

[Upgrade and rollback](deployment.md#upgrade-to-191) ·
[Release benchmark results](benchmarks/v1.9.1.md).

## 1.9.0 Reliability investigations, project setup and streaming guardrails

Overview panels load independently. Under **Gateway attention**, choose
**View reliability** to open the affected row in Health. Choose **Failed
requests** to inspect the matching failures in **Usage & cost**. The project
and time range stay selected. For rows without failures, **View requests**
shows all outcomes, including successful fallbacks.

On **Projects**, choose **Create key** to start with the project selected,
or **Customer usage** to review the project's reporting scope. Select
**Test access** on an existing key to simulate policy before sending traffic.
Closing **Add provider** keeps draft settings on the Providers page and
clears credentials.

Gateway checks the final bytes of guarded streams and reassembles UTF-8
characters split across chunks. Buffered post-call checks reuse response
storage. The Admin console enforces a Content Security Policy, and the
updated Debian 13 runtime image retires the previous image scan exceptions.

[Upgrade guide](deployment.md#upgrade-to-190) ·
[Investigate reliability alerts](admin-portal.md#overview-reliability-and-litellm-reported-spend) ·
[Guardrails](guardrails.md#concepts) ·
[Release benchmark results](benchmarks/v1.9.0.md).

## 1.8.0 Provider routing, task results, and customer usage

Gateway can route directly to OpenAI and Anthropic. Adding vLLM, SGLang,
Ollama, or LiteLLM in Gateway Admin registers a `/services/<name>/*` route.
The virtual key **Provider access** picker grants access to configured
deployments and first-party endpoints.

`/v1/tasks` exposes submission, tracking, result retrieval, and artifact
downloads for registered Relayna SDK task services. Open **Usage & cost →
Task drilldown** to inspect a task or download an artifact. **Usage & cost →
Customer usage** also reports Gateway requests tagged with `x-customer-id`,
including deployments that run without LiteLLM.

[Upgrade guide](deployment.md#upgrade-to-180) ·
[Provider configuration](admin-portal.md#4-create-the-provider-configuration) ·
[Task API and Admin inspection](relayna-task-services.md) ·
[Release benchmark results](benchmarks/v1.8.0.md).

## 1.7.1 Optional endpoint Entra audience

In **Require Entra** mode, a blank endpoint audience uses the Gateway audience
from Settings. Explicit overrides and endpoint claim requirements continue to
apply. [Upgrade guide](deployment.md#upgrade-to-171) ·
[Release benchmark results](benchmarks/v1.7.1.md).

## 1.7.0 Accessa Phase 1 routing

Gateway supports channel metadata, named-agent HTTP and WebSocket routes,
and HTTP-only bindings for CAI. When an Entra authentication profile leaves
its audience blank, Gateway verifies the token against its configured global
audience. Existing registrations work without a database migration.

[Upgrade guide](deployment.md#upgrade-to-170) ·
[Accessa channel registration](accessa-channels.md#register-a-channel) ·
[Release benchmark results](benchmarks/v1.7.0.md).

## 1.6.0 LiteLLM audio transcription controls

The Routes page adds a dedicated direct LiteLLM route for audio transcription
with configurable identity, timeout and body limits. Existing wildcard
traffic continues under its current settings until an operator sets dedicated
enablement. The release also updates the locked `url` dependency to 2.5.9 for
RUSTSEC-2026-0592.

[Upgrade guide](deployment.md#upgrade-to-160) ·
[Transcription setup](litellm-passthrough.md#audio-transcriptions) ·
[Release benchmark results](benchmarks/v1.6.0.md).

## 1.5.0 bounded upload waiting and HTTP/1.1 forwarding

Gateway can hold a bounded number of uploads at their headers when another
request occupies the last eligible slot. Waiting is opt-in. HTTP/1.1 upstreams
receive valid framing when guardrails can change the size of a buffered body.
The release upgrades SQLx to 0.9.1 and removes the temporary SQLite driver
backport. Its published driver accepts the fixed SQLite bindings in the lockfile.
[Upstream driver dependencies](https://crates.io/api/v1/crates/sqlx-sqlite/0.9.1/dependencies).

The [upgrade guide](deployment.md#upgrade-to-150) covers rollout and rollback.
The [release benchmark](benchmarks/v1.5.0.md) records 265 adaptive resource
trials and a matched comparison with v1.4.0. The opt-in queue verified all
24,000 mixed-body uploads at 1.59 seconds p95 with eight active slots and
192 waiters per pod. Peak gateway-container memory was 406 MiB. The
[earlier feature study](https://github.com/sarattha/relayna-gateway/pull/155#issuecomment-6998339170)
also covers sustained traffic and LiteLLM.

## 1.4.0: Managed Identity project and key discovery

Version **1.4.0** lets approved monitoring applications discover authorized
projects and safe current virtual-key metadata before retrieving usage.
Verified Entra tokens must match enabled exact tenant/client/object/app-role
bindings. Portal members retain their response shape and membership roles;
project-wide permission and historical usage attribution stay unchanged.
No PostgreSQL or Redis migration is required.

See the [bearer-token flow](operations/entra-portal-and-owner-monitoring.md#discover-projects-keys-and-usage-with-a-bearer-token)
and [upgrade guide](deployment.md#upgrade-to-140). The
[1.4.0 validation record](benchmarks/v1.4.0.md) contains 263 freshly measured
native amd64 resource trials, with three stable confirmations per selected
setting. All six settings are conservatively labeled tested lower bounds;
failed trials and lost denial replies remain explicit. Six same-runner
comparison trials against immutable v1.2.0 are HTTP-clean, with zero transport
errors, OOMs or restarts. The audited reports, raw observations and checksums
are preserved in an immutable archive and wired into documentation hosting.
Final-head CI and required review remain gates before merge or release.

The required SQLx patch review checked published [sqlx-sqlite 0.9.0](https://docs.rs/crate/sqlx-sqlite/0.9.0/source/Cargo.toml),
which still restricts SQLite bindings below 0.38.0. Retain the existing
manifest-only backport resolving patched 0.39.1 and recheck at the next bump.

## 1.3.0: LiteLLM customer usage and costs

Version **1.3.0** adds customer-ID cost and request reporting for mapped LiteLLM
credentials, including Gateway-managed requests. **Usage & cost** supports
bounded directory pages, exact-ID lookup, explicit UTC days and streaming CSV
export of all currently registered customers with matching activity. Customer
records and aggregates stay in LiteLLM and are fetched on demand.

The dedicated [customer usage guide](litellm-customer-usage.md) explains setup,
permissions, API contracts, data ownership, large-directory behavior and export
limitations. Existing v1.2.0 proxy, usage and budget contracts remain supported;
no PostgreSQL or Redis migration is required. See the
[upgrade guide](deployment.md#upgrade-to-130).

The [1.3.0 validation record](benchmarks/v1.3.0.md) now contains **207 fresh
native amd64 trials** across 5, 10, 20, 40, 80 and 100 MiB JSON, with three
stable confirmations per selected setting. Audited HTML/JSON/CSV and original
raw evidence are preserved in an immutable archive and wired into documentation
hosting. The 10 MiB study establishes a repeated resource edge; the other sizes
are tested lower bounds with intermittent adjacent OOMs. Production headroom
is required, and lost denial replies remain explicit.

The controlled same-runner v1.2.0 comparison is complete: three fresh-pod
HTTP-clean trials per version, with zero transport errors, OOMs or restarts.
Candidate/baseline reports, raw observations, manifests and audit are retained
in the same immutable archive. Final-head CI and required reviewer approval
still apply before merge, tagging or publication. Synthetic customer UI/export
tests do not replace release validation.

## Earlier releases

Version **1.2.0** combines request-analysis and storage/network reuse, bounded
authentication with shared cold proofs, Linux secret-memory protections and
optional size-aware/elastic body admission. It advances two minor versions
from v1.0.2. Public routes and persisted contracts remain supported, with no
database or Redis migration. Review the new source/admission limits and Linux
startup requirements in the [upgrade guide](deployment.md#upgrade-to-120).

The [1.2.0 validation record](benchmarks/v1.2.0.md) contains the completed fresh
study of the corrected runtime: 254 native amd64 fresh-pod trials, at least three
resource-stable confirmations per selected setting, and a separate same-runner
v1.0.2 comparison. Audited reports, raw observations, failures and all three
preceding attempts remain available through immutable archives. All six sizes
establish tested lower bounds; selected settings need production headroom, and
lost denial replies are reported separately from HTTP-clean trials. Final-head
CI and GitHub review gates still apply before merge and tagging. This release
retains the tag-title/changelog/SPDX-SBOM template and hosts benchmark evidence
through documentation, outside GitHub release attachments.

Version **1.0.2** prepares the runtime image remediation for
[issue #149](https://github.com/sarattha/relayna-gateway/issues/149). It uses a
digest-pinned Debian 13 Distroless runtime, image-level protocol/TLS/auth checks,
and image gates that include unfixed High/Critical findings. Public application
contracts and UID/GID 10001 are preserved; no data migration is required.
Operators use external debug containers because the image omits shell tools.
The owner explicitly waived benchmark completion for this release; the
[v1.0.2 validation record](benchmarks/v1.0.2.md) documents the waiver, completed
checks and interrupted runs. Final-head CI and merge gates still apply.
See [upgrade guidance](deployment.md#upgrade-to-102)
and [CVE triage](runtime-image-security.md).

Version **1.0.1** refreshes console typography, monitoring readability and
patched Pingora/compression dependencies. Its [fresh native amd64 validation](benchmarks/v1.0.1.md)
completed 212 fresh-pod trials across all six body sizes, with three clean
confirmations per selected setting. Audited HTML/JSON/CSV, raw and failed trials,
provenance and checksums are retained through documentation hosting. Final-head
CI and repository merge gates apply before tagging and publication. The release
uses the existing tag-title/changelog/SBOM template; no migration is required.

Relayna Gateway uses `vMAJOR.MINOR.PATCH` Git tags. Version **1.0.0** was
[released October 25, 2026](https://github.com/sarattha/relayna-gateway/releases/tag/v1.0.0).
The release attaches the changelog and an SPDX SBOM. The documentation hosts
[versioned evidence](benchmarks/v1.0.0.md), raw and failed trials, checksums and
console screenshots.

The published image is **linux/amd64**:
`ghcr.io/sarattha/relayna-gateway:1.0.0`, with immutable index digest
`sha256:20a17e64b435abac5f8fa41c469969b2d7871af275f8686fa7732cb3f9bf4d21`.
Its signature and provenance identify the tagged merge commit
`e5200b662a7c1a3d085c00f56bf8ed09c1293f88`. The native ARM64 benchmark
used a separate source-built image; it does not imply an ARM64 release image.

The major release combines scalable all-project Usage, HTTP/SSE and WebSocket
monitoring, live gateway capacity, and an expanded operator console.
Read the [console tour](v1.0.0.md), [upgrade guide](deployment.md#upgrade-to-100)
and [monitoring semantics](operations/gateway-monitoring.md). Released v0.1.49
proxy, identity, Usage and budget contracts remain supported.

Every version starting with v0.1.49 requires a full body-admission benchmark
and versioned results before release. See the [benchmark history and release
protocol](benchmarks/index.md). The [v0.1.49 results](benchmarks/v0.1.49.md)
establish the initial six-size native amd64 resource baseline, including memory,
latency, admission outcomes and raw evidence.

Version 1.0.2 has an explicit owner waiver dated 4 November 2026. It does not
claim completion of the usual six-size resource study or change the default
policy for future releases.

Version `0.1.49` excludes Node.js releases affected by CVE-2026-111497 from
build/test tooling and helper containers. npm enforces patched 24.x/26.x
versions, CI selects patched Node before Rust tests that launch the OIDC helper,
and local/test/benchmark images use Node.js 22.23.4. Rebuild and recreate existing
helper containers; no database migration or runtime API change is required. See
[tooling requirements](getting-started.md#install-tools) and
[upgrade guidance](deployment.md#upgrade-to-0149).

Version `0.1.48` fixes caller-owned LiteLLM WebSocket authentication when the
active provider uses a custom credential header. The configured header keeps
its raw/bearer format, and socket handshakes also receive Bearer Authorization
with the same caller key. HTTP and registered-service credentials retain their
existing behavior. Real LiteLLM 1.100.1 and pinned 1.106.0 each passed 16 checks
with a custom-header requirement, native provider socket frames and Sol-only
model restrictions. No migration or new configuration is required. See
[WebSocket credentials](websocket-transport.md#caller-owned-litellm-passthrough)
and [upgrade guidance](deployment.md#upgrade-to-0148).

Version `0.1.47` improves body admission and large-request memory reclamation.
Slots follow retained upload buffers rather than upstream response-header
latency, and the Debian image pins glibc's mmap threshold at 128 KiB. Complete
policy/guardrail checks and byte bounds remain enforced before forwarding;
rewritten-body capacity is checked before budget reservation. Native amd64
validation passed the two-pod controlled matrix and separate burst sweep at
8/16/24/32/64 slots. Defaults stay at eight slots and 512 MiB. See
[operations](operations.md#configuration), [upgrade guidance](deployment.md#upgrade-to-0147),
and the [native amd64 report](https://github.com/sarattha/relayna-gateway/blob/8903a62191d461f12c53d10108b1c880452945eb/internal/test-reports/body-admission-5mib/amd64/README.md).
This patch also includes the WebPKI/root-data updates and WebSocket test timing
fix merged after 0.1.46. No migration or new Redis format is introduced.

Version `0.1.46` adds opt-in HTTP/WebSocket transport for registered services
and caller-owned LiteLLM passthrough, including Realtime and direct Responses
routes. Transport has frame/message, connection, idle and session limits;
LiteLLM retains session governance and accounting. Existing HTTP and Accessa
contracts remain covered. No new SQL migration or Redis format is introduced.
Upgrade all replicas before enabling `access.websocket`; see
[WebSocket transport](websocket-transport.md) and
[deployment](deployment.md#upgrade-to-0146).

Version `0.1.45` adds configurable, opt-in forwarding of verified Accessa user
JWTs and PUT-capable channel provisioning. It fixes header-setting collisions
and conversion controls in service editing, and patches Rustls and Quinn
vulnerabilities. Upgrade all replicas before saving forwarding configuration;
see [Accessa forwarding](accessa-channels.md#verified-user-token-forwarding) and
[deployment](deployment.md#upgrade-to-0145).

Version `0.1.44` restores complete-request admission in Relayna-authenticated
direct mode, requires provider-enforced output maxima, blocks shared batch
lifecycle access and records passthrough service costs beyond the response
prefix. Nested model overrides cannot bypass model policy, and batch policy
checks reuse each distinct model without repeatedly parsing the full body.
There is no new migration or Redis format. Upgrade every replica and review
new request restrictions; see [deployment](deployment.md#upgrade-to-0144) and
[LiteLLM admission](litellm-passthrough.md#output-token-admission).

Version `0.1.43` fixes historical selector attribution, service-price precision
and Foundry connection-pool exhaustion from PR #126. The additive fingerprint
migration has no backfill; unproven historical rule costs stay unchanged.
Service amounts support eight decimal places without changing the ledger.
See [deployment](deployment.md#upgrade-to-0143) and
[service pricing](openapi-service-pricing.md#changing-prices-for-recorded-requests).

Version `0.1.42` fixes small service prices and adds optional historical reporting
cost updates while preserving original budget charges. Startup applies the
additive historical-pricing migration and index. Upgrade all budget readers
before opting in; see [deployment](deployment.md#upgrade-to-0142) and
[service pricing](openapi-service-pricing.md#changing-prices-for-recorded-requests).

Version `0.1.41` strengthens request governance, accounting and resource bounds.
Drain old replicas before changing the Redis accounting writer; recovery after
state loss also requires draining and restarting. See [operations](operations.md#budgets-and-rate-limits).

Version `0.1.40` added independent LiteLLM caller-key authentication and path
deny rules, with additive defaults and Admin UI controls. Upgrade all replicas
before opting in; see [LiteLLM passthrough](litellm-passthrough.md).

Version `0.1.39` added Admin UI 4.0, explicit authentication profiles, editable key
names, corrected Traffic filters and automatic refresh of persisted gateway Entra
settings across replicas. The [illustrated profile guide](operations/authentication-profiles.md)
explains both authentication types and key assignment. Upgrade every replica
before opting in; old binaries cannot read saved profiles. See
[deployment](deployment.md) for migrations, synchronization and rollback.

Azure Foundry is available through **Providers → Create provider → Azure Foundry**.
Connections support workload, managed and client-secret identities, read-only
connection verification, registered agents and project Responses passthrough.
See the [illustrated Foundry guide](azure-foundry.md), including API and streaming
limitations.

Version `0.1.37` added Accessa channel WebSockets, endpoint-specific Entra
requirements, service creation presets and WebSocket/verified-identity diagnostics
in Traffic and Usage. Apply the additive endpoint-access and route-identity
migrations through normal startup; existing routes retain inherited behavior.
Deploy adapter/Router admission support before enabling channel bindings. See
[Accessa channels](accessa-channels.md) for setup, rollout and measurement limits.

Version `0.1.36` makes `POST /embeddings` a LiteLLM alias of
`POST /v1/embeddings`, sharing mode, policy, limits, and usage identity while
preserving the requested path upstream. Explicit registered `/embeddings`
services retain precedence and their legacy policy identity, so linked service
keys continue to work. No database migration is introduced. See
[LiteLLM route precedence](litellm-passthrough.md#route-precedence).

Version `0.1.35` added LiteLLM-reported spend for mapped keys, improved Overview
analytics reliability, and protected show-once credentials from accidental
dismissal. See [Admin portal](admin-portal.md#overview-reliability-and-litellm-reported-spend).

Version `0.1.34` added `unverified_bearer_enabled` for temporary troubleshooting
of gateway-managed requests. Clients keep both headers while Gateway validates
only the Relayna virtual key and suspends Entra verification. Admin Settings
makes the active mode explicit and restores the saved verifier when the option
is cleared. Trusted Apigee headers cannot be combined with it. Native bearer-key,
direct LiteLLM passthrough, portal and owner authentication defaults are unchanged.

Apply the additive false-default auth-settings migration through normal startup.
Existing rows stay disabled. Disable the option before rolling back binaries;
the extra column may remain. See [Entra authentication](entra-id-auth.md#temporarily-pause-verification-while-keeping-both-headers)
for configuration, trust semantics and replica rollout guidance.

It retains the `0.1.26` single-application Entra contract,
Entra-authenticated browser sessions for administrators
and registered owners, exact Owner and Viewer service memberships, scoped
service monitoring APIs, and managed-identity workload bindings. The portal includes
owner incident charts for error rate and P95 latency, validated service-
version observations, all-request filtering and pagination, and exact-service
sanitized request details with optional debug bundles.
The portal confidential client uses certificate-backed PS256
`private_key_jwt`, the production control Ingress exposes `/owner/v1`, and
first-admin bootstrap is bound to tenant, immutable object ID, and email.
Existing operator tokens remain available for emergency access. It retains
endpoint-level failure monitoring, body admission, OpenAPI endpoint billing,
persisted timeout handling, the Admin UI 4.0 shell, policy
governance, provider intelligence, supply-chain hardening, LiteLLM passthrough
and credential mapping, and opt-in Entra ID and Apigee front-door authorization.
See
[Current Feature Highlights](current-features.md),
[Entra Portal and Service-owner Monitoring](operations/entra-portal-and-owner-monitoring.md),
[Entra Integration Requirements](operations/entra-integration-requirements.md),
[OpenAPI Service Pricing](openapi-service-pricing.md),
[Entra ID Auth](entra-id-auth.md),
[Entra Authorization Debug Mode](operations/entra-authorization-debug.md), and
[Apigee Gateway Path](apigee-gateway-path.md) for the feature overview.

## Release Checklist

Local verification and CI/release checks use Rust `1.98.0`, pinned in
`rust-toolchain.toml` and the workflow toolchain actions. Update these pins
together and run the verification stack when upgrading the compiler. This
avoids changing the required lint baseline whenever the stable channel moves.

GitHub CI checks formatting, Clippy, Rust unit and integration tests with
PostgreSQL and Redis, doctests, and Admin UI tests and type checks. It uploads
Rust LCOV and Admin UI coverage reports. The initial workspace Rust line
coverage floor is 94%, and the Admin UI uses its existing 98% thresholds.
Dependency and security checks include Cargo Audit,
Cargo Deny, npm's runtime and build dependency audit, Trivy's filesystem and
runtime image scans, Gitleaks, and Semgrep.

1. Update workspace crate versions.

2. Update `CHANGELOG.md` with release notes.
3. Run the full verification stack:

   ```bash
   python3 scripts/validate-release-metadata.py v1.9.0
   npm run build:admin-ui
   npm test
   npm run typecheck:admin-ui
   npm run test:react:coverage
   make verify
   cargo build --workspace --all-features --locked
   make metadata-check docs-check
   ```

4. Build the release image:

   ```bash
   docker build -t relayna-gateway:1.9.0 .
   ```

5. Commit the final runtime candidate, run the fresh six-size adaptive benchmark
   with at least three fresh-pod trials per confirmed setting, and publish its
   raw evidence and versioned results. Finish the continuous ten-minute
   HTTP/SSE/WebSocket CI check, controlled forwarding-latency comparison, and
   required PR reviews/checks. Extended 24-hour soaks are intentional manual
   runs; they are not CI, PR or release gates.
   Results/documentation commits may follow an unchanged measured runtime.
6. Merge the approved PR only after these gates pass.
7. Optionally run **Release** with `workflow_dispatch` on the candidate branch.
   Use the workspace version or supply a matching tag such as `v1.9.0`. The
   preview runs preflight and CI and saves the checked image and SBOM as a
   workflow artifact.
8. Wait for all required checks on the merged `main` commit to pass. Set
   `verified_commit` to its full SHA and tag that exact commit.

   ```bash
   git tag -a v1.9.0 "$verified_commit" -m "Release v1.9.0"
   git push origin v1.9.0
   ```

The release workflow verifies that the tag points to the default branch and
matches the workspace version and changelog. The versioned benchmark page
must link to the immutable evidence commit. The workflow checks the archived
files against their SHA-256 manifest, validates the six native searches and
their resource caps, and compares the measured runtime and harness inputs to
the tagged source. It retrieves the pinned measured commit when a squash
merge leaves it outside the release ancestry. Results and workflow
documentation can follow the measured runtime commit.

The release runs the same jobs as PR CI. The image job builds the production
`linux/amd64` image with OCI source, revision, and version labels. Both PR and
release CI verify the saved image against the image ID used for compatibility
tests and vulnerability scanning. Docker can report the configuration digest
or the manifest digest. For an OCI archive, CI hashes the manifest and checks
that it references the saved configuration. The release job generates the
SPDX SBOM from that archive and records SHA-256 checksums. The publish job
verifies the archive, stages that image under a `build-<run>-<attempt>` tag in
GHCR, and checks its config digest against the saved image. It signs the
staged digest with Cosign, attaches GitHub provenance, and promotes it to the
version tag. The newest tag in each minor series may also move the minor
alias, and the newest stable release may move `latest`.

If publication fails after staging, rerun the failed jobs to reuse the checked
image archive. A version tag that already resolves to a different image digest
blocks publication.

This example shows the version tag and eligible aliases for `v1.9.0`.

```text
ghcr.io/relayna/relayna-gateway:1.9.0
ghcr.io/relayna/relayna-gateway:1.9
ghcr.io/relayna/relayna-gateway:latest
```

New GHCR packages start private. For anonymous pulls like Studio's, a package
admin sets the Gateway package to **Public** after its first push. If the
package already exists, verify that the Gateway repository has Actions access.
[GitHub package visibility and workflow access](https://docs.github.com/en/packages/learn-github-packages/configuring-a-packages-access-control-and-visibility).

Release artifacts include `CHANGELOG.md` and an SPDX JSON SBOM named
`relayna-gateway-<tag>.spdx.json`, alongside GitHub's automatic source archives.
The GitHub release notes include the pull command with the signed image digest.
Use the Git tag as the release title. Keep benchmark reports, supporting evidence
and screenshots in documentation hosting, outside the release asset list.
Verify image signatures with Cosign against the GHCR image digest published by
the release workflow.

The documentation deployment retrieves the v1.0.0 assets from an immutable
[documentation archive](https://github.com/sarattha/relayna-gateway/tree/e38a6ed887a0e8797650a8d55b4a98187e0242d5),
verifies the original SHA-256 manifest and publishes them with the site. Original
evidence stays outside the application source tree. The interactive report copy
only changes its download links to documentation URLs; the original report and
checksums remain available in the archive.
