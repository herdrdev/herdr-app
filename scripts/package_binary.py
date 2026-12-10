"""Check a supported Linux/Windows executable's format/CPU without running it.

This is not a target runtime, ABI, or --version test. Cargo's fresh isolated
build and package metadata establish source/version for cross-target packages.
"""
import json
from pathlib import Path
import struct
import sys


def inspect(path, target):
    os_name, arch = target.split("-", 1)
    with Path(path).open("rb") as stream:
        size = stream.seek(0, 2)
        stream.seek(0)
        header = stream.read(64)
        if os_name == "linux":
            if (len(header) != 64 or header[:4] != b"\x7fELF"
                    or header[4:7] != b"\x02\x01\x01" or header[7] not in (0, 3)
                    or struct.unpack_from("<H", header, 16)[0] not in (2, 3)
                    or struct.unpack_from("<I", header, 20)[0] != 1
                    or struct.unpack_from("<H", header, 52)[0] != 64):
                raise ValueError("expected a Linux ELF64 little-endian executable")
            phoff = struct.unpack_from("<Q", header, 32)[0]
            phsize, phnum = struct.unpack_from("<HH", header, 54)
            if phoff < 64 or phsize != 56 or phnum == 0 or phoff + phsize * phnum > size:
                raise ValueError("invalid or truncated ELF program headers")
            machine = struct.unpack_from("<H", header, 18)[0]
            expected = {"x86_64": 62, "aarch64": 183}[arch]
            kind = "elf64-little-endian"
        elif os_name == "windows":
            if len(header) != 64 or header[:2] != b"MZ":
                raise ValueError("expected a Windows PE32+ executable")
            offset = struct.unpack_from("<I", header, 60)[0]
            if offset < 64 or offset > size - 26:
                raise ValueError("invalid PE header offset")
            stream.seek(offset)
            coff = stream.read(26)
            if (len(coff) != 26 or coff[:4] != b"PE\x00\x00"
                    or struct.unpack_from("<H", coff, 20)[0] < 112
                    or not struct.unpack_from("<H", coff, 22)[0] & 2
                    or coff[24:26] != b"\x0b\x02"):
                raise ValueError("expected a Windows PE32+ executable")
            sections = struct.unpack_from("<H", coff, 6)[0]
            optional = struct.unpack_from("<H", coff, 20)[0]
            if sections == 0 or offset + 24 + optional + sections * 40 > size:
                raise ValueError("invalid or truncated PE optional/section headers")
            machine = struct.unpack_from("<H", coff, 4)[0]
            expected = {"x86_64": 0x8664, "aarch64": 0xAA64}[arch]
            kind = "pe32+"
        else:
            raise ValueError("expected a supported Linux or Windows target")
        if machine != expected:
            raise ValueError(f"expected {target} machine {expected:#x}, found {machine:#x}")
    return {"binary_format": kind, "binary_architecture": arch}


if __name__ == "__main__":
    try:
        print(json.dumps(inspect(*sys.argv[1:])))
    except (OSError, ValueError, KeyError, struct.error) as error:
        sys.exit(f"package: {error}")
