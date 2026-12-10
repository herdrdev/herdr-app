"""Offline release protocol fixtures. No real signing, credentials or network."""
import gzip
import hashlib
import io
import json
from pathlib import Path
import plistlib
import struct
import sys
import tarfile

from release_batch import encoded, inputs
from release_manifest import TARGETS

SOURCE = "a" * 40
BASE = "https://releases.example"
UNINSTALLER = (Path(__file__).resolve().parent.parent / 'distribution/uninstall.ps1').read_bytes()


def tar_bytes(members):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w") as tar:
        for name, body in members.items():
            entry = tarfile.TarInfo(name)
            entry.size = len(body)
            tar.addfile(entry, io.BytesIO(body))
    return gzip.compress(stream.getvalue(), mtime=0)


def complete(directory, version="1.2.3", generation="A"):
    directory = Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    for target in TARGETS:
        if target.startswith("macos-"):
            cpu = 0x0100000C if target == "macos-aarch64" else 0x01000007
            binary = struct.pack("<8I", 0xFEEDFACF, cpu, 0, 2, 0, 0, 0, 0) + (version + generation).encode()
            member = "Herdr.app/Contents/MacOS/Herdr"
            plist = plistlib.dumps({"CFBundleIdentifier": "dev.herdr.app", "CFBundleVersion": version,
                                    "CFBundleShortVersionString": version, "CFBundleExecutable": "Herdr"})
            members = {member: binary, "Herdr.app/Contents/Info.plist": plist}
        else:
            member = "herdr-app/herdr-app" + (".exe" if target.startswith("windows-") else "")
            binary = (target + version + generation).encode()
            members = {member: binary}
            if target.startswith("windows-"):
                members["herdr-app/uninstall.ps1"] = UNINSTALLER
        body = tar_bytes(members)
        receipt = {"version": version, "target": target, "fresh": True, "archive_member": member,
                   "archive_sha256": hashlib.sha256(body).hexdigest(),
                   "packaged_executable_sha256": hashlib.sha256(binary).hexdigest()}
        if target.startswith("macos-"):
            receipt["signing"] = {"kind": "developer-id-application", "team": "2W9652Q7QR",
                                  "identifier": "dev.herdr.app", "target": target}
        (directory / f"herdr-app-{target}.tar.gz").write_bytes(body)
        (directory / f"herdr-app-{target}.build.json").write_bytes(encoded(receipt))


def root_files(root):
    root = Path(root)
    (root / "distribution").mkdir(exist_ok=True)
    (root / "CHANGELOG.md").write_text("synthetic notes\n")
    (root / "distribution/install.sh").write_text("#!/bin/sh\necho synthetic\n")
    (root / "distribution/install.ps1").write_text("# synthetic installer\nWrite-Output synthetic\n")
    (root / "distribution/core-version").write_text("0.1.11\n")
    (root / "distribution/uninstall.ps1").write_bytes(UNINSTALLER)


def seed(store, directory, root, version="1.2.3", source=SOURCE):
    from publish_app import Publisher
    batch, files = inputs(version, "0.1.11", directory, BASE, source, root)
    p = Publisher(store, version, source)
    p.claim(batch, files)
    p.publish(batch)
    return batch, files


FAKE_AWS = r'''
import hashlib,json,os,pathlib,sqlite3,sys,time
a=sys.argv[1:];op=a[a.index('s3api')+1]
def opt(name):return a[a.index(name)+1] if name in a else None
def fail(code):
 print(f'An error occurred ({code}) when calling the {op} operation',file=sys.stderr);sys.exit(254)
c=sqlite3.connect(os.environ['TEST_BUCKET'],timeout=20,isolation_level=None)
c.execute('CREATE TABLE IF NOT EXISTS objects (key TEXT PRIMARY KEY, body BLOB, meta TEXT, etag TEXT)')
key=opt('--key')
if op=='get-object':
 row=c.execute('SELECT body,meta,etag FROM objects WHERE key=?',(key,)).fetchone()
 if row is None:
  if os.environ.get('DELAY_CLAIM') and key.endswith('/release-batch.json'):
   gate=pathlib.Path(os.environ['DELAY_CLAIM']);gate.touch()
   end=time.monotonic()+40
   while not gate.with_suffix('.release').exists():
    if time.monotonic()>end:fail('BarrierTimeout')
    time.sleep(.02)
  fail('NoSuchKey')
 pathlib.Path(a[-1]).write_bytes(row[0]);print(json.dumps({'Metadata':json.loads(row[1]),'ETag':row[2]}))
elif op=='list-objects-v2':
 print(json.dumps({'Contents':[{'Key':r[0]} for r in c.execute('SELECT key FROM objects WHERE key LIKE ?',(opt('--prefix')+'%',))]}))
elif op=='put-object':
 assert ('--if-match' in a) != ('--if-none-match' in a),'unconditional or ambiguous write'
 if key==os.environ.get('FAIL_KEY'):fail('ServiceUnavailable')
 if key==os.environ.get('BARRIER_KEY'):
  barrier=pathlib.Path(os.environ['BARRIER_DIR']);barrier.mkdir(exist_ok=True)
  (barrier/str(os.getppid())).touch()
  end=time.monotonic()+15
  while len(list(barrier.iterdir()))<2:
   if time.monotonic()>end:fail('BarrierTimeout')
   time.sleep(.01)
 body=pathlib.Path(opt('--body')).read_bytes();etag='"'+hashlib.md5(body).hexdigest()+'"'
 c.execute('BEGIN IMMEDIATE');old=c.execute('SELECT etag FROM objects WHERE key=?',(key,)).fetchone()
 if (opt('--if-none-match') and old) or (opt('--if-match') and (not old or old[0]!=opt('--if-match'))):
  c.execute('ROLLBACK');fail('PreconditionFailed')
 c.execute('INSERT OR REPLACE INTO objects VALUES (?,?,?,?)',(key,body,opt('--metadata'),etag));c.execute('COMMIT')
 print(json.dumps({'ETag':etag}))
else:fail('NotImplemented')
'''


def aws_fixture(path):
    path.write_text("#!" + sys.executable + "\n" + FAKE_AWS)
    path.chmod(0o755)
