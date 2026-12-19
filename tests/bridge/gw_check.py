import base64
import hmac
import json
import os
import sys
import time
import uuid
from urllib.parse import urlencode

import httpx
from websockets.exceptions import InvalidStatus
from websockets.sync.client import connect


class Client(httpx.Client):
    def send(self, *args, **kw):
        for _ in range(12):
            r = super().send(*args, **kw)
            if r.status_code != 503 or "authentication_overloaded" not in r.text:
                return r
            time.sleep(1)
        return r


base = json.loads(sys.argv[1])
backend = sys.argv[2]
tag = uuid.uuid4().hex[:8]
secret = os.environ["BRIDGE_ACCESS_TOKEN"]
ctl = Client(
    base_url=os.environ["CTL"] + "/admin-ui/admin/",
    headers={"Authorization": "Bearer " + os.environ["ADMIN"]},
    trust_env=False,
    timeout=15,
)


def required(req, code=None):
    if (code and req.status_code != code) or not req.is_success:
        print(req.request.method, req.status_code, flush=True)
        raise RuntimeError("unexpected response")
    return req.json()


def post(path, **body):
    return required(ctl.post(path, json=body))


project = post("projects", name="interop-" + tag)["id"]
names = {}


def service(label, origin, access):
    name = "br-" + label + "-" + tag
    response = ctl.post(
        "services",
        json=dict(
            name=name,
            project_id=project,
            route_pattern="/services/" + name + "/*",
            upstream_base_url=origin,
            credential=secret,
            access=access,
            allowed_methods=["GET", "POST"],
            cost_mode="none",
            timeout_ms=30000,
        ),
    )
    required(response)
    names[label] = name


kinds = ["http", "mcp", "sse", "job", "effect"]
for k in kinds:
    bridge = {}
    if k in ("http", "sse"):
        bridge["websocket"] = {}
    if k == "http":
        bridge["mcp_tasks"] = True
    service(
        k,
        base[k],
        {
            "relayna_tasks": True,
            "relayna_bridge": bridge,
            "entra": {"required_scopes": ["invoke"], "allow_apigee": True},
        },
    )
# A legacy editor cannot silently drop ownership on a live origin.
assert (
    ctl.patch(
        "services/" + names["http"], json={"access": {"relayna_tasks": True}}
    ).status_code
    == 400
)
policy = dict(
    allowed_routes=["/services/*"],
    allowed_providers=["internal-service"],
    allow_streaming=True,
    allow_tools=True,
    allowed_services=list(names.values()),
)
post(
    "policy-layers",
    kind="project",
    scope_id=project,
    policy=policy,
    guardrail_policy={},
)
key = post(
    "keys",
    owner_type="project",
    project_id=project,
    service_names=list(names.values()),
    expires_at=None,
    policy=policy,
    guardrail_policy={},
)["raw_key"]


def identity(user="reader", tenant="demo", age=600):
    def enc(b):
        return base64.urlsafe_b64encode(b).decode().rstrip("=")

    claims = dict(
        audiences=["api://bridge"],
        tenant_id=tenant,
        object_id=user,
        expires_at=int(time.time()) + age,
        scopes=["invoke"],
        roles=[],
        groups=[],
        source="jwt",
        token_version="2.0",
    )
    encoded = enc(json.dumps(claims).encode())
    signature = enc(
        hmac.digest(
            os.environ["APIGEE_TRUSTED_HEADER_SECRET"].encode(),
            encoded.encode(),
            "sha256",
        )
    )
    return {
        "x-relayna-key": key,
        "x-apigee-entra-identity": encoded,
        "x-apigee-entra-signature": signature,
        "x-caller-oid": "forged",
        "x-relayna-bridge-principal": "forged",
    }


auth = identity()
principals = {}


client = Client(base_url=os.environ["PROXY"], headers=auth, trust_env=False, timeout=14)


def poll(task, wanted):
    for _ in range(60):
        r = client.get("/v1/tasks/" + task)
        if r.status_code != 404:
            e = required(r)["event"]
            if e["status"] == wanted:
                return e
            if e["status"] == "failed":
                raise AssertionError(e)
        time.sleep(0.1)
    raise TimeoutError((task, wanted))


def submit(kind, month="2026-11"):
    name = names[kind]
    task = principals[kind] + "." + uuid.uuid4().hex
    res = required(
        client.post(
            "/v1/tasks",
            params={"service": name},
            json={"task_id": task, "payload": {"month": month}},
        ),
        202,
    )
    assert res["task_id"] == task
    return task


