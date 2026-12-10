"""Offline checks of the signed updater artifact boundary (no Apple credentials)."""
import hashlib
import json
from pathlib import Path
import re
import tarfile
import tempfile
import unittest
from unittest import mock
import subprocess

import macos_release

from release_manifest import manifest, TARGETS
from test_workflow_distribution import ROOT, job

from macos_release_test_fixtures import archive_fixture, complete_fixture, TEAM


def signed_matrix(workflow):
    block = job(workflow, "sign-macos")
    rows = re.findall(r"- \{ target: (macos-[\w]+), runner: ([\w.-]+) \}", block)
    targets = dict(rows)
    if set(targets) != {"macos-aarch64", "macos-x86_64"} or len(rows) != 2:
        raise ValueError("sign-macos must sign both macOS updater archives")
    if not targets["macos-x86_64"].endswith("-intel"):
        raise ValueError("Intel signing must retain its native runner")
    return targets


class ReleaseSigningBoundaryTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="herdr-sign-boundary-")
        self.addCleanup(self.tmp.cleanup)
        self.directory = Path(self.tmp.name)
        complete_fixture(self.directory)

    def publish_manifest(self):
        return manifest("1.2.3", "0.1.11", self.directory, "https://releases.example")

    def test_actual_workflow_signs_both_architectures(self):
        signed_matrix((ROOT / ".github/workflows/release.yml").read_text())

    def test_unsigned_intel_archive_never_enters_update_manifest(self):
        archive_fixture(self.directory, "macos-x86_64", signed=False)
        with self.assertRaises(ValueError): self.publish_manifest()

    def test_packing_pre_sign_bytes_is_not_a_signed_archive(self):
        archive_fixture(self.directory, "macos-x86_64", before_sign=True)
        with self.assertRaises(ValueError): self.publish_manifest()

    def test_pre_sign_or_stale_archive_checksum_is_rejected(self):
        archive_fixture(self.directory, "macos-aarch64", stale=True)
        with self.assertRaises(ValueError): self.publish_manifest()

    def test_manifest_hashes_final_signed_archives(self):
        result = self.publish_manifest()
        for target in ("macos-aarch64", "macos-x86_64"):
            path = self.directory / f"herdr-app-{target}.tar.gz"
            self.assertEqual(result["targets"][target]["sha256"], hashlib.sha256(path.read_bytes()).hexdigest())

    def test_missing_signing_row_is_detected_independently_of_build_and_dmg(self):
        text = (ROOT / ".github/workflows/release.yml").read_text()
        original = job(text, "sign-macos")
        changed = re.sub(r"^.*target: macos-x86_64.*\n", "", original, flags=re.M)
        with self.assertRaises(ValueError): signed_matrix(text.replace(original, changed, 1))

    def test_signing_and_consumers_keep_trust_and_artifact_boundaries(self):
        text = (ROOT / ".github/workflows/release.yml").read_text()
        signing, dmg, publish = (job(text, n) for n in ("sign-macos", "mac-dmg", "publish"))
        self.assertIn("github.event_name == 'push' && github.ref_type == 'tag' && github.triggering_actor == 'ogulcancelik'", signing)
        self.assertIn("environment: release", signing)
        self.assertNotIn("APPLE_CERTIFICATE", job(text, "build"))
        self.assertIn("macos_release.py sign '${{ matrix.target }}'", signing)
        self.assertIn("dist/herdr-app-${{ matrix.target }}.build.json", signing)
        self.assertNotIn("herdr-app-macos-aarch64", signing)
        self.assertIn("needs: [publish]", dmg)
        self.assertIn("scripts/publish_app.py fetch", dmg)
        self.assertLess(dmg.index("macos_release.py verify"), dmg.index("tar -xzf"))
        self.assertIn('"${GITHUB_REF_NAME#v}" --signature', dmg)
        self.assertIn("needs.sign-macos.result == 'success'", publish)
        self.assertIn("needs.ci-passed.result == 'success'", publish)
        self.assertIn("contents: read", text)


class SigningOperationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="herdr-sign-operation-")
        self.addCleanup(self.tmp.cleanup)
        self.directory = Path(self.tmp.name)
        self.archive = archive_fixture(self.directory, "macos-x86_64", signed=False)
        self.receipt = self.directory / "herdr-app-macos-x86_64.build.json"
        self.initial = (self.archive.read_bytes(), self.receipt.read_bytes())
        self.real_run = subprocess.run
        self.marker = b"TEST ONLY Developer ID " + TEAM.encode()
        self.calls = []

    def fake_tools(self, args, **kwargs):
        self.calls.append(args)
        if args[0] == str(ROOT / "scripts/mac-sign"):
            binary = Path(args[1]) / "Contents/MacOS/Herdr"
            binary.write_bytes(binary.read_bytes() + self.marker)
            return subprocess.CompletedProcess(args, 0)
        if args[0] == "/usr/bin/codesign":
            binary = Path(args[-1]) / "Contents/MacOS/Herdr"
            if not binary.read_bytes().endswith(b"TEST ONLY Developer ID " + TEAM.encode()):
                raise subprocess.CalledProcessError(1, args)
            if "--verify" in args:
                self.assertIn("=" + macos_release.REQUIREMENT, args)
                self.assertIn("anchor apple generic", macos_release.REQUIREMENT)
            return subprocess.CompletedProcess(args, 0, "", "Authority=Developer ID Application: TEST FIXTURE ONLY\n")
        return self.real_run(args, **kwargs)

    def sign(self):
        with mock.patch.object(macos_release.sys, "platform", "darwin"), mock.patch.object(macos_release.subprocess, "run", side_effect=self.fake_tools):
            macos_release.sign(self.archive, self.receipt, "macos-x86_64", "1.2.3")

    def unchanged(self):
        self.assertEqual((self.archive.read_bytes(), self.receipt.read_bytes()), self.initial)

    def test_actual_sign_operation_repacks_changed_bytes_and_updates_both_hashes(self):
        self.sign()
        data = macos_release.verify(self.archive, self.receipt, "macos-x86_64", "1.2.3")
        self.assertEqual(data["before_signing"]["archive_sha256"], hashlib.sha256(self.initial[0]).hexdigest())
        self.assertNotEqual(data["archive_sha256"], data["before_signing"]["archive_sha256"])
        with tarfile.open(self.archive) as archive:
            binary = archive.extractfile(macos_release.BINARY).read()
        self.assertTrue(binary.endswith(self.marker))
        self.assertEqual(data["packaged_executable_sha256"], hashlib.sha256(binary).hexdigest())
        # Both the staged bundle and the repacked archive were verified.
        self.assertEqual(sum("--verify" in call for call in self.calls), 2)
        self.assertFalse(any("security" in str(call[0]) for call in self.calls))

    def test_repacking_original_tar_after_signing_fails_before_replacing_artifacts(self):
        def wrong_pack(_app, output): output.write_bytes(self.initial[0])
        with mock.patch.object(macos_release, "pack", side_effect=wrong_pack), self.assertRaises(ValueError):
            self.sign()
        self.unchanged()

    def test_ad_hoc_fallback_or_another_team_cannot_be_uploaded(self):
        for marker in (b"AD HOC", b"TEST ONLY Developer ID OTHERTEAM"):
            with self.subTest(marker=marker):
                self.marker = marker
                with self.assertRaises(subprocess.CalledProcessError): self.sign()
                self.unchanged()

    def test_bad_input_receipt_is_rejected_before_calling_signer(self):
        data = json.loads(self.receipt.read_text()); data["archive_sha256"] = "0" * 64
        self.receipt.write_text(json.dumps(data))
        with self.assertRaises(ValueError): self.sign()
        self.assertEqual(self.calls, [])

    def test_target_version_or_symlink_cannot_substitute_for_expected_payload(self):
        for target, version in (("macos-aarch64", "1.2.3"), ("macos-x86_64", "1.2.4")):
            with self.subTest(target=target, version=version), self.assertRaises(ValueError):
                macos_release.verify(self.archive, self.receipt, target, version, signed=False)
        link = self.directory / "linked.tar.gz"; link.symlink_to(self.archive)
        with self.assertRaises(ValueError): macos_release.verify(link, self.receipt, "macos-x86_64", "1.2.3", signed=False)


if __name__ == "__main__": unittest.main()
