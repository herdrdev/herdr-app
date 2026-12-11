"""Conditional updater publication using a durable immutable signed-input batch.

Different same-version inputs are rejected, never silently adopted. `fetch`
recovers the committed signed inputs locally, including after Actions expiry.
Every new publisher must use this protocol; old workflow revisions still have
unconditional writes and must not be run against the same published namespace.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile

from dmg_manifest import version_key
from release_batch import LEGACY_INSTALLERS, batch_id, encoded, inputs, sha, source_sha, validate, verify
from release_store import Conflict, S3


def immutable(store, key, body, metadata, content_type="application/octet-stream"):
    old = store.get(key)
    if old is None:
        try:
            store.put(key, body, metadata, content_type)
        except Conflict:
            pass
        old = store.get(key)
    if old is None or old.body != body:
        raise RuntimeError(f"immutable release conflict or failed readback: {key}")


def load(store, version, source):
    version_key(version)
    item = store.get(f"app/{version}/release-batch.json")
    if item is None:
        raise RuntimeError("no committed signed-input batch; updater publication must finish first")
    try:
        return validate(json.loads(item.body), version, source)
    except (ValueError, TypeError, KeyError) as error:
        raise RuntimeError("unrecognized or conflicting committed release batch") from error


def asset(store, batch, name, public=False):
    ref = batch["files"][name]
    key = f"app/{batch['version']}/{name}" if public else f"app/.release-inputs/{ref['sha256']}"
    item = store.get(key)
    if item is None or sha(item.body) != ref["sha256"] or len(item.body) != ref["size"]:
        raise RuntimeError(f"missing or mismatched committed asset: {key}")
    return item.body


class Publisher:
    def __init__(self, store, version, source):
        version_key(version)
        source_sha(source)
        self.store, self.version, self.source = store, version, source

    def claim(self, batch, files):
        validate(batch, self.version, self.source)
        key = f"app/{self.version}/release-batch.json"
        existing = self.store.get(key)
        body = encoded(batch)
        if existing and existing.body != body:
            raise RuntimeError("different same-version signed batch; stop, fetch the committed inputs instead of rebuilding")
        # Both aliases must be understood before a permanent claim or any
        # staged blob, rather than discovering an unknown PS alias after SH.
        self.preflight_installers(batch, files)
        if existing is None:
            # No automatic legacy adoption: existing tags have no full-batch
            # evidence. A maintainer must decide migration outside this script.
            legacy = [f"app/{self.version}/{name}" for name in batch["files"]]
            legacy += [f"app/{self.version}/{name}" for name in ("Herdr.dmg", "Herdr-macos-aarch64.dmg", "Herdr-macos-x86_64.dmg", "dmg.json")]
            if any(self.store.get(name) is not None for name in legacy):
                # Another publisher may have committed after our missing read.
                # Accept only its exact same complete claim, never legacy data.
                existing = self.store.get(key)
                if existing is None:
                    raise RuntimeError("existing version without batch provenance; no backfill or overwrite")
                if existing.body != body:
                    raise RuntimeError("different same-version signed batch")
        for name, ref in batch["files"].items():
            value = files[name]
            if sha(value) != ref["sha256"] or len(value) != ref["size"]:
                raise ValueError("local input changed after validation")
            immutable(self.store, f"app/.release-inputs/{ref['sha256']}", value, {"sha256": ref["sha256"]})
        immutable(self.store, key, body, {"version": self.version, "source": self.source, "batch": batch_id(batch)}, "application/json")

    def installer_version(self, key, old, batch):
        name = key.rsplit("/", 1)[1]
        version = old.metadata.get("version")
        if version:
            marker = f"# Herdr release: {version} ({old.metadata.get('source')})\n".encode()
            if old.metadata.get("sha256") != sha(old.body) or marker not in old.body.splitlines(keepends=True)[:2]:
                raise RuntimeError(f"unverifiable installer alias: {key}")
            version_key(version)
            return version
        known_version, known_sha = LEGACY_INSTALLERS[name]
        if sha(old.body) == known_sha:
            return known_version
        if sha(old.body) == batch["legacy_installers"][name]:
            return None  # identical program; only add a version/source comment
        raise RuntimeError(f"unknown legacy installer: {key}; maintainer migration required")

    def preflight_installers(self, batch, files):
        for name in ("install.sh", "install.ps1"):
            key = "app/" + name
            old = self.store.get(key)
            if old is None:
                continue
            version = self.installer_version(key, old, batch)
            if (version is not None and version_key(version) == version_key(self.version)
                    and (version != self.version or old.body != files[name])):
                raise RuntimeError(f"same-version latest conflict: {key}")

    def advance(self, key, body, batch, document=False):
        name = key.rsplit("/", 1)[1]
        for _ in range(8):
            old = self.store.get(key)
            if old:
                if document:
                    version = json.loads(old.body)["version"]
                else:
                    version = self.installer_version(key, old, batch)
                if version is not None and version_key(version) > version_key(self.version):
                    return
                if version is not None and version_key(version) == version_key(self.version):
                    if version != self.version or old.body != body:
                        raise RuntimeError(f"same-version latest conflict: {key}")
                    return
            info = {"version": self.version, "source": self.source, "batch": batch_id(batch), "sha256": sha(body)}
            content = "application/json" if document else "text/x-shellscript" if name.endswith(".sh") else "text/plain"
            try:
                self.store.put(key, body, info, content, None if old is None else old.etag)
                # A concurrent newer publisher may already have advanced this
                # key. Its valid newer value is fine; never restore ours.
                return
            except Conflict:
                pass
        raise RuntimeError(f"latest publication contention: {key}")

    def publish(self, batch):
        if load(self.store, self.version, self.source) != batch:
            raise RuntimeError("batch changed")
        # Read every durable signed input before exposing any versioned output.
        files = {name: asset(self.store, batch, name) for name in batch["files"]}
        self.preflight_installers(batch, files)
        # The versioned manifest is itself a public reader entry point. Keep
        # it last regardless of local insertion order or canonical JSON order.
        for name in sorted(files, key=lambda name: (name == "manifest.json", name)):
            body = files[name]
            content = ("application/json" if name.endswith(".json") else "text/markdown" if name == "changelog.md"
                       else "text/x-shellscript" if name == "install.sh" else "text/plain" if name == "install.ps1"
                       else "application/octet-stream")
            immutable(self.store, f"app/{self.version}/{name}", body,
                      {"version": self.version, "source": self.source, "batch": batch_id(batch), "sha256": sha(body)},
                      content)
        # Verify all committed public bytes before any discoverable pointer.
        for name in files:
            asset(self.store, batch, name, public=True)
        for name in ("install.sh", "install.ps1"):
            # A late old tag must not replace even an unversioned legacy alias.
            versions = [json.loads(obj.body)["version"] for key in ("app/latest.json", "app/preview/latest.json")
                        if (obj := self.store.get(key)) is not None]
            if not any(version_key(v) > version_key(self.version) for v in versions):
                self.advance(f"app/{name}", files[name], batch)
        for key in ("app/latest.json", "app/preview/latest.json"):
            self.advance(key, files["manifest.json"], batch, document=True)


def fetch(store, version, source, target, directory):
    batch = load(store, version, source)
    if target not in batch["targets"]:
        raise ValueError("unknown target")
    # Do not let a DMG advertise a batch whose updater publication is incomplete.
    asset(store, batch, "manifest.json", public=True)
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    for name in batch["targets"][target].values():
        if name not in batch["files"]:
            continue  # executable digest, not a filename
        body = asset(store, batch, name, public=True)
        if body != asset(store, batch, name):
            raise RuntimeError("public input does not match durable batch")
        path = directory / name
        if path.is_symlink():
            raise ValueError("symlinked download destination")
        path.write_bytes(body)
    archive, receipt = (directory / batch["targets"][target][key] for key in ("archive", "receipt"))
    verify(archive, receipt, target, version)
    return batch


if __name__ == "__main__":
    try:
        command, version, *args = sys.argv[1:]
        store = S3(os.environ["ENDPOINT"], os.environ["BUCKET"])
        source = os.environ["GITHUB_SHA"]
        if command == "publish":
            core, directory, base = args
            batch, files = inputs(version, core, directory, base, source, Path(__file__).resolve().parent.parent)
            p = Publisher(store, version, source)
            p.claim(batch, files)
            p.publish(batch)
        elif command == "fetch":
            target, directory = args
            fetch(store, version, source, target, directory)
        elif command == "resume" and not args:
            # Explicit recovery uses only the already claimed signed bytes,
            # never a local rebuild. Keep the original source/version gates.
            Publisher(store, version, source).publish(load(store, version, source))
        else:
            raise ValueError("expected publish, fetch or resume")
    except (ValueError, RuntimeError, KeyError, OSError, tarfile.TarError, subprocess.TimeoutExpired) as error:
        sys.exit(f"app publication failed: {error}")
