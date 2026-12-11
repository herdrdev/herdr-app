"""Non-macOS release archives, without host metadata or gzip timestamps.

Same bytes/paths and Python/zlib produce the same archive regardless of source
mtime, uid/gid or AppleDouble attributes. macOS signed bundles keep Apple's tar.
"""
import gzip
import os
from pathlib import Path
import sys
import tarfile
import tempfile


def pack(directory, destination, executable):
    directory, destination = Path(directory), Path(destination)
    if (directory.name != "herdr-app" or directory.is_symlink() or not directory.is_dir()
            or executable not in ("herdr-app", "herdr-app.exe")
            or not (directory / executable).is_file() or (directory / executable).is_symlink()
            or directory.resolve() in destination.resolve().parents):
        raise ValueError("expected an isolated herdr-app directory and an external archive")
    staged = None
    try:
        with tempfile.NamedTemporaryFile(dir=destination.parent, delete=False) as stream:
            staged = Path(stream.name)
            with gzip.GzipFile(filename="", mode="wb", fileobj=stream, mtime=0) as compressed:
                with tarfile.open(fileobj=compressed, mode="w|", format=tarfile.PAX_FORMAT) as tar:
                    for path in [directory, *sorted(directory.rglob("*"), key=lambda p: p.relative_to(directory).as_posix())]:
                        if path.name.startswith("._") or path.name == ".DS_Store":
                            continue
                        if path.is_symlink() or not (path.is_dir() or path.is_file()):
                            raise ValueError("unsupported portable archive entry")
                        relative = path.relative_to(directory.parent).as_posix()
                        entry = tarfile.TarInfo(relative)
                        entry.uid = entry.gid = entry.mtime = 0
                        entry.uname = entry.gname = ""
                        if path.is_dir():
                            entry.type, entry.mode = tarfile.DIRTYPE, 0o755
                            tar.addfile(entry)
                        else:
                            entry.mode = 0o755 if path == directory / executable else 0o644
                            entry.size = path.stat().st_size
                            with path.open("rb") as source:
                                tar.addfile(entry, source)
        os.replace(staged, destination)
    finally:
        if staged is not None:staged.unlink(missing_ok=True)


if __name__ == "__main__":
    try:pack(*sys.argv[1:])
    except (ValueError, OSError, tarfile.TarError) as error:sys.exit(f"portable archive: {error}")
