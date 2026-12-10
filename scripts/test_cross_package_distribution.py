"""Real foreign executable fixtures through scripts/package, not target runtimes."""
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import unittest

import test_distribution as fixtures
import package_binary


class CrossPackageTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        zig = shutil.which("zig")
        if zig is None:
            raise unittest.SkipTest("real ELF/PE fixture generation requires the CI-pinned Zig")
        cls.images = tempfile.TemporaryDirectory(prefix="herdr-foreign-images-")
        cls.addClassCleanup(cls.images.cleanup)
        folder = Path(cls.images.name)
        source = folder / "entry.c"
        source.write_text("void entry(void) { for (;;) {} }\n")
        cls.binaries = {}
        for target, name in (("aarch64-linux-musl", "arm-linux"),
                             ("x86_64-linux-musl", "intel-linux"),
                             ("x86_64-windows-gnu", "intel-windows.exe")):
            output = folder / name
            argv = [zig, "cc", "-target", target, "-nostdlib", "-fno-stack-protector",
                    "-O2", "-Wl,-e,entry", str(source), "-o", str(output)]
            if "linux" in target:
                argv.insert(5, "-static")
            q = subprocess.run(argv, capture_output=True, text=True, timeout=60)
            if q.returncode:
                raise AssertionError(f"real foreign fixture build failed: {argv}\n{q.stderr}")
            cls.binaries[name] = output

    def setUp(self):
        self.fixture = fixtures.DistributionTests("test_supported_packages_still_try_build")
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)

    def package(self, name, triple, **fault):
        tree = self.fixture.package_checkout(real_binary_inspector=True)
        self.fixture.cargo_report(self.binaries[name], **fault)
        q = self.fixture.run_script(tree / "scripts/package", "Darwin", "x86_64", triple,
                                    rust_host="x86_64-apple-darwin")
        return tree, q

    def test_cross_target_real_elf_and_pe_are_packed_without_execution(self):
        for name, triple, target, member, kind in (
            ("arm-linux", "aarch64-unknown-linux-musl", "linux-aarch64", "herdr-app/herdr-app", "elf64-little-endian"),
            ("intel-windows.exe", "x86_64-pc-windows-gnu", "windows-x86_64", "herdr-app/herdr-app.exe", "pe32+"),
        ):
            with self.subTest(target=target):
                tree, q = self.package(name, triple)
                self.assertEqual(q.returncode, 0, q.stdout + q.stderr)
                self.assertIn("not executing", q.stdout)
                with tarfile.open(tree / f"dist/herdr-app-{target}.tar.gz") as archive:
                    self.assertEqual(archive.extractfile(member).read(), self.binaries[name].read_bytes())
                    if target.startswith("windows"):
                        self.assertEqual(archive.extractfile("herdr-app/uninstall.ps1").read(),
                                         (fixtures.ROOT / "distribution/uninstall.ps1").read_bytes())
                receipt = json.loads((tree / f"dist/herdr-app-{target}.build.json").read_text())
                self.assertEqual(receipt["requested_triple"], triple)
                self.assertEqual(receipt["binary_format"], kind)
                self.assertEqual(receipt["version_verification"], "isolated-cargo-metadata")
                self.assertFalse(receipt["runtime_version_verified"])

    def test_cross_target_rejects_wrong_machine_or_format(self):
        for name in ("intel-linux", "intel-windows.exe"):
            with self.subTest(image=name):
                tree, q = self.package(name, "aarch64-unknown-linux-musl")
                self.assertNotEqual(q.returncode, 0)
                self.assertIn("expected", q.stderr)
                self.assertFalse((tree / "dist/herdr-app-linux-aarch64.tar.gz").exists())

    def test_foreign_target_format_is_independent_of_the_host_os(self):
        for os_name, host, image, triple, target in (
            ("Linux", "x86_64-unknown-linux-gnu", "intel-windows.exe", "x86_64-pc-windows-gnu", "windows-x86_64"),
            ("MINGW64_NT", "x86_64-pc-windows-msvc", "arm-linux", "aarch64-unknown-linux-musl", "linux-aarch64"),
        ):
            with self.subTest(host=host, target=target):
                tree = self.fixture.package_checkout(real_binary_inspector=True)
                self.fixture.cargo_report(self.binaries[image])
                q = self.fixture.run_script(tree / "scripts/package", os_name, "x86_64", triple, rust_host=host)
                self.assertEqual(q.returncode, 0, q.stdout + q.stderr)
                data = json.loads((tree / f"dist/herdr-app-{target}.build.json").read_text())
                self.assertFalse(data["runtime_version_verified"])
                self.assertEqual(data["compiler_host"], host)

    def test_cross_target_rejects_other_target_output_even_with_correct_image(self):
        tree, q = self.package("arm-linux", "aarch64-unknown-linux-musl",
                               artifact_triple="x86_64-unknown-linux-musl")
        self.assertNotEqual(q.returncode, 0)
        self.assertIn("requested target triple", q.stderr)
        self.assertFalse((tree / "dist/herdr-app-linux-aarch64.tar.gz").exists())

    def test_cross_target_rejects_wrong_cargo_version(self):
        _, q = self.package("arm-linux", "aarch64-unknown-linux-musl", wrong_version=True)
        self.assertNotEqual(q.returncode, 0)
        self.assertIn("metadata does not match", q.stderr)

    def test_cross_target_cannot_use_old_output_without_current_build_event(self):
        tree = self.fixture.package_checkout(real_binary_inspector=True)
        old = tree / "target/aarch64-unknown-linux-musl/release/herdr-app"
        old.parent.mkdir(parents=True)
        shutil.copy2(self.binaries["arm-linux"], old)
        self.fixture.cargo_report(old, report=False)
        q = self.fixture.run_script(tree / "scripts/package", "Darwin", "x86_64", "aarch64-unknown-linux-musl")
        self.assertNotEqual(q.returncode, 0)
        self.assertIn("Cargo did not report exactly one", q.stderr)
        self.assertFalse((tree / "dist/herdr-app-linux-aarch64.tar.gz").exists())

    def test_native_linux_and_windows_keep_runtime_version_check(self):
        # A mocked header-inspection boundary lets the shell executable stand
        # in for a native image on this test runner. This is not PE/ELF runtime
        # acceptance; the unmodified inspector is exercised above and below.
        for os_name in ("Linux", "MINGW64_NT"):
            with self.subTest(os=os_name):
                tree = self.fixture.package_checkout()
                path = tree / "fixture/herdr-app"
                self.fixture.program(path, "0.0.1")
                self.fixture.cargo_report(path)
                q = self.fixture.run_script(tree / "scripts/package", os_name, "x86_64")
                self.assertNotEqual(q.returncode, 0)
                self.assertIn("found herdr-app 0.0.1", q.stderr)
                self.assertNotIn("not executing", q.stdout)

    def test_native_header_validation_precedes_runtime_execution(self):
        for os_name, image in (("Linux", "arm-linux"), ("MINGW64_NT", "intel-linux")):
            with self.subTest(os=os_name):
                tree = self.fixture.package_checkout(real_binary_inspector=True)
                self.fixture.cargo_report(self.binaries[image])
                q = self.fixture.run_script(tree / "scripts/package", os_name, "x86_64")
                self.assertNotEqual(q.returncode, 0)
                self.assertIn("expected", q.stderr)
                self.assertNotIn("cannot verify executable version", q.stderr)

    def test_truncated_foreign_headers_are_rejected_without_execution(self):
        for name, target in (("arm-linux", "linux-aarch64"),
                             ("intel-windows.exe", "windows-x86_64")):
            with self.subTest(image=name):
                truncated = self.fixture.bin / name
                truncated.write_bytes(self.binaries[name].read_bytes()[:64])
                with self.assertRaises(ValueError):
                    package_binary.inspect(truncated, target)

    def test_native_mac_version_check_does_not_depend_on_caller_uname(self):
        hardware_arm = subprocess.run(["/usr/sbin/sysctl", "-n", "hw.optional.arm64"],
                                      capture_output=True, text=True).stdout.strip() == "1" if Path("/usr/sbin/sysctl").exists() else False
        arch = "arm64" if hardware_arm else "x86_64"
        triple = ("aarch64" if hardware_arm else "x86_64") + "-apple-darwin"
        tree = self.fixture.package_checkout()
        image = tree / "old-native"
        self.fixture.program(image, "0.0.1")
        self.fixture.cargo_report(image)
        self.fixture.stub("lipo", "echo " + arch)
        self.fixture.stub("otool", 'printf "cmd LC_BUILD_VERSION\\nminos 13.0\\n"')
        q = self.fixture.run_script(tree / "scripts/package", "Linux", "x86_64", triple, rust_host=triple)
        self.assertNotEqual(q.returncode, 0)
        self.assertIn("found herdr-app 0.0.1", q.stderr)
        self.assertNotIn("not executing", q.stdout)


if __name__ == "__main__":
    unittest.main()
