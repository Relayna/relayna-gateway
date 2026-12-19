import asyncio
import os
import runpy
import secrets
import socket
import sys
import uuid
from contextlib import AsyncExitStack, asynccontextmanager
from pathlib import Path

import uvicorn
from fastapi import FastAPI, Response
from redis.asyncio import Redis
from relayna import __version__
from relayna.bridge import (
    EffectBridge,
    HTTPBridge,
    JobBridge,
    JobPending,
    MCPBridge,
    RedisCheckpointStore,
    SSEBridge,
)


@asynccontextmanager
async def serve(app):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        server = uvicorn.Server(
            uvicorn.Config(
                app, ws="websockets-sansio", log_level="error", access_log=False
            )
        )
        async with asyncio.TaskGroup() as tasks:
            tasks.create_task(server.serve(sockets=[sock]))
            try:
                while not server.started:
                    await asyncio.sleep(0.02)
                yield "http://127.0.0.1:" + str(sock.getsockname()[1])
            finally:
                server.should_exit = True


async def suite(backend):
    os.environ["RELAYNA_BACKEND"] = backend
    os.environ["BRIDGE_ACCESS_TOKEN"] = secrets.token_urlsafe()
    print("Bridge SDK", __version__, backend, flush=True)
    app = FastAPI()

    @app.post("/legacy")
    async def legacy(payload: dict):
        if payload["month"] == "slow":
            await asyncio.sleep(6)
        return {"summary": "Report for " + payload["month"]}

    @app.get("/feed")
    async def feed(month: str):
        return Response(
            f"id: 1\nevent: delta\ndata: Report for\n\nid: 2\nevent: delta\ndata:  {month}\n\nevent: done\ndata:\n\n",
            media_type="text/event-stream",
        )

    pending = set()

    async def poll(handle):
        if handle in pending:
            pending.remove(handle)
            return JobPending()
        return "Report for " + handle

    async def submit(args, key):
        pending.add(args["month"])
        return args["month"]

    async def accept(task, args):
        return args == {"month": "2026-11"}

    async def review(request, task, command):
        return request.headers.get("Authorization") == auth and task.startswith(
            request.headers["x-relayna-bridge-principal"] + "."
        )

    dispatches = []

    async def dispatch(args, key):
        dispatches.append(key)
        return "Report for " + args["month"]

    async with asyncio.timeout(180), AsyncExitStack() as stack:
        mcp = await stack.enter_async_context(
            serve(runpy.run_path("examples/bridge_mcp.py")["create_server"]())
        )
        db = await stack.enter_async_context(
            Redis.from_url(os.environ["RELAYNA_REDIS_URL"])
        )
        upstream = await stack.enter_async_context(serve(app))
        cp = dict(
            deployment="demo",
            operation_version="1",
            checkpoints=RedisCheckpointStore(db),
        )
        descriptor = {
            "version": "1.0",
            "title": "Report",
            "input_schema": {
                "type": "object",
                "properties": {"month": {"type": "string"}},
                "required": ["month"],
            },
            "actions": [],
        }

        def opts(name):
            return dict(
                name=name + "-" + uuid.uuid4().hex[:8],
                descriptor=descriptor,
                side_effects="external" if name == "effect" else "read_only",
            )

        bridges = {
            "http": HTTPBridge(
                **opts("http"),
                method="POST",
                url=upstream + "/legacy",
                result_field="summary",
                cancellation=True,
            ),
            "mcp": MCPBridge(**opts("mcp"), server=mcp + "/mcp", tool="monthly"),
            "sse": SSEBridge(**opts("sse"), **cp, url=upstream + "/feed", resume=True),
            "job": JobBridge(
                **opts("job"),
                **cp,
                submit=submit,
                poll=poll,
                idempotent_submit=True,
                poll_interval_ms=250,
            ),
            "effect": EffectBridge(
                **opts("effect"),
                **cp,
                authorize=accept,
                dispatch=dispatch,
                approval_prompt="Approve demo?",
                authorize_interaction=review,
            ),
        }
        import json

        from fastapi import Depends, HTTPException, Request
        from relayna.bridge import status_websocket_router
        from relayna.bridge.tasks import task_server

        auth = "Bearer " + os.environ["BRIDGE_ACCESS_TOKEN"]

        async def check(request: Request):
            if (
                request.headers.get("authorization") != auth
                or "x-caller-oid" in request.headers
            ):
                raise HTTPException(403)

        async def permit(ws, task):
            return (
                ws.headers.get("authorization") == auth
                and ws.headers.get("origin") is None
                and task.startswith(ws.headers["x-relayna-bridge-principal"] + ".")
            )

        async def principal(ctx):
            if ctx.request.headers.get("authorization") == auth:
                return ctx.request.headers.get("x-relayna-bridge-principal")

        server = task_server(
            bridges["http"].service,
            deployment="interop",
            owners=RedisCheckpointStore(db),
            principal=principal,
        )
        origins = {}
        for kind, bridge in bridges.items():
            await stack.enter_async_context(bridge.service)
            await stack.enter_async_context(bridge)
            api = FastAPI()
            api.include_router(bridge.service.router(), dependencies=[Depends(check)])
            if kind in ("http", "sse"):
                api.include_router(
                    status_websocket_router(bridge.service, authorize=permit)
                )
            if kind == "http":
                mcp_app = server.streamable_http_app(json_response=True)
                await stack.enter_async_context(
                    mcp_app.router.lifespan_context(mcp_app)
                )
                api.mount("/", mcp_app)
            origins[kind] = await stack.enter_async_context(serve(api))
        async with asyncio.TaskGroup() as workers:
            for b in bridges.values():
                workers.create_task(b.service.run_forever(b.handle))
            try:
                proc = await asyncio.create_subprocess_exec(
                    sys.executable,
                    "-I",
                    str(Path(__file__).with_name("gw_check.py")),
                    json.dumps(origins),
                    backend,
                )
                result = await proc.wait()
                if not result:
                    assert len(dispatches) == 1
            finally:
                for b in bridges.values():
                    b.service.stop()
    return result


for backend in sys.argv[1:]:
    if asyncio.run(suite(backend)):
        sys.exit(1)
