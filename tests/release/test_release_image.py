import hashlib
import importlib.util
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[2] / "scripts" / "validate-release-image.py"
spec = importlib.util.spec_from_file_location("release_image", SCRIPT)
image = importlib.util.module_from_spec(spec)
spec.loader.exec_module(image)


class ReleaseImageTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.path = Path(temporary.name) / "image.tar"
        config = b'{"architecture":"amd64","os":"linux"}'
        config_hash = hashlib.sha256(config).hexdigest()
        self.config_id = "sha256:" + config_hash
        self.config_path = "blobs/sha256/" + config_hash
        manifest = json.dumps({"schemaVersion": 2, "config": {"digest": self.config_id}}).encode()
        manifest_hash = hashlib.sha256(manifest).hexdigest()
        self.manifest_id = "sha256:" + manifest_hash
        self.manifest_path = "blobs/sha256/" + manifest_hash
        self.entry = {"RepoTags": ["relayna-gateway:ci"], "Config": self.config_path}
        self.files = {
            "manifest.json": json.dumps([self.entry]).encode(),
            "index.json": json.dumps({"manifests": [{"digest": self.manifest_id}]}).encode(),
            self.manifest_path: manifest,
            self.config_path: config,
        }

    def verify(self, image_id):
        with tarfile.open(self.path, "w") as archive:
            for name, data in self.files.items():
                member = tarfile.TarInfo(name)
                member.size = len(data)
                archive.addfile(member, io.BytesIO(data))
        return image.verified_config_digest(self.path, image_id)

    def test_manifest_and_config_ids_resolve_to_the_same_config(self):
        self.assertNotEqual(self.manifest_id, self.config_id)
        self.assertEqual(self.verify(self.manifest_id), self.config_id)
        self.assertEqual(self.verify(self.config_id), self.config_id)

    def test_classic_archive_requires_the_config_id(self):
        del self.files["index.json"], self.files[self.manifest_path]
        self.assertEqual(self.verify(self.config_id), self.config_id)
        with self.assertRaisesRegex(ValueError, "checked image"):
            self.verify(self.manifest_id)

    def test_rejects_a_different_checked_image(self):
        with self.assertRaisesRegex(ValueError, "checked image"):
            self.verify("sha256:" + "0" * 64)

    def test_rejects_manifest_tampering_even_when_the_path_is_unchanged(self):
        self.files[self.manifest_path] += b" "
        with self.assertRaisesRegex(ValueError, "manifest checksum"):
            self.verify(self.manifest_id)

    def test_rejects_a_config_not_referenced_by_the_checked_manifest(self):
        self.files[self.config_path] = b'{"architecture":"arm64"}'
        with self.assertRaisesRegex(ValueError, "config does not match"):
            self.verify(self.manifest_id)

    def test_rejects_ambiguous_or_wrong_images(self):
        for entries in ([], [self.entry, self.entry], [dict(self.entry, RepoTags=["other:ci"])]):
            with self.subTest(entries=entries), self.assertRaisesRegex(ValueError, "one saved image"):
                self.files["manifest.json"] = json.dumps(entries).encode()
                self.verify(self.manifest_id)

    def test_rejects_multiple_oci_manifests(self):
        descriptor = {"digest": self.manifest_id}
        self.files["index.json"] = json.dumps({"manifests": [descriptor, descriptor]}).encode()
        with self.assertRaisesRegex(ValueError, "one OCI image manifest"):
            self.verify(self.manifest_id)
