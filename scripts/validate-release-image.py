#!/usr/bin/env python3
"""Resolve the checked Docker image ID to the config digest used for promotion."""

import argparse
import hashlib
import json
import re
import tarfile


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def verified_config_digest(path, image_id):
    with tarfile.open(path, "r:") as archive:
        def read(name):
            member = archive.getmember(name)
            if not member.isfile():
                raise ValueError(f"Expected a regular file in image archive: {name}")
            return archive.extractfile(member).read()

        # docker save exports just the single production platform and tag.
        entries = json.loads(read("manifest.json"))
        if len(entries) != 1 or entries[0]["RepoTags"] != ["relayna-gateway:ci"]:
            raise ValueError("Expected one saved image tagged relayna-gateway:ci")
        config = digest(read(entries[0]["Config"]))

        # The classic store identifies an image by its config. The containerd
        # store can return the digest of the OCI manifest that names the config.
        if "index.json" not in archive.getnames():
            if image_id != config:
                raise ValueError("Saved config does not match the checked image")
            return config

        descriptors = json.loads(read("index.json"))["manifests"]
        if len(descriptors) != 1:
            raise ValueError("Expected one OCI image manifest")
        manifest_id = descriptors[0]["digest"]
        if not re.fullmatch(r"sha256:[0-9a-f]{64}", manifest_id):
            raise ValueError("Invalid OCI manifest digest")
        manifest = read("blobs/sha256/" + manifest_id.removeprefix("sha256:"))
        if digest(manifest) != manifest_id:
            raise ValueError("Saved OCI manifest checksum mismatch")
        if json.loads(manifest)["config"]["digest"] != config:
            raise ValueError("Saved config does not match the OCI manifest")
        if image_id not in (config, manifest_id):
            raise ValueError("Saved image does not match the checked image")
        return config


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive")
    parser.add_argument("image_id")
    args = parser.parse_args()
    try:
        print(verified_config_digest(args.archive, args.image_id))
    except (KeyError, OSError, TypeError, ValueError, tarfile.TarError) as error:
        parser.exit(1, f"Release image verification failed: {error}\n")
