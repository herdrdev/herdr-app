"""Desktop target selection through the native/default and explicit packer entry."""
import hashlib
import unittest

import test_distribution as fixtures


DESKTOP = {
    "x86_64-unknown-linux-gnu": "linux-x86_64",
    "x86_64-unknown-linux-musl": "linux-x86_64",
    "aarch64-unknown-linux-gnu": "linux-aarch64",
    "aarch64-unknown-linux-musl": "linux-aarch64",
    "x86_64-apple-darwin": "macos-x86_64",
    "aarch64-apple-darwin": "macos-aarch64",
    "x86_64-pc-windows-gnu": "windows-x86_64",
    "x86_64-pc-windows-gnullvm": "windows-x86_64",
    "x86_64-pc-windows-msvc": "windows-x86_64",
    "aarch64-pc-windows-gnullvm": "windows-aarch64",
    "aarch64-pc-windows-msvc": "windows-aarch64",
}
UNSUPPORTED = (
    "aarch64-linux-android", "x86_64-linux-android", "aarch64-unknown-linux-ohos",
    "x86_64-unknown-linux-ohos", "aarch64-apple-ios", "x86_64-apple-ios",
    "aarch64-apple-tvos", "aarch64-apple-visionos", "x86_64-unknown-freebsd",
    "aarch64-unknown-netbsd", "x86_64-unknown-openbsd", "x86_64-unknown-illumos",
    "x86_64-unknown-fuchsia", "x86_64-unknown-uefi", "aarch64-uwp-windows-msvc",
    "x86_64-uwp-windows-gnu", "x86_64-unknown-linux-gnux32", "aarch64-unknown-linux-gnu_ilp32",
    "x86_64-madeup-linux-gnu", "aarch64-pc-windows-android", "x86_64-linux-desktop",
)


class PackageTargetTests(unittest.TestCase):
    def setUp(self):
        self.fixture = fixtures.DistributionTests("test_supported_packages_still_try_build")
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.tree = self.fixture.package_checkout()

    def test_every_desktop_triple_reaches_cargo_with_correct_target_explicit_and_default(self):
        # Cargo deliberately stops here: these are selection tests, not foreign
        # runtime/build acceptance. Real format/native guards have separate tests.
        self.fixture.stub("cargo", 'echo "target selection reached cargo" >&2; exit 97')
        for triple, target in DESKTOP.items():
            for explicit in (False, True):
                with self.subTest(triple=triple, explicit=explicit):
                    os_name = "Darwin" if target.startswith("macos-") else "Linux" if target.startswith("linux-") else "MINGW64_NT"
                    q = self.fixture.run_script(self.tree / "scripts/package", os_name, triple.split("-")[0],
                                                *([triple] if explicit else []), rust_host=triple)
                    self.assertEqual(q.returncode, 97, q.stdout + q.stderr)
                    self.assertIn("for " + target, q.stdout)
                    self.assertIn("target selection reached cargo", q.stderr)

    def test_unsupported_os_and_lookalike_triples_stop_before_cargo_and_preserve_existing_pair(self):
        dist = self.tree / "dist"
        dist.mkdir()
        for name in ("herdr-app-linux-aarch64.tar.gz", "herdr-app-linux-aarch64.build.json"):
            (dist / name).write_bytes(b"existing known-good " + name.encode())
        def hashes():
            return {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in dist.iterdir() if p.is_file()}
        before = hashes()
        for triple in UNSUPPORTED:
            for explicit in (False, True):
                with self.subTest(triple=triple, explicit=explicit):
                    q = self.fixture.run_script(self.tree / "scripts/package", "Linux", "x86_64",
                                                *([triple] if explicit else []),
                                                rust_host="x86_64-unknown-linux-gnu" if explicit else triple)
                    self.assertEqual(q.returncode, 1, q.stdout + q.stderr)
                    self.assertIn("unsupported desktop target " + triple, q.stderr)
                    self.assertNotIn("unexpected build", q.stderr)
                    self.assertEqual(hashes(), before)


if __name__ == "__main__":
    unittest.main()
