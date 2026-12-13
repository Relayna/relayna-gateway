#!/usr/bin/env python3
"""Reproducible two-pod body admission experiment using only Python's stdlib."""

import argparse
import base64
import datetime
import hashlib
import json
from pathlib import Path
import secrets
import subprocess
import time


HERE = Path(__file__).resolve().parent
NAMESPACE = "gateway-body-bench"
SCRIPT_FILES = ["mock.mjs", "workload.mjs", "mixed_workload.mjs"]
SAMPLER_IMAGE = "busybox:1.37.0-musl@sha256:f6a95d611e0a8780fabdb2aec43e31275b2720dfefa3e41b16835bfc42454478"
SAMPLER_TOOL = "/benchmark-tools/busybox"
# BusyBox date lacks nanoseconds. Kernel boot time + uptime supplies centisecond
# timestamps in the existing epoch-nanosecond column without a production shell.
SAMPLER = r'''B=/benchmark-tools/busybox; while :; do printf '%s %s %s %s %s\n' "$("$B" awk '/^btime /{boot=$2} END {getline < "/proc/uptime"; printf "%.0f", (boot+$1)*1000000000}' /proc/stat)" "$("$B" cat /sys/fs/cgroup/memory.current)" "$("$B" awk '/^VmRSS:/{print $2 * 1024}' /proc/1/status)" "$("$B" cat /sys/fs/cgroup/memory.peak)" "$("$B" awk '/^throttled_usec /{print $2}' /sys/fs/cgroup/cpu.stat)"; "$B" sleep 0.25; done'''


def command(args, **kwargs):
    return subprocess.run(args, check=True, text=True, **kwargs)


def deployment(name, image, *, env=None, command_args=None, ports=None, resources=None, volumes=False, replicas=1):
    container = {"name": name, "image": image, "imagePullPolicy": "IfNotPresent"}
    if env:
        container["env"] = [{"name": key, "value": str(value)} if not isinstance(value, dict) else {"name": key, **value} for key, value in env.items()]
    if command_args:
        container["command"] = command_args
    if ports:
        container["ports"] = [{"containerPort": port} for port in ports]
    if resources:
        container["resources"] = resources
    spec = {"containers": [container], "terminationGracePeriodSeconds": 5}
    if volumes:
        container["volumeMounts"] = [{"name": "scripts", "mountPath": "/bench", "readOnly": True}]
        spec["volumes"] = [{"name": "scripts", "configMap": {"name": "scripts"}}]
    if name == "gateway":
        container["readinessProbe"] = {"httpGet": {"path": "/admin-ui/readyz", "port": 8081}, "periodSeconds": 1, "timeoutSeconds": 2}
        # Instrument the unchanged production image only in benchmark pods.
        container["volumeMounts"] = [{"name": "benchmark-tools", "mountPath": "/benchmark-tools", "readOnly": True}]
        spec.setdefault("volumes", []).append({"name": "benchmark-tools", "emptyDir": {}})
        spec["initContainers"] = [{"name": "benchmark-tools", "image": SAMPLER_IMAGE,
            "command": ["/bin/busybox", "cp", "/bin/busybox", SAMPLER_TOOL],
            "volumeMounts": [{"name": "benchmark-tools", "mountPath": "/benchmark-tools"}]}]
    metadata = {"labels": {"app": name}}
    if volumes:
        metadata["annotations"] = {"benchmark-script-sha256": hashlib.sha256(b"".join((HERE / filename).read_bytes() for filename in SCRIPT_FILES)).hexdigest()}
    return {"apiVersion": "apps/v1", "kind": "Deployment", "metadata": {"name": name}, "spec": {
        "replicas": replicas, "selector": {"matchLabels": {"app": name}},
        "template": {"metadata": metadata, "spec": spec},
    }}


def service(name, port):
    return {"apiVersion": "v1", "kind": "Service", "metadata": {"name": name}, "spec": {"selector": {"app": name}, "ports": [{"port": port, "targetPort": port}]}}


