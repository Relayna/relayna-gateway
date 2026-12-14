"""Compare fully verified bursts on fresh pods with alternating image order."""

import json
import math
from statistics import median
import subprocess

from capacity_report import write_json
from run import Benchmark, SAMPLER_TOOL, parser_for_run

MIB = 1024 * 1024
SLOTS = 8
BURSTS = 16
# Both peaks cover the entire lifetime of a fresh container, including warmup.
# Read counters after the driver finishes so sampling cannot stall uploads.
COUNTERS = r"""
set -e
B=/benchmark-tools/busybox
$B awk '/^VmHWM:/ {print "rss_peak", $2 * 1024}' /proc/1/status
echo cgroup_peak "$($B cat /sys/fs/cgroup/memory.peak)"
echo current "$($B cat /sys/fs/cgroup/memory.current)"
$B awk '/^(anon|file|kernel|sock) /' /sys/fs/cgroup/memory.stat
$B awk '/^(usage_usec|throttled_usec) /' /sys/fs/cgroup/cpu.stat
$B awk '/^oom_kill /' /sys/fs/cgroup/memory.events
"""


def order(pair):
    return ("baseline", "candidate") if pair % 2 == 0 else ("candidate", "baseline")


def validate(data, pods, body_bytes):
    expected = BURSTS * SLOTS
    results = data["results"]
    if (len(pods) != 2 or len(set(pods)) != 2 or len(results) != 2 * expected
            or data["verified_requests"] != len(results) or data["body_bytes"] != body_bytes
            or not data["body_sha256"] or any(sum(r["pod"] == p for r in results) != expected for p in pods)
            or any(r["status"] != 200 or not r["verified"] or r["body_bytes"] != body_bytes
                   or not math.isfinite(r["upload_ms"]) or not math.isfinite(r["ms"]) or r["ms"] <= 0 for r in results)):
        raise ValueError("paired trial requires identical, fully verified work on both pods")


def memory(bench, pods, image):
    items = json.loads(bench.kube("get", "pods", "-l", "app=gateway", "-o", "json", capture_output=True).stdout)["items"]
    snapshots = {}
    for item in items:
        name = item["metadata"]["name"]
        state = item["status"]["containerStatuses"][0]
        if (name not in pods or not state["ready"] or state["restartCount"]
                or item["spec"]["containers"][0]["image"] != image):
            raise ValueError("Gateway image, pod identity or restart count changed")
        raw = bench.kube("exec", name, "-c", "gateway", "--", SAMPLER_TOOL, "sh", "-c", COUNTERS,
                         capture_output=True, timeout=30).stdout
        values = {key: int(value) for key, value in map(str.split, raw.splitlines())}
        if values["oom_kill"] or min(values["rss_peak"], values["cgroup_peak"]) <= 0:
            raise ValueError("incomplete memory observation or OOM")
        snapshots[name] = dict(values, image_id=state["imageID"])
    if set(snapshots) != set(pods):
        raise ValueError("missing Gateway pod")
    return snapshots


def summary(rows):
    metrics = ("p50_ms", "p95_ms", "p99_ms", "upload_p95_ms", "ttfb_p95_ms", "elapsed_ms", "rss_peak_mib", "cgroup_peak_mib")
    result = {}
    for arm in ("baseline", "candidate"):
        selected = [row for row in rows if row["arm"] == arm]
        result[arm] = {key: median(r[key] for r in selected) for key in metrics}
        result[arm]["verified"] = sum(r["verified"] for r in selected)
    result["percent_change"] = {
        key: 100 * (result["candidate"][key] / result["baseline"][key] - 1) for key in metrics
    }
    return result


def guardrail_calls(bench):
    query = ("SELECT count(*) FROM guardrail_execution_events "
             "WHERE guardrail_name = 'pii-redact' AND mode = 'pre_call'")
    return int(bench.kube("exec", "deployment/postgres", "--", "psql", "-U", "benchmark", "-Atc", query,
                          capture_output=True, timeout=30).stdout)


def measure(kubeconfig, output, image, baseline, size, repetitions):
    args = parser_for_run().parse_args([
        "--kubeconfig", str(kubeconfig), "--image", baseline, "--label", "paired",
        "--output", str(output), "--source-commit", "see run.json", "--body-mib", str(size),
        "--memory-limit-mib", "1024", "--delay-ms", "0", "--client-deadline-ms", "30000",
    ])
    bench = Benchmark(args)
    bench.setup()
    # Seed separately so token creation never contributes to either memory peak.
    pods = bench.gateways(SLOTS)
    bench.kube("exec", "deployment/driver", "--", "node", "/bench/workload.mjs", "seed",
               f"http://{pods[0]['ip']}:8081", capture_output=True, timeout=60)
    arms = {"baseline": baseline, "candidate": image}
    report = {"bursts": BURSTS, "slots_per_pod": SLOTS, "mock_delay_ms": 0, "profiles": {}}
    seen = {pod["name"] for pod in pods}
    for body_bytes, guarded in ((128 * 1024, False), (size * MIB, False), (MIB, True)):
        if guarded:
            # The third profile uses a separate key and a fixed 1 MiB string
            # with no matches. Verify that pre-call redaction actually ran.
            bench.kube("exec", "deployment/driver", "--", "env", "BENCH_PII=1",
                       "node", "/bench/workload.mjs", "seed", f"http://{pods[0]['ip']}:8081",
                       capture_output=True, timeout=60)
            calls = guardrail_calls(bench)
        rows = []
        profile = {"trials": rows, "guardrail": "pii-redact" if guarded else None}
        report["profiles"][body_bytes] = profile
        mix = json.dumps([{"bytes": body_bytes, "weight": 1}])
        for pair in range(repetitions):
            for arm in order(pair):
                args.image = arms[arm]
                pods = bench.gateways(SLOTS)
                names = [pod["name"] for pod in pods]
                if seen.intersection(names):
                    raise ValueError("paired measurements require fresh pods")
                seen.update(names)
                config = dict(pods=pods, concurrent_per_pod=SLOTS, bursts=BURSTS)
                path = output / f"{body_bytes}-{pair + 1}-{arm}.json"
                with path.open("x") as stream:
                    bench.kube("exec", "deployment/driver", "--", "env", f"BENCH_BODY_MIX={mix}",
                               "node", "/bench/workload.mjs", json.dumps(config), stdout=stream,
                               stderr=subprocess.DEVNULL, timeout=300)
                data = json.loads(path.read_text())
                validate(data, names, body_bytes)
                if profile.setdefault("sha256", data["body_sha256"]) != data["body_sha256"]:
                    raise ValueError("paired payload changed")
                snapshots = memory(bench, names, args.image)
                if guarded:
                    total = guardrail_calls(bench)
                    if total - calls != data["verified_requests"] + len(pods):
                        raise ValueError("missing pre-call redaction events, including warmups")
                    profile["verified_pre_calls"] = profile.get("verified_pre_calls", 0) + total - calls
                    calls = total
                rows.append(dict(pair=pair + 1, arm=arm, pods=snapshots, verified=data["verified_requests"],
                                 elapsed_ms=data["elapsed_ms"], upload_p95_ms=data["upload_latency_ms"]["p95"],
                                 ttfb_p95_ms=data["success_ttfb_ms"]["p95"],
                                 **{p + "_ms": data["success_latency_ms"][p] for p in ("p50", "p95", "p99")},
                                 **{k + "_mib": max(v[k] for v in snapshots.values()) / MIB
                                    for k in ("rss_peak", "cgroup_peak")}))
                write_json(output / "paired.json", report)
        profile["medians"] = summary(rows)
        write_json(output / "paired.json", report)
