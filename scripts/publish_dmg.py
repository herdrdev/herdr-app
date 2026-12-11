"""Publish immutable DMG releases and advance latest objects with S3 preconditions.

Uses the existing release environment's AWS CLI authorization. No public-URL
downloads or credential/configuration reads. If conditional writes are unavailable,
publication fails; there is no unconditional-write fallback.
"""
import hashlib
import json
import os
import re
from pathlib import Path
import subprocess
import sys

from dmg_manifest import manifest, version_key


from release_store import Conflict, Object, S3
from release_batch import batch_id, verify
from publish_app import load, asset


def sha(body):
    return hashlib.sha256(body).hexdigest()


class Publisher:
    def __init__(self, store, version, source):
        version_key(version)
        if not re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?", source):
            raise ValueError("expected source commit SHA")
        self.store, self.version, self.source = store, version, source
        self.batch = None

    def canonical(self, directory=None, target=None):
        self.batch = load(self.store, self.version, self.source)
        asset(self.store, self.batch, "manifest.json", public=True)
        if target is not None:
            entry = self.batch["targets"][target]
            archive, receipt = (Path(directory) / entry[k] for k in ("archive", "receipt"))
            data = verify(archive, receipt, target, self.version)
            for path in (archive, receipt):
                if path.read_bytes() != asset(self.store, self.batch, path.name, public=True):
                    raise RuntimeError("DMG input differs from committed signed tar batch")
            if data["packaged_executable_sha256"] != entry["executable_sha256"]:
                raise RuntimeError("DMG App differs from committed batch")

    def info(self, body, target):
        if self.batch is None:
            raise RuntimeError("canonical signed inputs must be checked first")
        info = {"version": self.version, "source": self.source, "target": target, "sha256": sha(body),
                "batch": batch_id(self.batch)}
        if target != "manifest":
            name = self.batch["targets"][target]["archive"]
            info["signed-input"] = self.batch["files"][name]["sha256"]
        return info

    def immutable(self, key, body, info, content_type):
        old = self.store.get(key)
        if old is None:
            try:
                self.store.put(key, body, info, content_type)
                return
            except Conflict:
                old = self.store.get(key)
        if old is None or old.body != body:
            raise RuntimeError(f"immutable release conflict: {key}")

    def document(self, key):
        item = self.store.get(key)
        return None if item is None else json.loads(item.body)

    def check_reference(self, target, body):
        for key in (f"app/{self.version}/dmg.json", "app/dmg/latest.json"):
            doc = self.document(key)
            if doc and doc["version"] == self.version:
                if doc["targets"][target]["sha256"] != sha(body):
                    raise RuntimeError(f"published checksum conflict: {key}")

    def adopt(self, item, candidate, target):
        if item.metadata != self.info(item.body, target):
            raise RuntimeError("cannot reuse a DMG with conflicting provenance")
        if item.body == candidate:
            return candidate
        if item.metadata != self.info(item.body, target):
            raise RuntimeError("cannot reuse a DMG from another commit or unknown provenance")
        return item.body  # same commit, different timestamped signing: first writer wins

    def alias_version(self, key, item):
        version = item.metadata.get("version")
        if version:
            if item.metadata.get("sha256") != sha(item.body):
                raise RuntimeError(f"alias checksum conflict: {key}")
            return version
        # Migrate existing ARM aliases safely: verify bytes against actual
        # versioned history, rather than guessing from the tarball's latest.
        name = key.rsplit("/", 1)[-1]
        matches = []
        for stored in self.store.keys():
            parts = stored.split("/")
            if len(parts) == 3 and parts[0] == "app" and parts[2] == name:
                try:
                    matches.append((version_key(parts[1]), parts[1], stored))
                except ValueError:
                    pass
        for _, version, stored in sorted(matches, reverse=True):
            other = self.store.get(stored)
            if other and other.body == item.body:
                return version
        raise RuntimeError(f"cannot identify legacy alias version: {key}")

    def advance(self, key, body, info, content_type, document=False):
        for _ in range(8):
            old = self.store.get(key)
            if old is not None:
                version = json.loads(old.body)["version"] if document else self.alias_version(key, old)
                current, wanted = version_key(version), version_key(self.version)
                if current > wanted:
                    return  # an older tag retry must not roll latest back
                if current == wanted:
                    if version != self.version or old.body != body:
                        raise RuntimeError(f"same-version latest conflict: {key}")
                    return
            try:
                self.store.put(key, body, info, content_type, None if old is None else old.etag)
                return
            except Conflict:
                pass  # re-read the winner; never overwrite on a stale ETag
        raise RuntimeError(f"latest publication contention: {key}")

    def image(self, target, path):
        if target not in ("macos-aarch64", "macos-x86_64"):
            raise ValueError("unsupported DMG target")
        path = Path(path)
        self.canonical(path.parent, target)
        body = path.read_bytes()
        if not body or path.is_symlink():
            raise ValueError("expected a nonempty regular DMG")
        key = f"app/{self.version}/Herdr-{target}.dmg"
        legacy = f"app/{self.version}/Herdr.dmg" if target == "macos-aarch64" else None
        old, previous = self.store.get(key), self.store.get(legacy) if legacy else None
        if old:
            body = self.adopt(old, body, target)
        elif previous:
            body = self.adopt(previous, body, target)
        self.check_reference(target, body)
        if previous and previous.body != body:
            raise RuntimeError("existing versioned ARM aliases disagree")
        if old is None:
            try:
                self.store.put(key, body, self.info(body, target), "application/x-apple-diskimage")
            except Conflict:
                winner = self.store.get(key)
                if winner is None:
                    raise RuntimeError("conditional DMG winner disappeared")
                body = self.adopt(winner, body, target)
                self.check_reference(target, body)
        if legacy:
            self.immutable(legacy, body, self.info(body, target), "application/x-apple-diskimage")
        # The retained Actions artifact and final manifest use committed bytes,
        # including when a retry rebuilt/signature-timestamped another image.
        if path.read_bytes() != body:
            path.write_bytes(body)
        for name in (f"Herdr-{target}.dmg", *(["Herdr.dmg"] if legacy else [])):
            self.advance(f"app/{name}", body, self.info(body, target), "application/x-apple-diskimage")

    def release(self, directory, base):
        self.canonical()
        tar_doc = json.loads(asset(self.store, self.batch, "manifest.json", public=True))
        if any(entry["url"] != f"{base.rstrip('/')}/app/{self.version}/herdr-app-{target}.tar.gz"
               for target, entry in tar_doc["targets"].items()):
            raise RuntimeError("DMG release base differs from the committed updater batch")
        doc = manifest(self.version, directory, base)
        doc["release_batch"] = batch_id(self.batch)
        for target, value in doc["targets"].items():
            keys = [f"app/{self.version}/Herdr-{target}.dmg"]
            if target == "macos-aarch64":
                keys.append(f"app/{self.version}/Herdr.dmg")
            for key in keys:
                item = self.store.get(key)
                if item is None or sha(item.body) != value["sha256"]:
                    raise RuntimeError(f"remote DMG checksum mismatch: {key}")
                if item.metadata != self.info(item.body, target):
                    raise RuntimeError(f"remote DMG batch/source/input mismatch: {key}")
            # The manifest command is also a public entry point. A failed
            # image/website-alias upload must not be advertised as complete
            # just because both immutable images already exist. Newer aliases
            # are fine when retrying an older release: never roll them back.
            names = [f"Herdr-{target}.dmg"]
            if target == "macos-aarch64":
                names.append("Herdr.dmg")
            for name in names:
                key = f"app/{name}"
                alias = self.store.get(key)
                if alias is None:
                    raise RuntimeError(f"website alias not published: {key}; retry image publication first")
                version = self.alias_version(key, alias)
                if version_key(version) < version_key(self.version):
                    raise RuntimeError(f"website alias still at {version}: {key}; retry image publication first")
                if version_key(version) == version_key(self.version) and sha(alias.body) != value["sha256"]:
                    raise RuntimeError(f"website alias checksum mismatch: {key}")
        body = (json.dumps(doc, indent=2) + "\n").encode()
        info = self.info(body, "manifest")
        self.immutable(f"app/{self.version}/dmg.json", body, info, "application/json")
        self.advance("app/dmg/latest.json", body, info, "application/json", document=True)


if __name__ == "__main__":
    try:
        mode, version, *args = sys.argv[1:]
        publisher = Publisher(S3(os.environ["ENDPOINT"], os.environ["BUCKET"]), version, os.environ["GITHUB_SHA"])
        if mode == "image":
            target, path = args
            publisher.image(target, path)
        elif mode == "manifest":
            directory, base = args
            publisher.release(directory, base)
        else:
            raise ValueError("expected image or manifest")
    except (ValueError, KeyError, RuntimeError, OSError, subprocess.TimeoutExpired) as error:
        sys.exit(f"DMG publication failed: {error}")
