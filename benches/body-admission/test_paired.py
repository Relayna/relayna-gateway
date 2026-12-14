"""Regression cases for the equal-work diagnostic."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import benchmark
import paired


class PairedTests(unittest.TestCase):
    def test_reject_incompatible_arguments_before_setup(self):
        digest = "example/gateway@sha256:" + "b" * 64
        for options in [[""], ["latest"], [digest, "--slots", "8"], [digest, "--repetitions", "2"],
                        [digest, "--body-mib", "80"], [digest, "--body-mib", "5", "10"]]:
            with self.subTest(options=options), contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                benchmark.main(["run", "--build", "--output", "unused", "--body-mib", "5", "--paired-baseline", *options])

    def test_mismatched_work_is_never_counted_as_an_improvement(self):
        for bad in [dict(status=503), dict(verified=False), dict(body_bytes=1),
                    dict(ms=float("nan")), dict(pod="b")]:
            results = [dict(pod=pod, status=200, verified=True, body_bytes=100, ms=5, upload_ms=2)
                       for pod in ("a", "b") for _ in range(paired.SLOTS * paired.BURSTS)]
            data = dict(results=results, verified_requests=len(results), body_bytes=100, body_sha256="digest")
            paired.validate(data, ["a", "b"], 100)
            results[0].update(bad)
            with self.assertRaises(ValueError):
                paired.validate(data, ["a", "b"], 100)

    def test_restart_or_missing_peak_fails_closed(self):
        bench = Mock()
        for restart, counters in [(1, ""), (0, "oom_kill 1"), (0, "oom_kill 0\nrss_peak 1\ncgroup_peak 0")]:
            pod = dict(metadata=dict(name="a"), status=dict(containerStatuses=[
                dict(ready=True, restartCount=restart, imageID="sha256:test")]), spec=dict(containers=[dict(image="gw")]))
            bench.kube.side_effect = [Mock(stdout=json.dumps(dict(items=[pod]))), Mock(stdout=counters)]
            with self.assertRaises(ValueError):
                paired.memory(bench, ["a"], "gw")

    def test_fresh_arms_alternate_and_aggregate_after_verification(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(paired, "Benchmark") as factory, \
                patch.object(paired, "BURSTS", 2), patch.object(paired, "memory") as memory, \
                patch.object(paired, "guardrail_calls", side_effect=range(0, 34 * 7, 34)):
            output = Path(tmp)
            bench = factory.return_value
            bench.gateways.side_effect = [[dict(name=f"{i}-{j}", ip=str(j)) for j in range(2)] for i in range(19)]
            memory.return_value = {"a": dict(rss_peak=paired.MIB, cgroup_peak=paired.MIB * 2)}
            times = iter([10, 8, 7, 10, 90, 12] * 3)

            def fake_driver(*args, **kwargs):
                if "stdout" not in kwargs:
                    return
                config = json.loads(args[-1])
                n = next(times)
                size = json.loads(args[4].split("=", 1)[1])[0]["bytes"]
                results = [dict(pod=p["name"], body_bytes=size, verified=True, status=200, ms=n, upload_ms=1)
                           for p in config["pods"] for _ in range(config["concurrent_per_pod"] * config["bursts"])]
                json.dump(dict(body_bytes=size, body_sha256=str(size), results=results, verified_requests=len(results),
                               elapsed_ms=n, success_latency_ms=dict(p50=n, p95=n, p99=n),
                               upload_latency_ms=dict(p95=1), success_ttfb_ms=dict(p95=n)), kwargs["stdout"])

            bench.kube.side_effect = fake_driver
            paired.measure("unused", output, "new", "old", 5, 3)
            report = json.loads((output / "paired.json").read_text())
            self.assertEqual([call.args[-1] for call in memory.call_args_list], ["old", "new", "new", "old", "old", "new"] * 3)
            self.assertEqual(report["profiles"][str(paired.MIB)]["verified_pre_calls"], 34 * 6)
            for profile in report["profiles"].values():
                medians = profile["medians"]
                self.assertEqual(medians["baseline"]["p95_ms"], 10)
                self.assertEqual(medians["candidate"]["verified"], 96)
                self.assertAlmostEqual(medians["percent_change"]["p95_ms"], -20)
