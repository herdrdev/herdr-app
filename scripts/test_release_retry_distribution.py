"""Release entry points with local atomic storage; no real R2, CDN or signing."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest

from publish_app import Publisher, asset, fetch, load
from publish_dmg import Publisher as DmgPublisher
from release_batch import batch_id, encoded, executable, inputs, seal_windows, sha, verify
from release_batch_test_fixtures import BASE, SOURCE, aws_fixture, complete, root_files, tar_bytes
from release_manifest import TARGETS
from test_dmg_publish_distribution import Store

ROOT = Path(__file__).resolve().parent.parent


class RetryTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="herdr-release-retry-")
        self.addCleanup(self.tmp.cleanup)
        self.work = Path(self.tmp.name)
        root_files(self.work)
        self.store = Store()

    def candidate(self, version="1.2.3", generation="A", source=SOURCE, suffix=""):
        directory = self.work / (version + generation + suffix)
        complete(directory, version, generation)
        batch, files = inputs(version, "0.1.11", directory, BASE, source, self.work)
        return Publisher(self.store, version, source), batch, files, directory

    def publish(self, value):
        p, batch, files, _ = value
        p.claim(batch, files)
        p.publish(batch)

    def assert_public_safe(self):
        for key in ("app/latest.json", "app/preview/latest.json"):
            item = self.store.get(key)
            if item is None:
                continue
            doc = json.loads(item.body)
            for target, entry in doc["targets"].items():
                name = f"app/{doc['version']}/herdr-app-{target}.tar.gz"
                self.assertEqual(sha(self.store.get(name).body), entry["sha256"])

    def test_identical_retry_is_noop_and_rebuilt_or_retagged_batch_is_rejected(self):
        a = self.candidate()
        self.publish(a)
        before = dict(self.store.data)
        writes = len(self.store.writes)
        self.publish(a)
        self.assertEqual(self.store.data, before)
        self.assertEqual(len(self.store.writes), writes)
        for b in (self.candidate(generation="B"), self.candidate(source="b" * 40, suffix="retag")):
            with self.assertRaisesRegex(RuntimeError, "same-version"):
                self.publish(b)
            self.assertEqual(self.store.data, before)
        self.assert_public_safe()

    def test_every_write_failure_before_and_after_commit_can_resume_exact_batch(self):
        candidate = self.candidate()
        self.publish(candidate)
        count = len(self.store.writes)
        self.assertGreater(count, 30)
        for at in range(count):
            for after in (False, True):
                with self.subTest(at=at, after=after):
                    self.store = Store()
                    p, batch, files, _ = candidate
                    p = Publisher(self.store, p.version, p.source)
                    original = self.store.put
                    calls = 0
                    def fault(*args, **kwargs):
                        nonlocal calls
                        n = calls
                        calls += 1
                        if n == at and not after:
                            raise RuntimeError("before write")
                        original(*args, **kwargs)
                        if n == at and after:
                            raise RuntimeError("after commit / uncertain response")
                    self.store.put = fault
                    with self.assertRaises(RuntimeError):
                        p.claim(batch, files)
                        p.publish(batch)
                    self.assert_public_safe()
                    committed = {k: v for k, v in self.store.data.items() if "/1.2.3/" in k}
                    self.store.put = original
                    p.claim(batch, files)
                    p.publish(batch)
                    for key, item in committed.items():
                        self.assertEqual(self.store.data[key], item)
                    self.assert_public_safe()

    def test_competing_batch_cannot_mix_partial_versioned_assets_or_manifests(self):
        a, b = self.candidate(), self.candidate(generation="B")
        p, batch, files, _ = a
        p.claim(batch, files)
        self.store.fail.add("app/1.2.3/manifest.json")
        with self.assertRaises(RuntimeError):
            p.publish(batch)
        before = dict(self.store.data)
        self.assertIsNone(self.store.get("app/latest.json"))
        with self.assertRaisesRegex(RuntimeError, "same-version"):
            self.publish(b)
        self.assertEqual(self.store.data, before)
        self.store.fail.clear()
        # Exact persisted signed inputs work after all local Actions files vanish.
        for path in a[3].iterdir():
            path.unlink()
        p.publish(load(self.store, p.version, p.source))
        recovered = self.work / "recovered"
        fetch(self.store, p.version, p.source, "macos-x86_64", recovered)
        self.assertEqual((recovered / batch["targets"]["macos-x86_64"]["archive"]).read_bytes(),
                         files["herdr-app-macos-x86_64.tar.gz"])
        self.assert_public_safe()

    def test_late_old_tag_and_equal_precedence_build_never_roll_back_any_pointer(self):
        old, new = self.candidate(), self.candidate(version="2.0.0")
        self.publish(new)
        pointers = {k: v for k, v in self.store.data.items() if k.count("/") == 1 or k.endswith("/latest.json")}
        self.publish(old)
        for key, item in pointers.items():
            self.assertEqual(self.store.get(key), item)
        one = self.candidate(version="3.0.0+one")
        two = self.candidate(version="3.0.0+two")
        self.publish(one)
        with self.assertRaisesRegex(RuntimeError, "same-version latest"):
            self.publish(two)
        self.assertEqual(json.loads(self.store.get("app/latest.json").body)["version"], "3.0.0+one")

    def test_concurrent_same_version_and_different_version_with_stale_etags(self):
        for equal in (True, False):
            self.store = Store()
            a = self.candidate(suffix=str(equal))
            b = self.candidate(generation="B", suffix=str(equal)) if equal else self.candidate(version="2.0.0", suffix=str(equal))
            if equal:
                self.store.barrier_key = "app/1.2.3/release-batch.json"
            else:
                self.publish(self.candidate(version="1.0.0", suffix=str(equal)))
                self.store.barrier_key = "app/latest.json"
            self.store.barrier = threading.Barrier(2)
            def run(value):
                try:
                    self.publish(value)
                    return "success"
                except RuntimeError:
                    return "conflict"
            with ThreadPoolExecutor(max_workers=2) as pool:
                results = list(pool.map(run, (a, b)))
            self.assertCountEqual(results, ["success", "conflict"] if equal else ["success", "success"])
            self.assert_public_safe()
            if not equal:
                for key in ("app/latest.json", "app/preview/latest.json", "app/install.sh", "app/install.ps1"):
                    item = self.store.get(key)
                    self.assertEqual(json.loads(item.body)["version"] if key.endswith(".json") else item.metadata["version"], "2.0.0")

    def test_installer_versions_are_in_bytes_so_content_etags_cannot_hide_an_advance(self):
        a, b, c = self.candidate(), self.candidate(version="2.0.0"), self.candidate(version="1.5.0")
        self.publish(a)
        stale = self.store.get("app/install.sh")
        self.publish(b)
        self.assertNotEqual(stale.etag, self.store.get("app/install.sh").etag)
        self.publish(c)
        self.assertEqual(self.store.get("app/install.sh").metadata["version"], "2.0.0")
        self.assertEqual(a[2]["install.sh"].splitlines()[0], b"#!/bin/sh")
        self.assertEqual(a[2]["install.sh"].splitlines()[2:], (self.work / "distribution/install.sh").read_bytes().splitlines()[1:])

    def test_unknown_legacy_alias_or_version_provenance_fails_closed(self):
        value = self.candidate()
        for key in ("app/1.2.3/manifest.json", "app/1.2.3/Herdr.dmg"):
            self.store = Store()
            self.store.put(key, b"legacy", {}, "application/octet-stream")
            before = dict(self.store.data)
            value = self.candidate(suffix=key.rsplit('/', 1)[1])
            with self.assertRaisesRegex(RuntimeError, "provenance"):
                self.publish(value)
            self.assertEqual(self.store.data, before)
        self.store = Store()
        value = self.candidate(suffix="alias")
        self.store.put("app/install.sh", b"unidentifiable script", {}, "text/plain")
        with self.assertRaisesRegex(RuntimeError, "legacy installer"):
            self.publish(value)
        self.assertIsNone(self.store.get("app/latest.json"))
        self.assertEqual(self.store.get("app/install.sh").body, b"unidentifiable script")

    def test_exact_legacy_installer_program_can_migrate_without_behavior_change(self):
        for name in ("install.sh", "install.ps1"):
            self.store.put(f"app/{name}", (self.work / "distribution" / name).read_bytes(), {}, "text/plain")
        self.publish(self.candidate())
        self.assertEqual(self.store.get("app/install.sh").metadata["version"], "1.2.3")

    def test_unsigned_or_stale_mac_receipt_and_missing_windows_receipt_rejected_before_write(self):
        for mutation in ("unsigned", "stale", "missing-windows"):
            directory = self.work / mutation
            complete(directory)
            if mutation == "missing-windows":
                (directory / "herdr-app-windows-x86_64.build.json").unlink()
            else:
                path = directory / "herdr-app-macos-aarch64.build.json"
                data = json.loads(path.read_text())
                if mutation == "unsigned":data.pop("signing")
                else:data["archive_sha256"] = "0" * 64
                path.write_bytes(encoded(data))
            with self.assertRaises((ValueError, OSError)):
                inputs("1.2.3", "0.1.11", directory, BASE, SOURCE, self.work)
        self.assertEqual(self.store.data, {})

    def test_nonmac_receipt_cannot_label_another_target(self):
        directory = self.work / 'wrong-target'
        complete(directory)
        path = directory / 'herdr-app-linux-aarch64.build.json'
        data = json.loads(path.read_text());data['target'] = 'linux-x86_64';path.write_bytes(encoded(data))
        with self.assertRaisesRegex(ValueError, 'receipt mismatch'):
            inputs('1.2.3', '0.1.11', directory, BASE, SOURCE, self.work)
        self.assertEqual(self.store.data, {})

    def test_workflow_keeps_windows_signature_check_before_sealing_and_uploads_pair(self):
        workflow = (ROOT / '.github/workflows/release.yml').read_text()
        windows = workflow.split('  sign-windows:\n',1)[1].split('  sign-macos:\n',1)[0]
        self.assertLess(windows.index('verify-windows'), windows.index('azure/login'))
        self.assertLess(windows.index('Get-AuthenticodeSignature'), windows.index('seal-windows'))
        self.assertIn('dist/herdr-app-windows-x86_64.build.json', windows.split('actions/upload-artifact',1)[1])
        self.assertIn('environment: signing', windows)
        self.assertNotIn('seal-windows dist/herdr-app-windows-x86_64.tar.gz dist/herdr-app-windows-x86_64.build.json "${GITHUB_REF_NAME#v}"', windows)

    def test_dmg_same_version_source_but_different_signed_input_is_rejected(self):
        a, b = self.candidate(), self.candidate(generation="B")
        self.publish(a)
        p = DmgPublisher(self.store, "1.2.3", SOURCE)
        for target in ("macos-aarch64", "macos-x86_64"):
            (a[3] / f"Herdr-{target}.dmg").write_bytes(b"FAKE_DMG" + a[2][f"herdr-app-{target}.tar.gz"])
            p.image(target, a[3] / f"Herdr-{target}.dmg")
        p.release(a[3], BASE)
        before = dict(self.store.data)
        for target in ("macos-aarch64", "macos-x86_64"):
            (b[3] / f"Herdr-{target}.dmg").write_bytes(b"FAKE_DMG" + b[2][f"herdr-app-{target}.tar.gz"])
            with self.assertRaisesRegex(RuntimeError, "signed tar batch"):
                p.image(target, b[3] / f"Herdr-{target}.dmg")
        self.assertEqual(self.store.data, before)
        doc = json.loads(self.store.get("app/dmg/latest.json").body)
        self.assertEqual(doc["release_batch"], batch_id(a[1]))
        for target in ("macos-aarch64", "macos-x86_64"):
            dmg = self.store.get(f"app/1.2.3/Herdr-{target}.dmg").body
            self.assertEqual(dmg[8:], self.store.get(f"app/1.2.3/herdr-app-{target}.tar.gz").body)

    def test_windows_receipt_seals_post_authenticode_archive_and_keeps_uninstaller(self):
        directory = self.work / "windows"
        complete(directory)
        archive, receipt = (directory / f"herdr-app-windows-x86_64{s}" for s in (".tar.gz", ".build.json"))
        old = json.loads(receipt.read_text())
        body = tar_bytes({"herdr-app/herdr-app.exe": b"synthetic authenticode signed executable",
                          "herdr-app/uninstall.ps1": (ROOT / 'distribution/uninstall.ps1').read_bytes()})
        archive.write_bytes(body)
        with self.assertRaises(ValueError):verify(archive, receipt, "windows-x86_64", "1.2.3")
        seal_windows(archive, receipt, "1.2.3")
        new = verify(archive, receipt, "windows-x86_64", "1.2.3")
        self.assertEqual(new["before_signing"]["archive_sha256"], old["archive_sha256"])
        with tarfile.open(archive) as tar:self.assertEqual(tar.extractfile("herdr-app/uninstall.ps1").read(), (ROOT / 'distribution/uninstall.ps1').read_bytes())

    def test_missing_or_corrupt_durable_input_blocks_all_publication(self):
        value = self.candidate()
        p, batch, files, _ = value
        p.claim(batch, files)
        key = 'app/.release-inputs/' + batch['files']['herdr-app-macos-x86_64.tar.gz']['sha256']
        original = self.store.data.pop(key)
        with self.assertRaisesRegex(RuntimeError, 'committed asset'):
            p.publish(batch)
        self.assertIsNone(self.store.get('app/latest.json'))
        self.store.data[key] = type(original)(b'corrupted', original.etag, original.metadata)
        with self.assertRaisesRegex(RuntimeError, 'committed asset'):
            p.publish(batch)
        self.assertIsNone(self.store.get('app/latest.json'))

    def test_versioned_manifest_is_last_for_both_local_and_reloaded_batch_order(self):
        for reload in (False, True):
            self.store = Store()
            p, batch, files, _ = self.candidate(suffix=str(reload))
            p.claim(batch, files)
            if reload:
                batch = load(self.store, p.version, p.source)
            self.store.fail.add('app/1.2.3/changelog.md')
            with self.assertRaises(RuntimeError):p.publish(batch)
            self.assertIsNone(self.store.get('app/1.2.3/manifest.json'))
            self.assertIsNone(self.store.get('app/latest.json'))


class CliConcurrencyTests(unittest.TestCase):
    def test_real_workflow_upload_two_processes_conditional_storage_and_fetch(self):
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        upload = workflow.split("      - name: Upload\n        run: |\n", 1)[1]
        upload = "\n".join(line[10:] for line in upload.splitlines() if line.startswith("          "))
        self.assertIn("scripts/publish_app.py publish", upload)
        self.assertNotIn("s3 cp", upload)
        with tempfile.TemporaryDirectory(prefix="herdr-release-cli-") as tmp:
            root = Path(tmp)
            (root / "bin").mkdir()
            aws_fixture(root / "bin/aws")
            db = root / "bucket.sqlite"
            env = {"HOME":tmp,"PATH":f"{root}/bin:{Path(sys.executable).parent}:/usr/bin:/bin",
                   "PYTHONDONTWRITEBYTECODE":"1","AWS_EC2_METADATA_DISABLED":"true", "TEST_BUCKET":str(db),
                   "ENDPOINT":"https://local.invalid", "BUCKET":"fixture", "GITHUB_SHA":SOURCE,
                   "RELEASES_URL":BASE}
            def workspace(name, version, generation):
                p = root / name
                p.mkdir();root_files(p);complete(p / "dist", version, generation)
                (p / "scripts").symlink_to(ROOT / "scripts")
                return p
            a = workspace("A", "1.2.3", "A")
            b = workspace("B", "1.2.3", "B")
            # CLI root is the checkout of the helper, matching actual Actions.
            # Use identical checked-in changelog/installers across workspaces.
            for path in (a, b):
                shutil.copy2(ROOT / "CHANGELOG.md", path / "CHANGELOG.md")
                for name in ("install.sh", "install.ps1"):
                    shutil.copy2(ROOT / "distribution" / name, path / "distribution" / name)
            def spawn(path, version="1.2.3", **flags):
                return subprocess.Popen(["/bin/bash", "-euo", "pipefail", "-c", upload], cwd=path,
                                        env=dict(env,GITHUB_REF_NAME="v"+version,**flags),stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
            flags={"BARRIER_KEY":"app/1.2.3/release-batch.json","BARRIER_DIR":str(root/"barrier")}
            procs=[spawn(a,**flags),spawn(b,**flags)]
            out=[p.communicate(timeout=60) for p in procs]
            self.assertCountEqual([p.returncode for p in procs],[0,1],str(out))
            with sqlite3.connect(db) as conn:
                rows=dict(conn.execute('SELECT key,body FROM objects'))
            doc=json.loads(rows['app/latest.json'])
            for target,entry in doc['targets'].items():self.assertEqual(sha(rows[f'app/1.2.3/herdr-app-{target}.tar.gz']),entry['sha256'])
            r=subprocess.run([sys.executable,str(ROOT/'scripts/publish_app.py'),'fetch','1.2.3','macos-x86_64',str(root/'fetch')],env=env,capture_output=True,text=True)
            self.assertEqual(r.returncode,0,r.stderr)
            self.assertEqual((root/'fetch/herdr-app-macos-x86_64.tar.gz').read_bytes(),rows['app/1.2.3/herdr-app-macos-x86_64.tar.gz'])
            # Independent OS processes also race on latest with different tags.
            c=workspace('C','2.0.0','C');d=workspace('D','3.0.0','D')
            flags={"BARRIER_KEY":"app/latest.json","BARRIER_DIR":str(root/"latest-barrier")}
            procs=[spawn(c,'2.0.0',**flags),spawn(d,'3.0.0',**flags)]
            out=[p.communicate(timeout=60) for p in procs]
            self.assertEqual([p.returncode for p in procs],[0,0],str(out))
            with sqlite3.connect(db) as conn:rows=dict(conn.execute('SELECT key,body FROM objects'))
            for key in ('app/latest.json','app/preview/latest.json'):self.assertEqual(json.loads(rows[key])['version'],'3.0.0')
            self.assertIn(b'Herdr release: 3.0.0',rows['app/install.sh'])
            # Older same batch can retry without changing any discoverable bytes.
            before={key:value for key,value in rows.items() if key.count('/')==1 or key.endswith('/latest.json')}
            # Select original winner by batch equality, not by the later process list.
            batch=json.loads(rows['app/1.2.3/release-batch.json'])
            winner=a if sha((a/'dist/herdr-app-macos-x86_64.tar.gz').read_bytes())==batch['files']['herdr-app-macos-x86_64.tar.gz']['sha256'] else b
            p=spawn(winner);stdout,stderr=p.communicate(timeout=60);self.assertEqual(p.returncode,0,stderr)
            with sqlite3.connect(db) as conn:rows=dict(conn.execute('SELECT key,body FROM objects'))
            for key,value in before.items():self.assertEqual(rows[key],value)
            # Failure before versioned manifest leaves a resumable durable
            # batch. Recover through the actual CLI after deleting local inputs.
            e=workspace('E','4.0.0','E')
            p=spawn(e,'4.0.0',FAIL_KEY='app/4.0.0/manifest.json')
            stdout,stderr=p.communicate(timeout=60)
            self.assertNotEqual(p.returncode,0)
            with sqlite3.connect(db) as conn:rows=dict(conn.execute('SELECT key,body FROM objects'))
            self.assertEqual(json.loads(rows['app/latest.json'])['version'],'3.0.0')
            shutil.rmtree(e/'dist')
            r=subprocess.run([sys.executable,str(ROOT/'scripts/publish_app.py'),'resume','4.0.0'],env=env,capture_output=True,text=True)
            self.assertEqual(r.returncode,0,r.stderr)
            with sqlite3.connect(db) as conn:rows=dict(conn.execute('SELECT key,body FROM objects'))
            doc=json.loads(rows['app/latest.json']);self.assertEqual(doc['version'],'4.0.0')
            for target,entry in doc['targets'].items():self.assertEqual(sha(rows[f'app/4.0.0/herdr-app-{target}.tar.gz']),entry['sha256'])


if __name__ == "__main__":
    unittest.main()