assert ctl.post("services/no-such-service/bridge/preview").status_code == 404
for k in kinds:
    name = names[k]
    prefix = "/services/" + name
    assert httpx.get(
        os.environ["PROXY"] + prefix + "/relayna/capabilities", trust_env=False
    ).status_code in (401, 403)
    url = "services/" + name + "/bridge/preview"
    assert httpx.post(str(ctl.base_url) + url, trust_env=False).status_code in (
        401,
        403,
    )
    checked = ctl.post(url)
    assert "no-store" in checked.headers["cache-control"]
    preview = required(checked)
    assert preview["backend"] == backend and preview["history"]
    assert preview["mcp_eligible"] == (k == "http")
    discovery = client.get(prefix + "/relayna/capabilities")
    profile = required(discovery)["service_profile"]
    principals[k] = discovery.headers["x-relayna-task-prefix"]
    assert principals[k].startswith(name + "~")
    assert profile["backend"] == backend
    task = submit(k)
    g = "/v1/tasks/" + task
    if k == "http":
        for denied in [identity(tenant="other"), identity(user=None), identity(age=-5)]:
            assert client.get(
                g + "/history", params={"after": "cursor"}, headers=denied
            ).status_code in (401, 403)
        assert client.post(g + "/cancel?mode=hard").status_code == 404
        assert (
            client.post(
                prefix + "/tasks",
                json={"task_id": task, "payload": {"month": "2026-11"}},
            ).status_code
            == 202
        )
        assert (
            client.post(
                prefix + "/tasks",
                headers=identity("another"),
                json={"task_id": task, "payload": {"month": "2026-11"}},
            ).status_code
            == 403
        )
        assert (
            client.post(
                prefix + "/mcp",
                headers={"mcp-method": "unknown", "mcp-protocol-version": "2026-07-28"},
                json={},
            ).status_code
            == 404
        )
        assert (
            client.post(
                prefix + "/mcp",
                headers={
                    "mcp-method": "tasks/get",
                    "mcp-protocol-version": "2026-07-28",
                },
                json={"method": "tasks/cancel", "jsonrpc": "2.0"},
            ).status_code
            == 400
        )
    if k == "effect":
        event = poll(task, "waiting_for_approval")
        q = event["meta"]["interaction"]
        command = dict(
            interaction_id=uuid.uuid4().hex,
            action="approve",
            expected_revision=q["revision"],
            question_id=q["question"]["id"],
            input={"approved": True},
        )
        path = g + "/interactions"
        assert (
            client.post(path, json=command, headers=identity("another")).status_code
            == 403
        )
        assert (
            client.post(path, json={**command, "expected_revision": 1}).status_code
            == 422
        )
        assert (
            client.post(path, json={**command, "expected_revision": None}).status_code
            == 422
        )
        receipt = required(client.post(path, json=command), 202)
        assert receipt["status"] == "received"
        retry = client.post(path, json=command)
        if retry.status_code == 202:
            assert retry.json() == receipt
        else:
            # The worker can seal its feedback journal before the retry.
            assert retry.status_code in (409, 410), retry.status_code
    done = poll(task, "completed")
    if k == "http":
        assert ctl.get(f"services/{name}/tasks/{task}").status_code == 200
    assert done["result"]["text"] == "Report for 2026-11"
    hist = required(client.get(g + "/history"))["events"]
    assert hist[-1] == done and len(hist) >= 2
    after = hist[0]["event_id"]
    assert (
        required(client.get(g + "/history", params={"after": after}))["events"]
        == hist[1:]
    )
    assert (
        required(client.get(g + "/result"))["result"]["text"] == done["result"]["text"]
    )
    sse = client.get(
        g + "/events", headers={"Accept": "text/event-stream", "Last-Event-ID": after}
    )
    assert sse.status_code == 200, (sse.status_code, sse.text[:140])
    events = [
        json.loads(line[6:])
        for line in sse.text.splitlines()
        if line.startswith("data: ") and "task_id" in line
    ]
    assert events == hist[1:], (len(events), len(hist))
    print(
        backend,
        k,
        profile["mode"],
        "discovery submit status history result SSE resume PASS",
        flush=True,
    )
    for path in [
        g,
        g + "/usage",
        g + "/history",
        g + "/events",
        g + "/result",
        prefix + "/status/" + task,
    ]:
        assert client.get(path, headers=identity("another")).status_code == 403
    assert client.post(g + "/cancel", headers=identity("another")).status_code == 403
    if k in ("http", "sse"):
        wsbase = (
            os.environ["PROXY"].replace("http://", "ws://") + prefix + "/ws/" + task
        )
        for url, caller in [
            (wsbase, identity("another")),
            (wsbase + "?after=other", identity(age=-1)),
            (wsbase + "?after=1&after=2", auth),
            (wsbase.replace("/ws/", "/events/"), auth),
        ]:
            try:
                with connect(
                    url, additional_headers=caller, proxy=None, open_timeout=6
                ):
                    raise AssertionError("unauthorized subscription")
            except InvalidStatus as exc:
                assert exc.response.status_code in (401, 403, 404)
        with connect(
            wsbase + "?" + urlencode({"after": after}),
            additional_headers=auth,
            proxy=None,
            open_timeout=6,
        ) as ws:
            data = [json.loads(ws.recv(timeout=5)) for _ in range(len(hist))]
            assert (
                data[0]["event"] == "ready"
                and [m["data"] for m in data[1:]] == hist[1:]
            )
        print(backend, k, "WS replay PASS", flush=True)
