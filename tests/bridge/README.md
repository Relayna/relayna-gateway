# Gateway and SDK 1.19.0 interop

Use a disposable Linux or macOS host with Docker, Rust, Python 3.13+,
uv and GitHub release access. From the Gateway checkout, build the proxy
and start fresh stores on unused loopback ports. Run in Bash with shell
tracing off. The data and credentials are synthetic. Do not reuse these
trust settings on a network.

```bash
set -eu
cargo build --bin gateway-api
root=$PWD
tmp=$(mktemp -d)
git clone -q --depth 1 --branch sdk-v1.19.0 https://github.com/Relayna/relayna-sdk "$tmp/sdk"
cd "$tmp/sdk"
uv sync --locked --extra dev --extra bridge-mcp --extra spooltail
.venv/bin/relayna-install-spooltail --version 0.1.0

docker run -d --rm --name bridge-test-pg -p 127.0.0.1:27432:5432 \
  -e POSTGRES_HOST_AUTH_METHOD=trust postgres:16-alpine
docker run -d --rm --name bridge-test-control -p 127.0.0.1:27379:6379 redis:7-alpine
docker run -d --rm --name bridge-test-state -p 127.0.0.1:27380:6379 redis:7-alpine
docker run -d --rm --name bridge-test-amqp -p 127.0.0.1:27672:5672 rabbitmq:4-alpine
docker run -d --rm --name bridge-test-spool --platform linux/amd64 \
  -e SPOOLTAIL_GRPC_LISTEN=0.0.0.0:7443 -e SPOOLTAIL_GRPC_TLS=off \
  -e SPOOLTAIL_LISTEN=0.0.0.0:7474 -p 127.0.0.1:27543:7443 -p 127.0.0.1:27574:7474 \
  ghcr.io/relayna/relayna-spooltail:0.1.0
trap 'docker stop bridge-test-{pg,control,state,amqp,spool}' EXIT
# Let RabbitMQ initialize its own cookie before invoking its CLI.
for attempt in {1..60}; do
  docker inspect -f '{{.State.Running}}' bridge-test-amqp | grep -qx true || exit 1
  if docker logs bridge-test-amqp 2>&1 | grep -q 'Server startup complete'; then break; fi
  sleep 2
done
docker exec bridge-test-amqp rabbitmqctl await_startup --timeout 30

export DATABASE_URL=postgres://postgres@127.0.0.1:27432/postgres REDIS_URL=redis://127.0.0.1:27379
export RELAYNA_REDIS_URL=redis://127.0.0.1:27380/0 RELAYNA_AMQP_URL=amqp://127.0.0.1:27672/
export SPOOLTAIL_TARGET=127.0.0.1:27543 SPOOLTAIL_WS_URL=ws://127.0.0.1:27574/ws
export CTL=http://127.0.0.1:28081 PROXY=http://127.0.0.1:28080
export GATEWAY_CONTROL_BIND_ADDR=127.0.0.1:28081 GATEWAY_BIND_ADDR=127.0.0.1:28080
export ADMIN=op_live_$(openssl rand -hex 22)
export GATEWAY_ADMIN_TOKEN=$ADMIN LITELLM_BASE_URL=http://127.0.0.1:29999 LITELLM_SERVICE_KEY=$(openssl rand -hex 20)
export ENTRA_AUTH_ENABLED=true ENTRA_TENANT_ID=demo ENTRA_APPLICATION_ID=api://bridge
export ENTRA_ISSUER=http://127.0.0.1:29998/oauth ENTRA_OIDC_DISCOVERY_URL=http://127.0.0.1:29998/oauth
export ENTRA_REQUIRED_SCOPE=invoke ENTRA_RELAYNA_KEY_HEADER=X-Relayna-Key
export APIGEE_TRUSTED_HEADER_ENABLED=true APIGEE_TRUSTED_HEADER_SECRET=$(openssl rand -hex 32)
LOG_LEVEL=error "$root/target/debug/gateway-api" &
gateway=$!
trap 'kill -INT "$gateway" || true; docker stop bridge-test-{pg,control,state,amqp,spool}' EXIT
until curl -s -o /dev/null "$CTL/health"; do kill -0 "$gateway"; sleep 1; done
.venv/bin/python -I "$root/tests/bridge/sdk_demo.py" rabbitmq_redis spooltail
```

The client signs test identities as the trusted front door. The SDK HTTP
worker has portable HTTP, SSE, a WebSocket subscriber and the MCP Tasks
app on one origin. The separate MCPBridge calls an upstream tool.
The HTTP worker checks the service credential. Its SDK Tasks callback
also resolves the Gateway principal on every call. Remove the temporary
SDK checkout after the test.
