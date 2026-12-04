"""Signed macOS updater archives. Only the isolated signing job holds Apple keys.

Portable checks bind the final archive to the signing job's receipt; they do not
replace Apple's signature verification, which runs before and after repacking
and again at the macOS DMG consumer. Never execute an artifact in a signing job.
"""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import plistlib
import posixpath
import struct
import subprocess
import sys
import tarfile
import tempfile
import os
import shutil

ROOT = Path(__file__).resolve().parent.parent
TARGETS = {"macos-aarch64": 0x0100000C, "macos-x86_64": 0x01000007}
TEAM = "2W9652Q7QR"
IDENTIFIER = "dev.herdr.app"
BINARY = "Herdr.app/Contents/MacOS/Herdr"
PLIST = "Herdr.app/Contents/Info.plist"
REQUIREMENT = f'anchor apple generic and certificate leaf[subject.OU] = "{TEAM}" and identifier "{IDENTIFIER}"'


def digest(path):
    result = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""): result.update(chunk)
    return result.hexdigest()


def archive_info(path, target, version):
    if target not in TARGETS: raise ValueError("unknown macOS target")
    with tarfile.open(path, "r:gz") as archive:
        names = set()
        for member in archive:
            name = member.name.rstrip("/")
            if (name in names or name != posixpath.normpath(name)
                    or ".." in PurePosixPath(name).parts or name.startswith("/")
                    or not (name in ("Herdr.app", "._Herdr.app") or name.startswith("Herdr.app/"))):
                raise ValueError("unsafe or duplicate macOS archive member")
            names.add(name)
            if member.issym() or member.islnk():
                # The updater bundle is self-contained, without framework
                # links. Never follow archive-controlled links with keys in scope.
                raise ValueError("links are not supported in this macOS updater bundle")
            elif not member.isfile() and not member.isdir():
                raise ValueError("unsupported macOS archive member")
        for name in (BINARY, PLIST):
            if not archive.getmember(name).isfile(): raise ValueError("missing regular app payload")
        binary = archive.extractfile(BINARY).read()
        info = plistlib.loads(archive.extractfile(PLIST).read())
    if (len(binary) < 32 or struct.unpack_from("<I", binary)[0] != 0xFEEDFACF
            or struct.unpack_from("<I", binary, 4)[0] != TARGETS[target]):
        raise ValueError("archive is not the expected thin Mach-O architecture")
    if (info.get("CFBundleIdentifier") != IDENTIFIER or info.get("CFBundleExecutable") != "Herdr"
            or info.get("CFBundleVersion") != version or info.get("CFBundleShortVersionString") != version):
        raise ValueError("app identity/version does not match this release")
    return hashlib.sha256(binary).hexdigest()


def verify(archive, receipt, target, version, signed=True):
    archive, receipt = Path(archive), Path(receipt)
    if archive.is_symlink() or receipt.is_symlink(): raise ValueError("symlinked release artifact")
    data = json.loads(receipt.read_text())
    binary_sha = archive_info(archive, target, version)
    if (data.get("version") != version or data.get("fresh") is not True
            or data.get("archive_member") != BINARY
            or data.get("archive_sha256") != digest(archive)
            or data.get("packaged_executable_sha256") != binary_sha):
        raise ValueError("archive/receipt do not describe the same final app bytes")
    expected = {"kind": "developer-id-application", "team": TEAM, "identifier": IDENTIFIER, "target": target}
    if signed and data.get("signing") != expected:
        raise ValueError("missing trusted signing-job receipt for macOS archive")
    return data


def signature(app):
    # Leading '=' tells codesign this is requirement source, not a filename.
    subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", "-R", "=" + REQUIREMENT, str(app)], check=True)
    result = subprocess.run(["/usr/bin/codesign", "-dvvv", str(app)], check=True, capture_output=True, text=True)
    if not any(line.startswith("Authority=Developer ID Application:") for line in result.stderr.splitlines()):
        raise ValueError("a Developer ID Application signature is required")


def extract(archive, destination):
    # archive_info validates paths first. Apple's tar consumes AppleDouble;
    # Python extractall would leave ._ files inside the sealed app bundle.
    subprocess.run(["/usr/bin/tar", "-xzf", str(Path(archive).resolve()), "-C", str(destination)], check=True)
    return destination / "Herdr.app"


def verify_signature(archive, receipt, target, version):
    if sys.platform != "darwin": raise ValueError("Apple signature verification requires macOS")
    verify(archive, receipt, target, version)
    with tempfile.TemporaryDirectory(prefix="herdr-verify-signed-") as folder:
        signature(extract(archive, Path(folder)))


def pack(app, archive):
    subprocess.run(["/usr/bin/tar", "-czf", str(archive), "-C", str(app.parent), "Herdr.app"], check=True)


def sign(archive, receipt, target, version):
    if sys.platform != "darwin": raise ValueError("macOS signing requires macOS")
    archive, receipt = Path(archive), Path(receipt)
    data = verify(archive, receipt, target, version, signed=False)
    unsigned = {"archive_sha256": data["archive_sha256"], "executable_sha256": data["packaged_executable_sha256"]}
    with tempfile.TemporaryDirectory(prefix="herdr-sign-archive-") as folder:
        work = Path(folder)
        app = extract(archive, work)
        subprocess.run([str(ROOT / "scripts/mac-sign"), str(app)], check=True)
        signature(app)
        final = work / "signed.tar.gz"
        pack(app, final)
        data.update(packaged_executable_sha256=digest(app / "Contents/MacOS/Herdr"), archive_sha256=digest(final),
                    signing={"kind": "developer-id-application", "team": TEAM, "identifier": IDENTIFIER, "target": target},
                    before_signing=unsigned)
        record = work / "signed.build.json"
        record.write_text(json.dumps(data, indent=2) + "\n")
        verify_signature(final, record, target, version)
        # Consumers are gated on this job's success. Neither artifact is
        # uploaded if repacking, verification or either replacement fails.
        with tempfile.NamedTemporaryFile(dir=archive.parent, delete=False) as stream:
            staged = Path(stream.name)
            with final.open("rb") as source:
                shutil.copyfileobj(source, stream)
        temporary = None
        try:
            os.replace(staged, archive)
            with tempfile.NamedTemporaryFile(mode="w", dir=receipt.parent, delete=False) as stream:
                temporary = Path(stream.name)
                stream.write(record.read_text())
            os.replace(temporary, receipt)
        finally:
            staged.unlink(missing_ok=True)
            if temporary is not None: temporary.unlink(missing_ok=True)
        verify(archive, receipt, target, version)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("sign", "verify"))
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("archive", type=Path)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("version")
    parser.add_argument("--signature", action="store_true")
    args = parser.parse_args()
    try:
        if args.command == "sign": sign(args.archive, args.receipt, args.target, args.version)
        elif args.signature: verify_signature(args.archive, args.receipt, args.target, args.version)
        else: verify(args.archive, args.receipt, args.target, args.version)
    except (ValueError, OSError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        sys.exit(f"macOS release: {error}")