class Benchmark:
    def __init__(self, args):
        self.args = args
        self.kubectl = ["kubectl", "--kubeconfig", str(Path(args.kubeconfig).resolve()), "-n", NAMESPACE]
        self.output = Path(args.output).resolve()
        self.output.mkdir(parents=True, exist_ok=True)

    def kube(self, *args, **kwargs):
        return command(self.kubectl + list(args), **kwargs)

    def apply(self, objects):
        self.kube("apply", "-f", "-", input=json.dumps({"apiVersion": "v1", "kind": "List", "items": objects}), stdout=subprocess.DEVNULL)

    def secret_ref(self, key):
        return {"valueFrom": {"secretKeyRef": {"name": "credentials", "key": key}}}

    def setup(self):
        self.apply([{"apiVersion": "v1", "kind": "Namespace", "metadata": {"name": NAMESPACE}}])
        existing = self.kube("get", "secret", "credentials", "--ignore-not-found", "-o", "name", capture_output=True).stdout.strip()
        if not existing:
            self.apply([{"apiVersion": "v1", "kind": "Secret", "metadata": {"name": "credentials"}, "stringData": {
                "admin": "op_live_" + secrets.token_hex(24), "service": secrets.token_hex(24),
            }}])
        self.apply([
            {"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"name": "scripts"}, "data": {name: (HERE / name).read_text() for name in SCRIPT_FILES}},
            deployment("postgres", "postgres:16-alpine", env={"POSTGRES_USER": "benchmark", "POSTGRES_PASSWORD": "benchmark-local-only", "POSTGRES_DB": "benchmark"}),
            service("postgres", 5432),
            deployment("redis", "redis:7-alpine", command_args=["redis-server", "--save", "", "--appendonly", "no"]),
            service("redis", 6379),
            deployment("mock", "node:22.23.4-alpine", env={"SERVICE_TOKEN": self.secret_ref("service"), "DELAY_MS": self.args.delay_ms, "READ_DELAY_MS": self.args.read_delay_ms}, command_args=["node", "/bench/mock.mjs"], volumes=True),
            service("mock", 4000),
            deployment("driver", "node:22.23.4-alpine", env={"ADMIN_TOKEN": self.secret_ref("admin"), "SERVICE_TOKEN": self.secret_ref("service"), "BENCH_BODY_MIB": self.args.body_mib, "BENCH_BODY_MIX": self.args.body_mix or "", "BENCH_CLIENT_DEADLINE_MS": self.args.client_deadline_ms, "BENCH_SERVICE_TIMEOUT_MS": 120000}, command_args=["sleep", "infinity"], volumes=True),
        ])
        for name in ["postgres", "redis", "mock", "driver"]:
            self.kube("rollout", "status", f"deployment/{name}", "--timeout=180s", stdout=subprocess.DEVNULL)
        # The temporary initialization server accepts Unix sockets before the
        # final server is available to Gateway's TCP connections.
        for _ in range(60):
            ready = subprocess.run(self.kubectl + ["exec", "deployment/postgres", "--", "pg_isready", "-h", "127.0.0.1", "-U", "benchmark"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if ready.returncode == 0:
                break
            time.sleep(1)
        else:
            raise RuntimeError("PostgreSQL did not become ready")

    def gateways(self, limit):
        env = {
            "DATABASE_URL": "postgres://benchmark:benchmark-local-only@postgres:5432/benchmark",
            "REDIS_URL": "redis://redis:6379", "LITELLM_BASE_URL": "http://mock:4000",
            "LITELLM_SERVICE_KEY": self.secret_ref("service"), "GATEWAY_ADMIN_TOKEN": self.secret_ref("admin"),
            "GATEWAY_BIND_ADDR": "0.0.0.0:8080", "GATEWAY_CONTROL_BIND_ADDR": "0.0.0.0:8081",
            "GATEWAY_MAX_BUFFERED_REQUESTS": limit, "GATEWAY_MAX_INFLIGHT_BUFFER_BYTES": 512 * 1024 * 1024,
            "LOG_LEVEL": "error",
        }
        if self.args.malloc_mmap_threshold is not None:
            env["MALLOC_MMAP_THRESHOLD_"] = self.args.malloc_mmap_threshold
        env.update(self.admission_environment())
        self.apply([deployment("gateway", self.args.image, env=env, replicas=2, resources={
            "requests": {"cpu": "500m", "memory": "256Mi"}, "limits": {"cpu": "2", "memory": f"{self.args.memory_limit_mib}Mi"},
        })])
        self.kube("rollout", "restart", "deployment/gateway", stdout=subprocess.DEVNULL)
        self.kube("rollout", "status", "deployment/gateway", "--timeout=180s", stdout=subprocess.DEVNULL)
        for _ in range(60):
            pods = json.loads(self.kube("get", "pods", "-l", "app=gateway", "-o", "json", capture_output=True).stdout)["items"]
            if len(pods) == 2 and all(pod["status"].get("containerStatuses", [{}])[0].get("ready") for pod in pods):
                return sorted([{"name": pod["metadata"]["name"], "ip": pod["status"]["podIP"]} for pod in pods], key=lambda pod: pod["name"])
            time.sleep(1)
        raise RuntimeError("expected exactly two ready Gateway pods")

    def admission_environment(self):
        values = {
            "GATEWAY_BODY_ELASTIC_MAX_REQUESTS": self.args.elastic_max_requests,
            "GATEWAY_MAX_BODY_WORKING_BYTES": None if self.args.max_body_working_mib is None else self.args.max_body_working_mib * 1024 * 1024,
            "GATEWAY_SMALL_BODY_RESERVED_REQUESTS": self.args.small_body_reserved_requests,
            "GATEWAY_BODY_WORKSPACE_MULTIPLIER": self.args.body_workspace_multiplier,
            "GATEWAY_BODY_UPLOAD_TIMEOUT_MS": self.args.body_upload_timeout_ms,
            "GATEWAY_MAX_UPSTREAM_REQUESTS": self.args.max_upstream_requests,
        }
        return {key: value for key, value in values.items() if value is not None}

    def run(self):
        self.setup()
        metadata = {
            "label": self.args.label, "image": self.args.image, "source_commit": self.args.source_commit,
            "created_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
            "limits": self.args.limits, "repetitions": self.args.repetitions,
            "rps": self.args.rps, "duration_seconds": self.args.duration, "delay_ms": self.args.delay_ms,
            "body_bytes": self.args.body_mib * 1024 * 1024,
            "body_mix": json.loads(self.args.body_mix) if self.args.body_mix else None,
            "body_order": self.args.body_order, "sequence_seed": self.args.sequence_seed,
            "chunked": self.args.chunked, "upload_delay_ms": self.args.upload_delay_ms,
            "admission_environment": self.admission_environment(),
            "load_mode": "simultaneous" if self.args.concurrent_per_pod else "fixed-rate",
            "concurrent_per_pod": self.args.concurrent_per_pod,
            "read_delay_ms": self.args.read_delay_ms,
            "client_deadline_ms": self.args.client_deadline_ms,
            "client_socket_timeout_ms": max(30000, self.args.client_deadline_ms),
            "post_condition_observation_seconds": 10 if self.args.retain_failures else 0,
            "gateway_resources": {"cpu_limit": 2, "memory_limit_bytes": self.args.memory_limit_mib * 1024 * 1024},
            "malloc_mmap_threshold_override": self.args.malloc_mmap_threshold,
            "docker": None,
            "sampler_image": SAMPLER_IMAGE,
            "sampler_timestamp_resolution_ms": 10,
        }
        if self.args.host_metadata:
            info = json.loads(command(["docker", "info", "--format", "{{json .}}"], capture_output=True).stdout)
            metadata["docker"] = {key: info[key] for key in ["NCPU", "MemTotal", "Architecture", "KernelVersion", "ServerVersion", "OperatingSystem"]}
        metadata["image_id"] = command(["docker", "image", "inspect", self.args.image, "--format", "{{.Id}}"], capture_output=True).stdout.strip()
        metadata["image_architecture"] = command(["docker", "image", "inspect", self.args.image, "--format", "{{.Architecture}}"], capture_output=True).stdout.strip()
        nodes = json.loads(self.kube("get", "nodes", "-o", "json", capture_output=True).stdout)["items"]
        metadata["kubernetes_nodes"] = [node["status"]["nodeInfo"] for node in nodes]
        metadata["scripts_sha256"] = {name: hashlib.sha256((HERE / name).read_bytes()).hexdigest() for name in SCRIPT_FILES}
        image_env = json.loads(command(["docker", "image", "inspect", self.args.image, "--format", "{{json .Config.Env}}"], capture_output=True).stdout)
        metadata["image_allocator_environment"] = dict(item.split("=", 1) for item in image_env if item.split("=", 1)[0] in {"MALLOC_MMAP_THRESHOLD_", "MALLOC_ARENA_MAX"})
        (self.output / "environment.json").write_text(json.dumps(metadata, indent=2))
        seeded = False
        for limit in self.args.limits:
            for repetition in range(1, self.args.repetitions + 1):
                name = f"limit-{limit:02}-rep-{repetition}"
                if (self.output / f"{name}.json").exists():
                    raise RuntimeError(f"refusing to overwrite existing result {name}")
                print(f"{self.args.label}: {name}: starting fresh pods", flush=True)
                pods = self.gateways(limit)
                if not seeded:
                    # Seed only once; the driver stores the generated key in its
                    # ephemeral filesystem and never includes it in artifacts.
                    self.kube("exec", "deployment/driver", "--", "node", "/bench/workload.mjs", "seed", f"http://{pods[0]['ip']}:8081", stdout=subprocess.DEVNULL)
                    seeded = True
                samplers = []
                for pod in pods:
                    stream = (self.output / f"{name}-{pod['name']}.memory.txt").open("w")
                    process = subprocess.Popen(self.kubectl + ["exec", pod["name"], "-c", "gateway", "--", SAMPLER_TOOL, "sh", "-c", SAMPLER], stdout=stream, stderr=subprocess.DEVNULL)
                    samplers.append((process, stream))
                config = {"label": self.args.label, "limit": limit, "repetition": repetition,
                          "pods": pods, "duration_seconds": self.args.duration, "rps": self.args.rps,
                          "load_mode": metadata["load_mode"], "concurrent_per_pod": self.args.concurrent_per_pod,
                          "upstream_read_delay_ms": self.args.read_delay_ms,
                          "upstream_delay_ms": self.args.delay_ms}
                config.update({key: metadata[key] for key in ("body_order", "sequence_seed", "chunked", "upload_delay_ms", "admission_environment")})
                failure = None
                try:
                    with (self.output / f"{name}.json").open("w") as output:
                        self.kube("exec", "deployment/driver", "--", "node", "/bench/workload.mjs", json.dumps(config), stdout=output, timeout=self.args.condition_timeout or None)
                except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
                    failure = error
                finally:
                    for process, stream in samplers:
                        process.terminate()
                        try:
                            process.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            process.kill()
                            process.wait()
                        stream.close()
                if self.args.retain_failures:
                    self.kube("get", "pods", "-l", "app=gateway", "-o", "json", stdout=(self.output / f"{name}.pods.immediate.json").open("w"))
                    self.diagnostics(name, pods)
                    # Kubelet status can lag a process death: immediate status
                    # may still say Ready/restartCount=0 while --previous logs
                    # already exist. Observe after the measured window too.
                    time.sleep(10)
                self.kube("get", "pods", "-l", "app=gateway", "-o", "json", stdout=(self.output / f"{name}.pods.json").open("w"))
                if failure:
                    (self.output / f"{name}.failure.json").write_text(json.dumps({"error": str(failure)}))
                    if self.args.retain_failures:
                        print(f"{name}: incomplete driver result; evidence retained", flush=True)
                        continue
                    raise failure
                result = json.loads((self.output / f"{name}.json").read_text())
                if result.get("warmup_failed"):
                    print(f"{name}: warmup failed; evidence retained", flush=True)
                    if self.args.retain_failures:
                        continue
                    raise RuntimeError(f"warmup failed: {name}")
                latency = result["success_latency_ms"]
                timing = f"{latency['p95']:.1f} ms" if latency else "n/a"
                print(f"{name}: statuses={result['status_counts']}, success p95={timing}", flush=True)
                if result["completed_requests"] != result["scheduled_requests"] or result["verified_requests"] != result["successful_requests"]:
                    raise RuntimeError(f"incomplete or corrupted run: {name}")

    def diagnostics(self, name, pods):
        credentials = json.loads(self.kube("get", "secret", "credentials", "-o", "json", capture_output=True).stdout)
        secrets = [base64.b64decode(value).decode() for value in credentials["data"].values()]
        key = subprocess.run(self.kubectl + ["exec", "deployment/driver", "--", "cat", "/tmp/benchmark-key"], capture_output=True, text=True, timeout=15)
        if key.returncode == 0:
            secrets.append(key.stdout.strip())
        for pod in pods + [{"name": "deployment/mock"}]:
            for previous in (False, True):
                args = self.kubectl + ["logs", pod["name"], "--tail=80"]
                if previous:
                    args.append("--previous")
                result = subprocess.run(args, capture_output=True, text=True, timeout=20)
                if result.returncode == 0:
                    text = result.stdout
                    for secret in secrets:
                        if secret:
                            text = text.replace(secret, "[REDACTED]")
                    tag = pod["name"].replace("/", "-") + ("-previous" if previous else "")
                    (self.output / f"{name}-{tag}.log").write_text(text)


def parser_for_run():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kubeconfig", required=True)
    parser.add_argument("--image", required=True)
    parser.add_argument("--label", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--source-commit", required=True)
    parser.add_argument("--limits", nargs="+", type=int, default=[8, 16, 24, 32, 64])
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--rps", type=float, default=12)
    parser.add_argument("--duration", type=float, default=15)
    parser.add_argument("--delay-ms", type=int, default=12000)
    parser.add_argument("--body-mib", type=int, default=5)
    parser.add_argument("--body-mix", help='JSON array of {"bytes":integer,"weight":integer,"shape":"string"|"objects"}')
    parser.add_argument("--body-order", choices=["shuffled", "large-first", "small-first"], default="shuffled")
    parser.add_argument("--sequence-seed", type=int, default=146)
    parser.add_argument("--chunked", action="store_true")
    parser.add_argument("--upload-delay-ms", type=int, default=0)
    parser.add_argument("--max-body-working-mib", type=int)
    parser.add_argument("--elastic-max-requests", type=int)
    parser.add_argument("--small-body-reserved-requests", type=int)
    parser.add_argument("--body-workspace-multiplier", type=int)
    parser.add_argument("--body-upload-timeout-ms", type=int)
    parser.add_argument("--max-upstream-requests", type=int)
    parser.add_argument("--concurrent-per-pod", type=int, default=0, help="simultaneous finite cohort; zero keeps fixed-rate mode")
    parser.add_argument("--read-delay-ms", type=int, default=0, help="mock upstream read pause; warmup remains unpaused")
    parser.add_argument("--client-deadline-ms", type=int, default=0)
    parser.add_argument("--condition-timeout", type=int, default=0)
    parser.add_argument("--retain-failures", action="store_true", help="retain failed warmups/driver output and redacted diagnostic logs")
    parser.add_argument("--host-metadata", action="store_true")
    parser.add_argument("--malloc-mmap-threshold", type=int, help="diagnostic glibc allocator override; omitted for the comparison matrix")
    parser.add_argument("--memory-limit-mib", type=int, default=2048)
    return parser


def main():
    parser = parser_for_run()
    args = parser.parse_args()
    if not 1 <= args.sequence_seed <= 0xffffffff or args.upload_delay_ms < 0:
        parser.error("invalid sequence seed or upload delay")
    for name in ("max_body_working_mib", "body_workspace_multiplier", "body_upload_timeout_ms", "max_upstream_requests"):
        if getattr(args, name) is not None and getattr(args, name) <= 0:
            parser.error(f"{name} must be positive")
    if args.small_body_reserved_requests is not None and not 0 <= args.small_body_reserved_requests < min(args.limits):
        parser.error("small-body reserve must be nonnegative and below every slot limit")
    if args.elastic_max_requests is not None and args.elastic_max_requests < max(args.limits):
        parser.error("elastic ceiling must be at least every ordinary slot limit")
    if args.max_body_working_mib is None and any(value is not None for value in (args.elastic_max_requests, args.small_body_reserved_requests, args.body_workspace_multiplier, args.body_upload_timeout_ms)):
        parser.error("working-set policy options require --max-body-working-mib")
    if args.body_mix:
        command(["node", "--input-type=module", "-e", "import {parseMix} from './mixed_workload.mjs'; parseMix(process.argv[1], 0)", args.body_mix], cwd=HERE)
    if args.rps <= 0 or args.duration <= 0 or args.delay_ms < 0 or args.repetitions < 1 or args.memory_limit_mib <= 0 or any(limit < 1 for limit in args.limits) or (args.malloc_mmap_threshold is not None and args.malloc_mmap_threshold <= 0) or not 1 <= args.body_mib <= 100 or min(args.concurrent_per_pod, args.read_delay_ms, args.client_deadline_ms, args.condition_timeout) < 0:
        parser.error("rate, duration, repetitions, and limits must be positive; delay must be nonnegative")
    Benchmark(args).run()


if __name__ == "__main__":
    main()
