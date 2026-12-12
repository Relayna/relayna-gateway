"""Focused harness checks; no Gateway, network, credentials or disk writes."""
import asyncio
from collections import Counter
import json
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import AsyncMock, patch

import soak


class PerformanceTests(unittest.IsolatedAsyncioTestCase):
    def test_payload_sizes_and_empty_or_sparse_latency(self):
        self.assertEqual(soak.http_payloads("sample", False), [{"synthetic": "sample"}])
        bodies = soak.http_payloads("sample", True)
        self.assertEqual([len(json.dumps(b).encode()) for b in bodies[1:]], [8192, 262144])
        self.assertEqual(soak.latency_summary(Counter()),
                         {"samples": 0, "p50_ms": None, "p95_ms": None, "p99_ms": None})
        self.assertEqual(soak.latency_summary(Counter({42: 5, 1: 50, 9: 45})),
                         {"samples": 100, "p50_ms": 1, "p95_ms": 9, "p99_ms": 42})

    def subject(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        args = SimpleNamespace(proxy=["http://localhost"], output=directory.name + "/data",
                               workers=1, http_rate=10, mixed_http=True, sse_interval=0)
        subject = soak.Soak(args, "test-only")
        self.addCleanup(subject.evidence.close)
        subject.prefix, subject.key = "/test", "test-only"
        return subject

    async def test_http_success_and_denial_have_separate_distributions(self):
        subject = self.subject()
        responses = [SimpleNamespace(status=200, body=AsyncMock(return_value=b'{"ok":true}'), close=AsyncMock()),
                     SimpleNamespace(status=503, body=AsyncMock(return_value=b'{"error":{"code":"gateway_overloaded"}}'),
                                     close=AsyncMock(side_effect=subject.stop.set))]
        with patch.object(soak, "request", AsyncMock(side_effect=responses)), patch.object(asyncio, "sleep", AsyncMock()):
            await subject.http_worker(0, 0)
        report = subject.performance(2)
        self.assertEqual(report["http_success_per_second"], .5)
        self.assertEqual(report["latency"]["http_success"]["samples"], 1)
        self.assertEqual(report["latency"]["http_denial"]["samples"], 1)
        self.assertEqual(report["http_success_by_bytes"]["8192"]["samples"], 0)
        subject.check_private(report)

    async def test_first_token_requires_a_complete_event_and_successful_stream(self):
        subject = self.subject()
        async def chunks():
            yield b'data: {"choices":[{"delta":{"cont'
            yield b'ent":"synthetic"}}]}\n\n'
            yield b'data: [DONE]\n\n'

        async def incomplete():
            yield b'data: {"choices":[{"delta":{"content":"synthetic"}}]}\n\n'

        responses = [SimpleNamespace(status=200, chunks=chunks, close=AsyncMock()),
                     SimpleNamespace(status=200, chunks=incomplete, close=AsyncMock(side_effect=subject.stop.set))]
        with patch.object(soak, "request", AsyncMock(side_effect=responses)), \
                patch.object(soak, "time", SimpleNamespace(monotonic=iter([1, 1.125, 2, 3, 3.25, 4]).__next__)):
            await subject.sse_worker(0)
        latencies = subject.performance(3)["latency"]
        self.assertEqual(latencies["sse_first_token"]["samples"], 1)
        self.assertEqual(latencies["sse_first_token"]["p95_ms"], 125)
        self.assertEqual(latencies["sse_complete"]["p95_ms"], 1000)
        self.assertEqual(subject.counts[0]["sse_failure"], 1)


class SocketRenewalTests(unittest.IsolatedAsyncioTestCase):
    def subject(self):
        value = soak.Soak.__new__(soak.Soak)
        value.args = SimpleNamespace(proxy=["http://127.0.0.1:1", "http://127.0.0.1:2"])
        value.run_id, value.prefix, value.key = "fixture", "/services/fixture", "fixture-key"
        value.secrets = [value.key]
        value.sample_lock = asyncio.Lock()
        value.socket_ids = ["old-0", "old-1"]
        value.instances = ["process-0", "process-1"]
        value.progress, value.counts = [8, 9], [Counter(), Counter()]
        value._sample = AsyncMock()

        async def terminal(request_id):
            return {"request_id": request_id, "client_status": 101,
                    "completed_at": "2026-10-25T00:00:00Z",
                    "diagnostics": {"instance_id": "process-" + request_id[-1],
                                    "outcome": "completed", "websocket": {"client_frames": 8}}}
        value.terminal = AsyncMock(side_effect=terminal)
        return value

    async def test_renewal_preserves_retired_evidence_and_serializes_sampling(self):
        value = self.subject()
        retired, sockets = [], [object(), object()]
        original = list(sockets)
        replacements = [object(), object()]
        terminal_entered, release_terminal = asyncio.Event(), asyncio.Event()
        original_terminal = value.terminal.side_effect

        async def terminal(request_id):
            if request_id == "old-0":
                terminal_entered.set()
                await release_terminal.wait()
            return await original_terminal(request_id)

        value.terminal.side_effect = terminal
        with patch.object(soak, "websocket", AsyncMock(side_effect=replacements)) as opened, \
                patch.object(soak, "probe", AsyncMock()) as probed, \
                patch.object(soak, "close_socket", AsyncMock()) as closed:
            renewal = asyncio.create_task(value.renew_sockets(sockets, retired))
            await asyncio.wait_for(terminal_entered.wait(), 1)
            sampling = asyncio.create_task(value.sample("load"))
            await asyncio.sleep(0)
            value._sample.assert_not_awaited()
            self.assertFalse(sampling.done(), "sampling must not inspect a half-swapped socket pair")
            release_terminal.set()
            await asyncio.wait_for(asyncio.gather(renewal, sampling), 5)
            self.assertEqual(opened.await_count, 2)
            self.assertEqual(probed.await_count, 2)
            self.assertEqual([call.args[0] for call in closed.await_args_list], original)
        self.assertEqual(sockets, replacements)
        self.assertEqual([row["request_id"] for row in retired], ["old-0", "old-1"])
        self.assertTrue(all(row["kind"] == "websocket_renewed" for row in retired))
        self.assertEqual(value.socket_ids, ["soak-fixture-renewed-0-1", "soak-fixture-renewed-1-1"])
        self.assertEqual(value.progress, [0, 0])
        self.assertEqual([row["socket_renewals"] for row in value.counts], [1, 1])
        self.assertEqual(value._sample.await_count, 2)

    async def test_invalid_terminal_closes_replacement_and_does_not_hide_failure(self):
        value = self.subject()
        value.terminal = AsyncMock(return_value={"completed_at": None, "diagnostics": {}})
        sockets, replacement = [object(), object()], object()
        original = list(sockets)
        retired = []
        with patch.object(soak, "websocket", AsyncMock(return_value=replacement)), \
                patch.object(soak, "probe", AsyncMock()), \
                patch.object(soak, "close_socket", AsyncMock()) as closed:
            with self.assertRaisesRegex(soak.ProtocolError, "renewed_socket_terminal_invalid"):
                await value.renew_sockets(sockets, retired)
            self.assertEqual([call.args[0] for call in closed.await_args_list], [original[0], replacement])
        self.assertEqual(sockets, original)
        self.assertEqual(retired, [])
        self.assertEqual(value.counts[0]["socket_renewals"], 0)
        value._sample.assert_not_awaited()

    async def test_cancelled_probe_closes_new_socket_without_retiring_old_one(self):
        value = self.subject()
        sockets, replacement = [object(), object()], object()
        with patch.object(soak, "websocket", AsyncMock(return_value=replacement)), \
                patch.object(soak, "probe", AsyncMock(side_effect=asyncio.CancelledError)), \
                patch.object(soak, "close_socket", AsyncMock()) as closed:
            with self.assertRaises(asyncio.CancelledError):
                await value.renew_sockets(sockets, [])
            closed.assert_awaited_once_with(replacement)
        value.terminal.assert_not_awaited()


if __name__ == "__main__":
    unittest.main()
