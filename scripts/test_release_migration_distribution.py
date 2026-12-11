"""Official .21 reader/alias snapshots to a synthetic next release, offline."""
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest

from publish_app import Publisher
from release_batch import inputs, seal_windows, verify
from release_batch_test_fixtures import BASE, SOURCE, aws_fixture, complete, root_files, tar_bytes
from test_dmg_publish_distribution import Store

ROOT = Path(__file__).resolve().parent.parent
SNAPSHOT = ROOT / 'scripts/fixtures/release-0.1.21'


class ReleaseMigrationTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='herdr-official-migration-')
        self.addCleanup(self.tmp.cleanup)
        self.work = Path(self.tmp.name)
        root_files(self.work)
        complete(self.work / 'dist', '0.1.22')
        self.batch, self.files = inputs('0.1.22', '0.1.11', self.work / 'dist', BASE, SOURCE, self.work)
        self.store = Store()
        self.pub = Publisher(self.store, '0.1.22', SOURCE)

    def snapshot(self):
        expected = json.loads((SNAPSHOT / 'provenance.json').read_text())['files']
        for name, ref in expected.items():
            self.assertEqual(hashlib.sha256((SNAPSHOT / name).read_bytes()).hexdigest(), ref['sha256'])
        for key in ('app/latest.json', 'app/preview/latest.json', 'app/0.1.21/manifest.json'):
            self.store.put(key, (SNAPSHOT / 'latest.json').read_bytes(), {}, 'application/json')
        for name in ('install.sh', 'install.ps1'):
            self.store.put('app/' + name, (SNAPSHOT / name).read_bytes(), {}, 'text/plain')

    def test_official_v021_snapshot_migrates_both_installers_and_channels(self):
        self.snapshot()
        old_version = self.store.get('app/0.1.21/manifest.json')
        self.pub.claim(self.batch, self.files)
        self.pub.publish(self.batch)
        for name in ('install.sh', 'install.ps1'):
            item = self.store.get('app/' + name)
            self.assertEqual(item.body, self.files[name])
            self.assertEqual(item.metadata['version'], '0.1.22')
        for key in ('app/latest.json', 'app/preview/latest.json'):
            doc = json.loads(self.store.get(key).body)
            self.assertEqual(doc['version'], '0.1.22')
            for target, entry in doc['targets'].items():
                body = self.store.get(f'app/0.1.22/herdr-app-{target}.tar.gz').body
                self.assertEqual(hashlib.sha256(body).hexdigest(), entry['sha256'])
        self.assertEqual(self.store.get('app/0.1.21/manifest.json'), old_version)

    def test_unknown_second_alias_stops_before_any_permanent_claim_or_asset(self):
        self.snapshot()
        old = self.store.data['app/install.ps1']
        self.store.data['app/install.ps1'] = type(old)(b'unknown PowerShell bytes', old.etag, {})
        before = dict(self.store.data)
        with self.assertRaisesRegex(RuntimeError, 'unknown legacy installer'):
            self.pub.claim(self.batch, self.files)
        self.assertEqual(self.store.data, before)

    def test_identical_claim_rereads_after_a_paused_absent_read(self):
        # Capture A's missing response, complete B, then return that old response
        # to A. This is the stale-read schedule reproduced by the two CLI users.
        get = self.store.get
        first = True
        def interleaved(key):
            nonlocal first
            if first and key == 'app/0.1.22/release-batch.json':
                first = False
                self.assertIsNone(get(key))
                other = Publisher(self.store, '0.1.22', SOURCE)
                other.claim(self.batch, self.files)
                other.publish(self.batch)
                return None
            return get(key)
        self.store.get = interleaved
        self.pub.claim(self.batch, self.files)
        before = dict(self.store.data)
        self.pub.publish(self.batch)
        self.assertEqual(self.store.data, before)

    def test_public_manifest_bytes_work_with_released_posix_version_reader(self):
        # Use the actual released reader, not a test reimplementation of sed.
        body = (SNAPSHOT / 'install.sh').read_text()
        reader = next(line for line in body.splitlines() if line.startswith('version=$(tr'))
        (self.work / 'latest.json').write_bytes(self.files['manifest.json'])
        q = subprocess.run(['/bin/sh', '-eu', '-c', reader + '\nprintf "%s" "$version"'],
                           env={'PATH':'/usr/bin:/bin', 'tmp':str(self.work)}, capture_output=True, text=True)
        self.assertEqual(q.returncode, 0, q.stderr)
        self.assertEqual(q.stdout, '0.1.22')

    def test_windows_seal_rejects_dropped_or_changed_uninstaller_before_receipt_write(self):
        for value in (None, b'not the checked-in Windows uninstaller'):
            with self.subTest(uninstaller=value):
                directory = self.work / ('missing' if value is None else 'changed')
                complete(directory)
                archive, receipt = (directory / ('herdr-app-windows-x86_64' + suffix)
                                    for suffix in ('.tar.gz', '.build.json'))
                original = receipt.read_bytes()
                members = {'herdr-app/herdr-app.exe': b'changed signing bytes'}
                if value is not None: members['herdr-app/uninstall.ps1'] = value
                archive.write_bytes(tar_bytes(members))
                with self.assertRaisesRegex(ValueError, 'uninstaller'):
                    seal_windows(archive, receipt, '1.2.3')
                self.assertEqual(receipt.read_bytes(), original)

    def test_actual_windows_repack_shell_rejects_exe_only_mutant_and_preserves_source_ps(self):
        workflow = (ROOT / '.github/workflows/release.yml').read_text().split('  sign-windows:\n',1)[1].split('  sign-macos:\n',1)[0]
        blocks = re.findall(r'      - run: \|\n((?:          .*\n)+)',workflow)
        before = next(b for b in blocks if 'verify-windows' in b)
        after = next(b for b in blocks if 'seal-windows' in b)
        unpack = '\n'.join(line[10:] for line in before.splitlines())
        repack = '\n'.join(line[10:] for line in after.splitlines())
        for mutation in (False, True):
            ws = self.work / ('mutant' if mutation else 'normal')
            ws.mkdir();root_files(ws);complete(ws/'dist')
            (ws/'Cargo.toml').write_text('version = "1.2.3"\n')
            (ws/'scripts').symlink_to(ROOT/'scripts')
            env = {'PATH':f'{Path(sys.executable).parent}:/usr/bin:/bin','HOME':str(ws),'PYTHONDONTWRITEBYTECODE':'1'}
            q = subprocess.run(['/bin/bash','-euo','pipefail','-c',unpack],cwd=ws,env=env,capture_output=True,text=True)
            self.assertEqual(q.returncode,0,q.stderr)
            binary=ws/'dist/herdr-app/herdr-app.exe';binary.write_bytes(binary.read_bytes()+b'FAKE_SIGNATURE')
            # Exercise a legitimate Windows checkout's CRLF in the real shell.
            ps=ws/'dist/herdr-app/uninstall.ps1';original=(ROOT/'distribution/uninstall.ps1').read_bytes()
            ps.write_bytes(original.replace(b'\r\n',b'\n').replace(b'\n',b'\r\n'))
            receipt=ws/'dist/herdr-app-windows-x86_64.build.json';old=receipt.read_bytes()
            command=repack
            if mutation:
                line=next(line for line in repack.splitlines() if 'portable_tar.py' in line)
                command=repack.replace(line,'tar -czf dist/herdr-app-windows-x86_64.tar.gz -C dist herdr-app/herdr-app.exe')
            q=subprocess.run(['/bin/bash','-euo','pipefail','-c',command],cwd=ws,env=env,capture_output=True,text=True)
            if mutation:
                self.assertNotEqual(q.returncode,0)
                self.assertIn('uninstaller',q.stderr)
                self.assertEqual(receipt.read_bytes(),old)
            else:
                self.assertEqual(q.returncode,0,q.stderr)
                verify(ws/'dist/herdr-app-windows-x86_64.tar.gz',receipt,'windows-x86_64','1.2.3')


