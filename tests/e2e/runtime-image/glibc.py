"""Evidence for CVE-2026-146838 in the exported Debian runtime filesystem."""

from datetime import date, datetime, timezone
import hashlib
import json
from pathlib import PurePosixPath
import uuid


# SHA-256 of the original Distroless libc6 control record followed by its
# complete .md5sums file, including both deliberately omitted converters.
INVENTORIES = {
    "7d4b0689607814b727304e549305bdfe393468d3f411f5e9339f738d06ae034c":
        ("arm64", "aarch64-linux-gnu"),
    "f60935f4b22b62a947eff9320d95fc435c549fa0f8c7c109116fb35db8d44ed7":
        ("amd64", "x86_64-linux-gnu"),
}
EXPIRY = date(2027, 1, 23)


def verify_locale_paths(paths):
    """Check all entries, including symlinks and compiled locales outside /usr."""
    for path in paths:
        name = PurePosixPath(path).name.upper()
        if (name.startswith(("CP1255", "CP1258", "WINDOWS-1255", "WINDOWS-1258", "YI_US", "LOCALE-ARCHIVE"))
                or name == "LC_CTYPE"):
            raise ValueError(f"Unexpected locale data or converter for CVE-2026-146838: {path}")


def verify_locale_exclusions(root):
    """Fail closed if the base changes or a locale or converter is restored."""
    verify_locale_paths(root.getnames())
    path = "var/lib/dpkg/status.d/libc6"
    records = root.extractfile(path).read() + root.extractfile(path + ".md5sums").read()
    inventory = INVENTORIES.get(hashlib.sha256(records).hexdigest())
    if not inventory:
        raise ValueError("Unreviewed libc6 inventory. Recheck CVE-2026-146838.")
    arch, triplet = inventory
    omitted = {f"usr/lib/{triplet}/gconv/{name}.so" for name in ("CP1255", "CP1258")}
    return arch, omitted


def write_vex(path, image_id, arch):
    """Produce a single-use local Trivy input for the ID we just verified."""
    now = datetime.now(timezone.utc)
    statements = []
    if now.date() < EXPIRY:
        statements.append({
            "vulnerability": {"name": "CVE-2026-146838"},
            "products": [{
                "@id": f"pkg:deb/debian/libc6@2.41-12%2Bdeb13u6?arch={arch}&distro=debian-13.8",
            }],
            "status": "not_affected",
            "justification": "vulnerable_code_not_present",
            "impact_statement": (
                f"Only for Gateway image {image_id} before {EXPIRY} UTC. "
                "The verified filesystem excludes CP1255 and CP1258 locale data and converters."
            ),
        })
    with path.open("x", encoding="utf-8") as output:
        json.dump({
            "@context": "https://openvex.dev/ns/v0.2.0",
            "@id": uuid.uuid4().urn,
            "author": "Relayna Gateway maintainers",
            "tooling": "tests/e2e/runtime-image/run.py",
            "timestamp": now.isoformat(),
            "version": 1,
            "statements": statements,
        }, output)
