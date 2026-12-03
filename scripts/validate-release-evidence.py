#!/usr/bin/env python3
"""Verify a release's pinned benchmark audit and measured source."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]
SIZES = {5, 10, 20, 40, 80, 100}
CAPS = {"pods": 2, "cpu_per_pod": 2, "memory_mib_per_pod": 1024, "body_budget_mib_per_pod": 512}
ARCHIVE_LINK = re.compile(r"\[Immutable evidence archive\]\(https://github\.com/[\w.-]+/[\w.-]+/tree/([0-9a-f]{40})\)")
MEASURED_PATHS = (
    "Dockerfile", ".dockerignore", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml",
    "crates", "vendor", "benches/body-admission", "scripts/bench-body-admission",
)


def git(root: Path, *args: str) -> bytes:
    return subprocess.check_output(["git", "-C", str(root), *args])


def validate_report(report: dict) -> str:
    commit = report["runtime_commit"]
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("Benchmark audit must name an exact runtime commit.")
    sizes = report["sizes"]
    if len(sizes) != len(SIZES) or {row["body_mib"] for row in sizes} != SIZES:
        raise ValueError("Benchmark audit must cover all six payload sizes exactly once.")
    if any(row["stable_trials"] < 3 or row["trials"] < row["stable_trials"] for row in sizes):
        raise ValueError("Each size requires at least three resource-stable confirmations.")
    if report["trials"] != sum(row["trials"] for row in sizes):
        raise ValueError("Benchmark audit trial counts disagree.")

    payloads = []
    for run in report["provenance"]:
        image = run["image"]
        if (run["status"] != "completed" or run["errors"] or not run["native_verified"]
                or run["architecture"] not in {"amd64", "arm64"}
                or image["architecture"] != run["architecture"]
                or not re.fullmatch(r"sha256:[0-9a-f]{64}", image["id"])
                or run["resources"] != CAPS or run["harness_dirty"]
                or run["harness_commit"] != commit or image["source_commit"] != commit):
            raise ValueError("Benchmark provenance does not match the required native runtime and resource caps.")
        payloads.extend(run["body_mib"])
    if sorted(payloads) != sorted(SIZES):
        raise ValueError("Benchmark provenance must account for every payload size exactly once.")
    return commit


def validate_evidence(root: Path, tag: str, fetch_source: bool = False) -> tuple[str, str]:
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("Expected a stable release tag such as v1.8.0.")
    page = root / "docs" / "benchmarks" / f"{tag}.md"
    archives = ARCHIVE_LINK.findall(page.read_text())
    if len(archives) != 1:
        raise ValueError(f"{page.name} must link to one immutable evidence archive.")
    archive = archives[0]
    prefix = f"gateway-{tag[1:]}"
    manifest = git(root, "show", f"{archive}:{prefix}-evidence-SHA256SUMS").decode()
    audit = None
    files = set()
    for line in manifest.splitlines():
        entry = re.fullmatch(r"([0-9a-f]{64})  ([\w.-]+)", line)
        if entry is None:
            raise ValueError("Malformed benchmark checksum entry.")
        expected, filename = entry.groups()
        if filename in files:
            raise ValueError(f"Duplicate benchmark checksum for {filename}.")
        content = git(root, "show", f"{archive}:{filename}")
        if hashlib.sha256(content).hexdigest() != expected:
            raise ValueError(f"Evidence checksum mismatch for {filename}.")
        if filename == f"{prefix}-audit.json":
            audit = json.loads(content)
        files.add(filename)
    required = {f"{prefix}-{suffix}" for suffix in (
        "audit.json", "benchmarks.html", "benchmarks.json", "trials.csv", "resource-evidence.tar.gz",
    )}
    if not required <= files:
        raise ValueError("Release benchmark archive is missing required reports or raw evidence.")
    runtime = validate_report(audit)
    if fetch_source and subprocess.run(
        ["git", "-C", str(root), "cat-file", "-e", f"{runtime}^{{commit}}"],
        stderr=subprocess.DEVNULL,
    ).returncode:
        git(root, "fetch", "--no-tags", "origin", runtime)
    if git(root, "diff", "--name-only", runtime, "HEAD", "--", *MEASURED_PATHS).strip():
        raise ValueError(f"Runtime or benchmark inputs differ from measured commit {runtime}.")
    return archive, runtime


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--fetch-source", action="store_true", help="Fetch the pinned source commit from origin if absent.")
    args = parser.parse_args()
    try:
        archive, runtime = validate_evidence(ROOT, args.tag, fetch_source=args.fetch_source)
    except (KeyError, OSError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        print(f"Release evidence validation failed: {error}", file=sys.stderr)
        return 1
    print(f"Verified benchmark archive {archive} for measured source {runtime}.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