task = submit("http", "slow")
poll(task, "running")
required(client.post("/v1/tasks/" + task + "/cancel"), 202)
poll(task, "cancelled")
print(backend, "cancel PASS", flush=True)


def rpc(method, who=auth, **params):
    meta = {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "report-reader", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {
            "extensions": {"io.modelcontextprotocol/tasks": {}}
        },
    }
    headers = {
        **who,
        "MCP-Protocol-Version": "2026-07-28",
        "MCP-Method": method,
        "Accept": "application/json, text/event-stream",
    }
    if method == "tools/call":
        headers["MCP-Name"] = params["name"]
    return required(
        client.post(
            "/services/" + names["http"] + "/mcp",
            headers=headers,
            json={
                "jsonrpc": "2.0",
                "id": 1,
                "method": method,
                "params": {"_meta": meta, **params},
            },
        )
    )


assert (
    "io.modelcontextprotocol/tasks"
    in rpc("server/discover")["result"]["capabilities"]["extensions"]
)
tool = rpc("tools/list")["result"]["tools"][0]["name"]
state = rpc("tools/call", name=tool, arguments={"month": "2026-11"})["result"]
task = state["taskId"]
for action in ("tasks/get", "tasks/cancel"):
    assert "error" in rpc(action, identity("another"), taskId=task)
for _ in range(50):
    state = rpc("tasks/get", taskId=task)["result"]
    if state["status"] == "completed":
        break
    time.sleep(0.1)
assert state["result"]["content"][0]["text"] == "Report for 2026-11"
print(backend, "MCP Tasks PASS", flush=True)


declined = submit("effect")
question = poll(declined, "waiting_for_approval")["meta"]["interaction"]["question"]
required(
    client.post(
        "/v1/tasks/" + declined + "/interactions",
        json=dict(
            interaction_id=uuid.uuid4().hex,
            question_id=question["id"],
            expected_revision=0,
            action="approve",
            input={"approved": False},
        ),
    ),
    202,
)
assert poll(declined, "failed")["meta"]["bridge"]["code"] == "approval_denied"


def diagnostics(kind):
    rows = required(
        ctl.get("traffic/history", params={"service": names[kind], "limit": 200})
    )
    evidence = [
        r["diagnostics"]["bridge"] for r in rows if "bridge" in r["diagnostics"]
    ]
    assert evidence
    assert any(
        e["upstream_headers_ms"] is not None and e["gateway_retries"] == 0
        for e in evidence
    )
    assert all(
        r["diagnostics"].get("entra") is None
        or not r["diagnostics"]["entra"].get("object_id")
        for r in rows
    )
    for hidden in (principals[kind], secret, "2026-11", "forged"):
        assert hidden not in json.dumps(evidence)
    return evidence


assert {e["transport"] for e in diagnostics("http")} == {
    "websocket",
    "http",
    "sse",
    "mcp_tasks",
}
assert any(e["poll_events"] for e in diagnostics("job"))
assert any(e["stream_sequence"] == 2 for e in diagnostics("sse"))
assert any(e["approval"] == "applied" for e in diagnostics("effect"))
assert any(e["approval"] == "denied" for e in diagnostics("effect"))
print(backend, "Bridge Traffic evidence PASS", flush=True)
