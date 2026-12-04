"""Synthetic Mach-O/tar fixtures; signatures are metadata only, never Apple signed."""
import hashlib, io, json, plistlib, struct, tarfile
from release_manifest import TARGETS

TEAM = "2W9652Q7QR"


def archive_fixture(directory, target, signed=True, stale=False, before_sign=False):
    cpu = 0x0100000C if target == "macos-aarch64" else 0x01000007
    header = struct.pack("<8I", 0xFEEDFACF, cpu, 0, 2, 0, 0, 0, 0)
    signed_bytes = header + b"signed fixture"
    binary = signed_bytes if signed and not before_sign else header + b"unsigned fixture"
    info = plistlib.dumps({"CFBundleIdentifier": "dev.herdr.app", "CFBundleVersion": "1.2.3",
                           "CFBundleShortVersionString": "1.2.3", "CFBundleExecutable": "Herdr"})
    archive = directory / f"herdr-app-{target}.tar.gz"
    with tarfile.open(archive, "w:gz") as out:
        for name, data in {"Herdr.app/Contents/MacOS/Herdr": binary,
                           "Herdr.app/Contents/Info.plist": info}.items():
            member = tarfile.TarInfo(name); member.size = len(data)
            out.addfile(member, io.BytesIO(data))
    receipt = {"version": "1.2.3", "fresh": True,
               "archive_member": "Herdr.app/Contents/MacOS/Herdr",
               "archive_sha256": "0" * 64 if stale else hashlib.sha256(archive.read_bytes()).hexdigest(),
               "packaged_executable_sha256": hashlib.sha256(signed_bytes if signed else binary).hexdigest()}
    if signed:
        receipt["signing"] = {"kind": "developer-id-application", "team": TEAM,
                              "identifier": "dev.herdr.app", "target": target}
    (directory / f"herdr-app-{target}.build.json").write_text(json.dumps(receipt))
    return archive


def complete_fixture(directory):
    for target in TARGETS:
        if target.startswith("macos-"): archive_fixture(directory, target)
        else: (directory / f"herdr-app-{target}.tar.gz").write_bytes(target.encode())
