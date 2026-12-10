"""Describe final signed inputs, without changing the public updater schema.

Receipts are assertions from the existing trusted build/sign jobs, not an Apple
signature verifier. macOS consumers still verify Apple's signature on macOS.
"""
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import posixpath
import re
import sys
import tarfile

from macos_release import verify as verify_macos
from release_manifest import TARGETS, manifest

ROOT = Path(__file__).resolve().parent.parent
# Anonymous production bytes verified against the v0.1.21 Git blobs at
# 4e6c8b3b3a146925aeae9069d4c06d328c2c44a1. No unknown legacy adoption.
LEGACY_INSTALLERS = {
    "install.sh": ("0.1.21", "b636d66cf54eb42e16e47fb2be419a9ff2ded0dc1ecc3db46fb2cc193dda92c2"),
    "install.ps1": ("0.1.21", "c973f34ec58fff5448d639da48f7a0a97a0cbb4f156d390cab141e9df889d59e"),
}


def sha(body):
    return hashlib.sha256(body).hexdigest()


def encoded(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode()


def source_sha(source):
    if not re.fullmatch(r"[0-9a-f]{40}(?:[0-9a-f]{24})?", source):
        raise ValueError("expected source commit SHA")
    return source


def executable(archive, member):
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        seen = set()
        for item in tar:
            name = item.name.rstrip("/")
            if (name in seen or name != posixpath.normpath(name)
                    or ".." in PurePosixPath(name).parts or name.startswith("/")
                    or not (name == "herdr-app" or name.startswith("herdr-app/"))
                    or not (item.isfile() or item.isdir())):
                raise ValueError("unsafe non-macOS archive member")
            seen.add(name)
        if not tar.getmember(member).isfile():
            raise ValueError("missing regular release executable")
        return tar.extractfile(member).read()


def windows_uninstaller(archive):
    try:
        body = executable(Path(archive).read_bytes(), "herdr-app/uninstall.ps1")
    except KeyError as error:
        raise ValueError("Windows archive is missing its uninstaller") from error
    # Windows Git checkouts can use CRLF while the Linux publisher sees LF.
    # Permit that text conversion only; missing/changed program bytes fail.
    if body.replace(b"\r\n", b"\n") != (ROOT / "distribution/uninstall.ps1").read_bytes().replace(b"\r\n", b"\n"):
        raise ValueError("Windows archive uninstaller differs from this source")


def verify(archive, receipt, target, version):
    if target.startswith("macos-"):
        return verify_macos(archive, receipt, target, version)
    archive, receipt = Path(archive), Path(receipt)
    if archive.is_symlink() or receipt.is_symlink():
        raise ValueError("symlinked release input")
    data = json.loads(receipt.read_text())
    member = "herdr-app/herdr-app" + (".exe" if target == "windows-x86_64" else "")
    binary = executable(archive.read_bytes(), member)
    if target == "windows-x86_64":
        windows_uninstaller(archive)
    if (target not in TARGETS or data.get("target") != target or data.get("version") != version or data.get("fresh") is not True
            or data.get("archive_member") != member or data.get("archive_sha256") != sha(archive.read_bytes())
            or data.get("packaged_executable_sha256") != sha(binary)):
        raise ValueError("release input/receipt mismatch")
    return data


def seal_windows(archive, receipt, version):
    """Called only after the signing job verified Authenticode with PowerShell."""
    archive, receipt = Path(archive), Path(receipt)
    data = json.loads(receipt.read_text())
    if (data.get("target") != "windows-x86_64" or data.get("version") != version
            or data.get("fresh") is not True or data.get("archive_member") != "herdr-app/herdr-app.exe"):
        raise ValueError("unexpected Windows signing input receipt")
    # Check before changing the receipt: a successful signature of the exe
    # does not prove repacking retained the installer/uninstaller contract.
    windows_uninstaller(archive)
    before = {key: data[key] for key in ("archive_sha256", "packaged_executable_sha256")}
    data.update(archive_sha256=sha(archive.read_bytes()),
                packaged_executable_sha256=sha(executable(archive.read_bytes(), data["archive_member"])),
                before_signing=before, signing={"kind": "authenticode", "target": "windows-x86_64"})
    receipt.write_bytes(encoded(data))
    verify(archive, receipt, "windows-x86_64", version)


def stamp(body, version, source):
    # Version is part of alias bytes, not just S3 metadata. A content ETag must
    # change when version changes, even if the installer program did not (ABA).
    first, sep, rest = body.partition(b"\n")
    if not sep:
        raise ValueError("expected a multiline installer")
    marker = f"# Herdr release: {version} ({source})\n".encode()
    return first + sep + marker + rest


def inputs(version, core, directory, base, source, root):
    source_sha(source)
    directory, root = Path(directory), Path(root)
    doc = manifest(version, core, directory, base)
    files, targets, legacy = {}, {}, {}
    for target in TARGETS:
        name = f"herdr-app-{target}.tar.gz"
        receipt = f"herdr-app-{target}.build.json"
        data = verify(directory / name, directory / receipt, target, version)
        files[name] = (directory / name).read_bytes()
        files[receipt] = (directory / receipt).read_bytes()
        targets[target] = {"archive": name, "receipt": receipt,
                           "executable_sha256": data["packaged_executable_sha256"]}
    # Match release_manifest.py's public bytes. Released POSIX installers read
    # version from the first field; only internal batch records sort keys.
    files["manifest.json"] = (json.dumps(doc, indent=2) + "\n").encode()
    files["changelog.md"] = (root / "CHANGELOG.md").read_bytes()
    for name in ("install.sh", "install.ps1"):
        raw = (root / "distribution" / name).read_bytes()
        legacy[name] = sha(raw)
        files[name] = stamp(raw, version, source)
    batch = {"schema": 1, "version": version, "source": source, "targets": targets,
             "files": {name: {"sha256": sha(body), "size": len(body)} for name, body in files.items()},
             "legacy_installers": legacy}
    return batch, files


def validate(batch, version, source):
    source_sha(source)
    expected = {f"herdr-app-{t}{suffix}" for t in TARGETS for suffix in (".tar.gz", ".build.json")}
    expected |= {"manifest.json", "changelog.md", "install.sh", "install.ps1"}
    if (batch.get("schema") != 1 or batch.get("version") != version or batch.get("source") != source
            or set(batch.get("targets", {})) != set(TARGETS) or set(batch.get("files", {})) != expected
            or set(batch.get("legacy_installers", {})) != {"install.sh", "install.ps1"}):
        raise ValueError("unrecognized or conflicting release batch")
    for value in batch["files"].values():
        if not re.fullmatch(r"[0-9a-f]{64}", value.get("sha256", "")) or type(value.get("size")) is not int or value["size"] <= 0:
            raise ValueError("invalid batch asset digest/size")
    for target, item in batch["targets"].items():
        if (item.get("archive") != f"herdr-app-{target}.tar.gz" or item.get("receipt") != f"herdr-app-{target}.build.json"
                or not re.fullmatch(r"[0-9a-f]{64}", item.get("executable_sha256", ""))):
            raise ValueError("invalid batch target")
    for value in batch["legacy_installers"].values():
        if not re.fullmatch(r"[0-9a-f]{64}", value):
            raise ValueError("invalid legacy installer digest")
    return batch


def batch_id(batch):
    return sha(encoded(batch))


if __name__ == "__main__":
    try:
        command, archive, receipt, version = sys.argv[1:]
        if command == "seal-windows":
            seal_windows(archive, receipt, version)
        elif command == "verify-windows":
            verify(archive, receipt, "windows-x86_64", version)
        else:
            raise ValueError("expected verify-windows or seal-windows")
    except (ValueError, KeyError, OSError, tarfile.TarError) as error:
        sys.exit(f"release receipt: {error}")