class ReleaseMigrationCliTests(unittest.TestCase):
    def test_actual_upload_migrates_official_snapshot_and_two_identical_processes_survive_stale_missing_claim(self):
        workflow=(ROOT/'.github/workflows/release.yml').read_text()
        manifest_part=workflow.split('      - name: Manifest\n        run: |\n',1)[1].split('      - name:',1)[0]
        manifest_command='\n'.join(line[10:] for line in manifest_part.splitlines() if line.startswith('          '))
        block=workflow.split('      - name: Upload\n        run: |\n',1)[1]
        command='\n'.join(line[10:] for line in block.splitlines() if line.startswith('          '))
        with tempfile.TemporaryDirectory(prefix='herdr-migration-cli-') as tmp:
            ws=Path(tmp);root_files(ws);complete(ws/'dist','0.1.22')
            (ws/'Cargo.toml').write_text('version = "0.1.22"\n');(ws/'scripts').symlink_to(ROOT/'scripts')
            (ws/'bin').mkdir();aws_fixture(ws/'bin/aws')
            env={'HOME':tmp,'PATH':f'{ws}/bin:{Path(sys.executable).parent}:/usr/bin:/bin','PYTHONDONTWRITEBYTECODE':'1',
                 'AWS_EC2_METADATA_DISABLED':'true','ENDPOINT':'https://fixture.invalid','BUCKET':'fixture',
                 'RELEASES_URL':BASE,'GITHUB_SHA':SOURCE,'GITHUB_REF_NAME':'v0.1.22'}
            q=subprocess.run(['/bin/bash','-euo','pipefail','-c',manifest_command],cwd=ws,env=env,capture_output=True,text=True)
            self.assertEqual(q.returncode,0,q.stderr)
            def rows(database):
                with sqlite3.connect(database) as db:return db.execute('SELECT key,body,meta,etag FROM objects ORDER BY key').fetchall()
            def spawn(database,**extra):
                return subprocess.Popen(['/bin/bash','-euo','pipefail','-c',command],cwd=ws,
                                        env=dict(env,TEST_BUCKET=str(database),**extra),stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
            migrated=ws/'migrated.sqlite'
            with sqlite3.connect(migrated) as db:
                db.execute('CREATE TABLE objects (key TEXT PRIMARY KEY, body BLOB, meta TEXT, etag TEXT)')
                for key,name in [('app/latest.json','latest.json'),('app/preview/latest.json','latest.json'),
                                 ('app/0.1.21/manifest.json','latest.json'),('app/install.sh','install.sh'),('app/install.ps1','install.ps1')]:
                    body=(SNAPSHOT/name).read_bytes()
                    db.execute('INSERT INTO objects VALUES (?,?,?,?)',(key,body,'{}','"'+hashlib.md5(body).hexdigest()+'"'))
            p=spawn(migrated);stdout,stderr=p.communicate(timeout=90);self.assertEqual(p.returncode,0,stderr)
            data={row[0]:row[1] for row in rows(migrated)}
            for key in ('app/latest.json','app/preview/latest.json'):
                self.assertEqual(json.loads(data[key])['version'],'0.1.22')
                self.assertEqual(data[key],(ws/'dist/manifest.json').read_bytes())
            self.assertEqual(data['app/0.1.21/manifest.json'],(SNAPSHOT/'latest.json').read_bytes())
            for name in ('install.sh','install.ps1'):
                self.assertIn(b'Herdr release: 0.1.22',data['app/'+name])
            # A gets a stale absent response while B commits the exact inputs.
            database=ws/'race.sqlite';gate=ws/'absent-claim'
            a=spawn(database,DELAY_CLAIM=str(gate));deadline=time.monotonic()+20
            while not gate.exists():
                self.assertLess(time.monotonic(),deadline)
                time.sleep(.02)
            b=spawn(database);bo,be=b.communicate(timeout=90);self.assertEqual(b.returncode,0,be)
            winner=rows(database);gate.with_suffix('.release').touch()
            ao,ae=a.communicate(timeout=90);self.assertEqual(a.returncode,0,ae)
            self.assertEqual(rows(database),winner)


if __name__ == '__main__':
    unittest.main()
