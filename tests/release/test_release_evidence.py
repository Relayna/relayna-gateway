import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "validate-release-evidence.py"
spec = importlib.util.spec_from_file_location("release_evidence", SCRIPT)
evidence = importlib.util.module_from_spec(spec)
spec.loader.exec_module(evidence)


class ReleaseEvidenceTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.name", "Release Fixture")
        self.git("config", "user.email", "fixture@example.com")
        self.write("Dockerfile", "FROM scratch\n")
        self.runtime = self.commit("Measured candidate")

    def git(self, *args):
        return evidence.git(self.root, *args).decode().strip()

    def write(self, name, content):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)

    def commit(self, message):
        self.git("add", "--all")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def report(self, sizes=None, caps=None):
        sizes = sorted(evidence.SIZES if sizes is None else sizes)
        return {
            "runtime_commit": self.runtime,
            "trials": len(sizes) * 3,
            "sizes": [{"body_mib": size, "stable_trials": 3, "trials": 3} for size in sizes],
            "provenance": [{
                "body_mib": sizes, "status": "completed", "errors": [], "architecture": "amd64",
                "native_verified": True, "resources": evidence.CAPS if caps is None else caps,
                "harness_dirty": False, "harness_commit": self.runtime,
                "image": {"architecture": "amd64", "source_commit": self.runtime, "id": "sha256:" + "1" * 64},
            }],
        }

    def link_archive(self, report=None, corrupt=False):
        self.git("checkout", "--orphan", "archive")
        self.git("rm", "-q", "-f", "--", "Dockerfile")
        files = {
            "gateway-1.8.0-audit.json": json.dumps(self.report() if report is None else report),
            "gateway-1.8.0-benchmarks.html": "report",
            "gateway-1.8.0-benchmarks.json": "{}",
            "gateway-1.8.0-trials.csv": "trial\n",
            "gateway-1.8.0-resource-evidence.tar.gz": "raw trials",
        }
        checksums = []
        for name, content in files.items():
            self.write(name, content)
            checksums.append(f"{hashlib.sha256(content.encode()).hexdigest()}  {name}\n")
        self.write("gateway-1.8.0-evidence-SHA256SUMS", "".join(checksums))
        if corrupt:
            self.write("gateway-1.8.0-trials.csv", "changed after hashing\n")
        archive = self.commit("Archive benchmark evidence")
        self.git("checkout", "-q", "main")
        self.write("docs/benchmarks/v1.8.0.md", f"[Immutable evidence archive](https://github.com/Relayna/relayna-gateway/tree/{archive})\n")
        self.commit("Document benchmark evidence")
        return archive

    def test_validates_archive_and_accepts_follow_up_documentation(self):
        archive = self.link_archive()
        self.assertEqual(evidence.validate_evidence(self.root, "v1.8.0"), (archive, self.runtime))

    def test_fetches_measured_source_after_a_squash_merge(self):
        archive = self.link_archive()
        self.git("checkout", "--orphan", "squashed")
        self.commit("Squashed release")
        checkout = self.root / "checkout"
        self.git("clone", "-q", "--no-local", "--no-tags", "--single-branch", "--branch", "squashed", ".", str(checkout))
        evidence.git(checkout, "fetch", "--no-tags", "origin", archive)
        self.assertEqual(evidence.validate_evidence(checkout, "v1.8.0", fetch_source=True), (archive, self.runtime))

    def test_rejects_changed_runtime_inputs(self):
        self.link_archive()
        self.write("Dockerfile", "FROM busybox\n")
        self.commit("Change image input")
        with self.assertRaisesRegex(ValueError, "inputs differ"):
            evidence.validate_evidence(self.root, "v1.8.0")

    def test_rejects_corrupt_archive_file(self):
        self.link_archive(corrupt=True)
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            evidence.validate_evidence(self.root, "v1.8.0")

    def test_rejects_missing_size_or_wrong_resource_caps(self):
        with self.assertRaisesRegex(ValueError, "six payload sizes"):
            evidence.validate_report(self.report(sizes={5, 10, 20, 40, 80}))
        with self.assertRaisesRegex(ValueError, "resource caps"):
            evidence.validate_report(self.report(caps={**evidence.CAPS, "pods": 1}))

    def test_rejects_insufficient_confirmations(self):
        report = self.report()
        report["sizes"][0]["stable_trials"] = 2
        with self.assertRaisesRegex(ValueError, "three resource-stable confirmations"):
            evidence.validate_report(report)
