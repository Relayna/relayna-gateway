"""Negative checks for the image-scoped glibc assessment."""
from datetime import datetime, timezone
from io import BytesIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import glibc


class RuntimeGlibcTests(unittest.TestCase):
    def test_locale_sources_compiled_data_and_converters_block_the_assessment(self):
        safe = ["usr/lib/aarch64-linux-gnu/gconv/CP1254.so", "usr/lib/libBrokenLocale.so.1"]
        glibc.verify_locale_paths(safe)
        for path in (
            "usr/lib/x86_64-linux-gnu/gconv/CP1255.so",
            "usr/lib/aarch64-linux-gnu/gconv/CP1258.so",
            "opt/gconv/windows-1255.so",
            "usr/share/i18n/charmaps/CP1258.gz",
            "usr/share/i18n/locales/yi_US",
            "usr/lib/locale/locale-archive",
            "opt/custom/LC_CTYPE",
        ):
            with self.subTest(path=path), self.assertRaisesRegex(ValueError, "CVE-2026-146838"):
                glibc.verify_locale_paths([*safe, path])

    def test_unreviewed_inventory_is_rejected_even_without_locale_data(self):
        root = Mock()
        root.getnames.return_value = []
        root.extractfile.side_effect = [BytesIO(b"Package: libc6"), BytesIO(b"changed")]
        with self.assertRaisesRegex(ValueError, "Unreviewed"):
            glibc.verify_locale_exclusions(root)

    def test_scope_expiry_and_no_reuse(self):
        with tempfile.TemporaryDirectory() as directory, patch("glibc.datetime") as clock:
            image = "sha256:" + "a" * 64
            for arch in ("amd64", "arm64"):
                path = Path(directory) / (arch + ".json")
                clock.now.return_value = datetime(2027, 1, 22, 23, 59, tzinfo=timezone.utc)
                glibc.write_vex(path, image, arch)
                document = json.loads(path.read_text())
                self.assertEqual(document["author"], "Relayna Gateway maintainers")
                self.assertEqual(document["tooling"], "tests/e2e/runtime-image/run.py")
                statement, = document["statements"]
                self.assertEqual(statement["vulnerability"]["name"], "CVE-2026-146838")
                self.assertEqual(statement["products"], [{
                    "@id": f"pkg:deb/debian/libc6@2.41-12%2Bdeb13u6?arch={arch}&distro=debian-13.8",
                }])
                self.assertIn(image, statement["impact_statement"])
                self.assertEqual(statement["status"], "not_affected")
                with self.assertRaises(FileExistsError):
                    glibc.write_vex(path, image, arch)
            clock.now.return_value = datetime(2027, 1, 23, tzinfo=timezone.utc)
            expired = Path(directory) / "expired.json"
            glibc.write_vex(expired, image, "amd64")
            self.assertEqual(json.loads(expired.read_text())["statements"], [])
