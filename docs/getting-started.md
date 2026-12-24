# Getting Started

Choose a first check from the **Gateway repository root**. These steps target
[Gateway v1.13.0](releases.md). Before connecting an existing database,
read the [upgrade and rollback checklist](deployment.md#upgrade-to-1130).
Redacted request and response capture is enabled by default.

| Goal | Start here | What you can verify |
| --- | --- | --- |
| Explore the console without credentials | [Investigate a failed request](operations/investigate-request.md) | Follow a synthetic alert to a specific 403 in the UI and API. |
| Connect a provisioning application | [Use a managed identity](operations/management-client.md) | Match the required application roles to a grant and make the first authorized call. |
| Inspect a completed call | [Request log](operations/request-log.md) | Review the policy and check the request and response using synthetic traffic. |
| Start a real Gateway without a provider | [Run a disposable local Gateway](#run-a-disposable-local-gateway) | Migrations, liveness, PostgreSQL and Redis readiness. |
| Configure a persistent development instance | [Start PostgreSQL](#start-postgresql) | Set up the stores, choose upstreams, then [start Gateway](#run-the-gateway). |
| Submit work to an SDK worker | [Relayna task services](relayna-task-services.md) | Verify acceptance, latest status, terminal result and usage independently. |

## Install Tools

- For Gateway, install Rust through rustup. The checkout pins Rust 1.98.0
  in `rust-toolchain.toml`. Use curl for the probes below.
- For the disposable run, use Bash, OpenSSL and a local Docker engine.
  For your own stores, use PostgreSQL 14+ and Redis 6+.
- For the console preview, UI builds/tests and development OIDC helper, use
  Node.js 24.22.1+ on 24.x or 26.12.1+ on 26.x. The checked-in console is
  embedded in the Rust binary. Building Gateway alone needs no npm install.
- For documentation checks, use Python 3 with `mkdocs-material` installed.

## Run a disposable local Gateway

Use an isolated development machine with loopback ports 22268–22271 free.
This example starts empty stores, generates temporary secrets and runs the
binary with a clean environment. It uses no provider or Studio credentials.
Use a private shell with command tracing off. Stop on any error, including a
port conflict. Never substitute a shared database or Redis instance.

In terminal 1, build from the repository root. Wait for Cargo to finish.

```bash
cargo build --locked -p gateway-api
```

Run this block in the same directory. It removes only the containers it
started when the process exits. Their data is disposable.

```bash
env -i HOME="$HOME" PATH="$PATH" bash <<'GATEWAY'
set -eu
pg=
cache=
cleanup() {
  if [ -n "$cache" ]; then docker stop "$cache" >/dev/null; fi
  if [ -n "$pg" ]; then docker stop "$pg" >/dev/null; fi
}
trap cleanup EXIT
POSTGRES_PASSWORD=$(openssl rand -hex 24)
export POSTGRES_PASSWORD
pg=$(docker run -d --rm -p 127.0.0.1:22268:5432 \
  -e POSTGRES_PASSWORD -e POSTGRES_DB=gateway postgres:16-alpine)
cache=$(docker run -d --rm -p 127.0.0.1:22269:6379 redis:7-alpine)
for attempt in {1..30}; do
  if docker exec "$pg" pg_isready -q -h 127.0.0.1 -U postgres -d gateway &&
     docker exec "$cache" redis-cli ping | grep -q PONG; then break; fi
  if [ "$attempt" = 30 ]; then echo 'Stores did not start' >&2; exit 1; fi
  sleep 1
done
operator=$(openssl rand -hex 32)
export DATABASE_URL="postgres://postgres:$POSTGRES_PASSWORD@127.0.0.1:22268/gateway"
export REDIS_URL=redis://127.0.0.1:22269
export GATEWAY_ADMIN_TOKEN="op_live_$operator"
export GATEWAY_BIND_ADDR=127.0.0.1:22270 GATEWAY_CONTROL_BIND_ADDR=127.0.0.1:22271
export LOG_LEVEL=gateway_api=info,gateway_proxy=info
unset POSTGRES_PASSWORD
target/debug/gateway-api
GATEWAY
```

Wait for the `gateway control API listening` and `gateway Pingora proxy listening`
messages. In terminal 2, from any directory, probe the **control** listener.

```bash
curl -fsS --max-time 5 http://127.0.0.1:22271/admin-ui/healthz
curl -fsS --max-time 5 http://127.0.0.1:22271/admin-ui/readyz
```

Expect HTTP 200 with `{"status":"ok"}` and `{"status":"ready"}`, respectively.
This checks the running Gateway and its two stores. No upstream is configured.
The temporary bootstrap token stays private to the script. Press Ctrl+C in
terminal 1 to stop. For console sign-in and task registration, continue below
with dedicated development stores and an operator token you control.

## Start PostgreSQL

On a running local PostgreSQL server, use a role allowed to create roles and
databases. For **new** local resources, make the Gateway login the database
owner so it can create migration tables. Enter a unique password when prompted.

```bash
createuser --login --pwprompt relayna_gateway
createdb --owner=relayna_gateway relayna_gateway
```

In the shell that will run Gateway, supply `DATABASE_URL` through your local
secret manager using the format
`postgres://relayna_gateway:<encoded-password>@127.0.0.1:5432/relayna_gateway`.
Percent-encode reserved characters in the password. Confirm the target before
starting. Gateway applies bundled SQLx migrations on connection.

## Start Redis

In a separate terminal, start a dedicated local Redis in an empty directory.
If port 6379 belongs to another instance, choose a free port in both commands.

```bash
redis-server --bind 127.0.0.1 --port 6379 --dir "$(mktemp -d)"
```

In the Gateway shell, set the matching URL.

```bash
export REDIS_URL="redis://127.0.0.1:6379"
```

Gateway uses Redis for rate limits and budgets. Startup can rehydrate budget
counters from PostgreSQL. Keep both stores isolated from production.

## Configure Upstream Access

PostgreSQL and Redis are required. Gateway can start with only task services,
or with any combination of configured inference providers.

For portal configuration, [run Gateway](#run-the-gateway) first.
Open **Providers → Add provider** and choose **OpenAI** or **Anthropic**. Save
its origin and API key. Gateway uses the enabled
saved connection for supported routes and picks up changes without a restart.
Only one saved connection per native provider kind can be enabled at a time.
OpenAI-compatible requests use Bearer authentication, and Anthropic requests
use `x-api-key`. Both upstream origins omit the API path.

To supply native connections through deployment configuration:

```bash
export DIRECT_OPENAI_BASE_URL="https://api.openai.com"
export DIRECT_OPENAI_SERVICE_KEY="<OpenAI API key>"
export DIRECT_ANTHROPIC_BASE_URL="https://api.anthropic.com"
export DIRECT_ANTHROPIC_SERVICE_KEY="<Anthropic API key>"
```

Supply the URL and credential for each provider you use. An enabled saved
connection takes precedence over its deployment counterpart. Native OpenAI
supports Chat Completions, Responses, embeddings, and audio transcription
where enabled. Without a saved OpenAI-compatible connection, set
`GATEWAY_PREFER_DIRECT_OPENAI=true` to select it for those routes if both
upstreams have environment configuration. Native Anthropic handles the
Anthropic-compatible routes when its URL and key are configured. Grant
`openai-compatible` or `anthropic` and the applicable routes in the
caller's policy. The legacy `/providers/openai/*` path remains available.
Foundry connections continue to use their registered service routes.

To use LiteLLM, configure both variables or use a saved LiteLLM provider
configuration:

```bash
export LITELLM_BASE_URL="http://127.0.0.1:4000"
export LITELLM_SERVICE_KEY="<LiteLLM service key>"
```

LiteLLM-specific passthrough and UI routes require a LiteLLM upstream.
See [Relayna Task Services](relayna-task-services.md) for task registration
and the global API.

## Connect Relayna Studio

If Relayna Studio is running, point Gateway at the Studio backend export API.
Use the backend URL, not the frontend URL. You can set the connection in Admin
portal Settings after Gateway starts, or provide environment variables as a
startup fallback.

Local example:

```bash
export RELAYNA_STUDIO_BASE_URL="http://127.0.0.1:8000"
```

If the Gateway process runs in Docker and Studio runs on the host:

```bash
export RELAYNA_STUDIO_BASE_URL="http://host.docker.internal:8000"
```

If Studio requires a token for Gateway import:

```bash
export RELAYNA_STUDIO_TOKEN="<Studio import token>"
```

Admin-saved Studio settings override these environment values. Clearing the
persisted base URL in Settings reveals the environment fallback again. Token
values are write-only in Gateway API responses.

Verify Studio exports services before starting Gateway:

```bash
curl -sS "$RELAYNA_STUDIO_BASE_URL/studio/gateway/services"
```

After Gateway starts, verify Gateway can reach Studio:

```bash
curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -X POST \
  http://127.0.0.1:8081/admin-ui/admin/studio/connection/test

curl -sS \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  http://127.0.0.1:8081/admin-ui/admin/studio/services
```

The Gateway response should include mapped services with `studio_service_id`,
`route_pattern`, and `import_request` fields. Open `/admin-ui`, go to Services,
and use `Import from Studio` to register selected services locally.

## Run the Gateway

From the repository root with `DATABASE_URL` and `REDIS_URL` set, choose a
bootstrap method **before** starting. For automation, inject a unique
`GATEWAY_ADMIN_TOKEN` from a secret manager. An unseeded first start prints
a secret. Only use it in a private, unrecorded terminal.

```bash
export GATEWAY_BIND_ADDR="127.0.0.1:8080"
export GATEWAY_CONTROL_BIND_ADDR="127.0.0.1:8081"
export LOG_LEVEL="gateway_api=info,gateway_proxy=info"
cargo run --locked -p gateway-api
```

The first startup creates one operator token. To seed a fresh database with a
known token, set `GATEWAY_ADMIN_TOKEN` to a valid `op_live_...` value before the
first start; Gateway stores only its hash and does not print the raw env token.
Without `GATEWAY_ADMIN_TOKEN`, startup prints a generated raw operator token
once. After an active operator token exists, env changes are ignored; rotate the
token from the Admin portal to change it.

## Verify Local Health

```bash
curl -fsS --max-time 5 http://127.0.0.1:8081/admin-ui/healthz
curl -fsS --max-time 5 http://127.0.0.1:8081/admin-ui/readyz
```

Expect `ok` from liveness and `ready` from readiness. On connection refusal,
check startup, bind addresses and migrations. A `503 not_ready` means a store
check failed. Verify PostgreSQL credentials and Redis reachability before
sending traffic. Use the control port (8081) for these probes and the proxy
port (8080) for application calls.

Open the admin portal at:

```text
http://127.0.0.1:8081/admin-ui
```

For shared access, open **Discover → Projects**, create a project and expand
its **Linked services** count. Choose **Select services**, apply the selection
and choose **Save services**. Use **Create key** on that project to preselect
it. For access limited to one key, choose **Individual** in **Virtual keys**
and use **Select services** there.

For providers, services, projects, policies and keys, follow the
[First-Time Admin Setup Manual](admin-portal.md#first-time-admin-setup-manual).

## Configure Guardrails

Guardrails are optional until a key policy selects them. A fresh database seeds
`pii-redact` in the guardrail catalog as enabled and not default-on, so local
keys continue to behave normally until you opt in.

In the Admin portal:

1. Open **Policies & guardrails** and select `pii-redact`.
2. Set its global `runtime_config`, for example
   `{ "restore_output": true }`.
3. Open **Virtual keys** and create or edit a virtual key.
4. Use the guardrail pickers to select mandatory, optional, and forbidden
   guardrails.
5. After selecting a mandatory or optional guardrail, use the per-key override
   editor to tune that guardrail for this key.

Per-key overrides are shallow-merged over the catalog `runtime_config`.
Overrides must be JSON objects, and they only run when the guardrail is selected
by mandatory, optional, default-on, or client-requested policy. This example
makes `pii-redact` mandatory for one key and disables response placeholder
restore only for that key:

```bash
curl -sS -X POST http://127.0.0.1:8081/admin-ui/admin/keys \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "owner_type": "project",
    "project_id": "<project-id>",
    "expires_at": null,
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
  }'
```

Use the virtual-key authenticated test endpoint to exercise a guardrail without
calling an upstream provider:

```bash
curl -sS \
  -H "Authorization: Bearer rk_live_xxx" \
  -H "Content-Type: application/json" \
  -X POST http://127.0.0.1:8081/admin-ui/v1/guardrails/test \
  -d '{"guardrails":["pii-redact"],"mode":"pre_call","input":{"messages":[{"role":"user","content":"alice@example.com"}]}}'
```

## Create a Non-Expiring Key

In the Admin portal, open **Virtual keys** and select `No expiration` when creating or
editing a virtual key. Through the API, use `expires_at: null` with an explicit
owner type:

```bash
curl -sS -X POST http://127.0.0.1:8081/admin-ui/admin/keys \
  -H "Authorization: Bearer $GATEWAY_OPERATOR_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "owner_type": "project",
    "project_id": "<project-id>",
    "expires_at": null
  }'
```

Use non-expiring keys only for service-to-service workloads that have a separate
rotation and revocation process. Keep their policies narrow and store the raw
key in a secret manager.

## Run Checks

From the repository root with `mkdocs-material` on your PATH, validate the
documentation and repository metadata.

```bash
make docs-check
make metadata-check
```

For runtime and UI changes, follow the
[contributor guide](https://github.com/Relayna/relayna-gateway/blob/main/AGENTS.md)
for the required Rust, dependency and console checks.
