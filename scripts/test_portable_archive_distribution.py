"""Real foreign bytes through package and publisher, with portable metadata."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest

import test_distribution as fixtures
from release_batch import verify


class PortableArchiveTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        zig = shutil.which('zig')
        if zig is None:raise unittest.SkipTest('CI-pinned Zig is required for foreign fixture images')
        cls.tmp = tempfile.TemporaryDirectory(prefix='herdr-portable-images-')
        cls.addClassCleanup(cls.tmp.cleanup)
        folder = Path(cls.tmp.name)
        source = folder / 'entry.c';source.write_text('void entry(void) { for (;;) {} }\n')
        cls.images = {}
        for name, target in [('linux','aarch64-linux-gnu'), ('windows','x86_64-windows-gnu')]:
            path = folder / name
            args = [zig, 'cc', '-target', target, '-nostdlib', '-fno-stack-protector',
                    '-O2', '-Wl,-e,entry', str(source), '-o', str(path)]
            if name == 'linux':args.insert(5, '-static')
            q = subprocess.run(args, capture_output=True, text=True, timeout=60)
            if q.returncode:raise AssertionError(q.stderr)
            cls.images[name] = path

    def setUp(self):
        self.fixture = fixtures.DistributionTests('test_supported_packages_still_try_build')
        self.fixture.setUp();self.addCleanup(self.fixture.doCleanups)

    def pack(self, tree, image, triple, attributes=False):
        self.fixture.cargo_report(self.images[image])
        if attributes:
            cargo = self.fixture.bin / 'cargo'
            text = cargo.read_text()
            needle = 'path.parent.mkdir(parents=True,exist_ok=True)'
            self.assertIn(needle,text)
            text = text.replace(needle, needle + '\nimport subprocess\nsubprocess.run(["/usr/bin/xattr", "-w", "com.herdr.release.fixture", "synthetic metadata", str(path.parents[3] / "herdr-app")], check=True)')
            cargo.write_text(text)
        return self.fixture.run_script(tree / 'scripts/package','Darwin','x86_64',triple,
                                       rust_host='x86_64-apple-darwin')

    @unittest.skipUnless(sys.platform == 'darwin' and Path('/usr/bin/xattr').is_file(), 'actual macOS extended attributes required')
    def test_mac_cross_archives_ignore_appledouble_and_feed_real_publisher_verifier(self):
        for image, triple, target in [('linux','aarch64-unknown-linux-gnu','linux-aarch64'),
                                      ('windows','x86_64-pc-windows-msvc','windows-x86_64')]:
            with self.subTest(target=target):
                tree = self.fixture.package_checkout(real_binary_inspector=True)
                q = self.pack(tree,image,triple,attributes=True)
                self.assertEqual(q.returncode,0,q.stdout+q.stderr)
                archive = tree / f'dist/herdr-app-{target}.tar.gz'
                receipt = tree / f'dist/herdr-app-{target}.build.json'
                data = json.loads(receipt.read_text())
                verify(archive,receipt,target,data['version'])
                with tarfile.open(archive) as tar:
                    self.assertFalse(any(Path(m.name).name.startswith('._') for m in tar))
                    self.assertEqual(tar.extractfile(data['archive_member']).read(),self.images[image].read_bytes())

    def test_nonmac_tar_has_reproducible_headers_and_compression_for_identical_bytes(self):
        tree = self.fixture.package_checkout(real_binary_inspector=True)
        archive = tree / 'dist/herdr-app-linux-aarch64.tar.gz'
        os.utime(self.images['linux'],(123,123))
        q = self.pack(tree,'linux','aarch64-unknown-linux-gnu');self.assertEqual(q.returncode,0,q.stderr)
        first = archive.read_bytes()
        os.utime(self.images['linux'],(456,456))
        q = self.pack(tree,'linux','aarch64-unknown-linux-gnu');self.assertEqual(q.returncode,0,q.stderr)
        self.assertEqual(hashlib.sha256(first).hexdigest(),hashlib.sha256(archive.read_bytes()).hexdigest())
        with tarfile.open(archive) as tar:
            for member in tar:
                self.assertEqual((member.uid,member.gid,member.uname,member.gname,member.mtime),(0,0,'','',0))


if __name__ == '__main__':unittest.main()
