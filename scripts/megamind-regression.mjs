// node --import ./megamind/mods/mm-space/dev/shims.mjs scripts/megamind-regression.mjs
// Exercise real mod modules against an in-memory local mm. No network or real profile.
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { state } from 'herdr';
import { Hub } from '../megamind/mods/mm-space/chat.js';
import { destination, shareSpace } from '../megamind/mods/mm-space/share.js';
import { projectOf } from '../megamind/mods/mm-space/inbox.js';
import { spaceKey } from '../megamind/mods/mm-space/binding.js';

const root = process.env.MEGAMIND_HOME = await mkdtemp(join(tmpdir(), 'mm-check-'));
try {
  await mkdir(join(root, 'mm'));
  await writeFile(join(root, 'mm/api.json'), JSON.stringify({ url: 'http://127.0.0.1:1', token: 'fake' }));
  let active = 'a', offline = true, reads = 0, paused;
  const passes = [];
  const catalog = () => ({ account: active, email: `${active}@test.invalid`, companies: [{ slug: 'team', user: active }],
    projects: { team: [{ id: 'app', folder: 'c:/work' }] } });
  const conv = { channel: 'general', last_message_at: '2026-01-01' };
  globalThis.fetch = async (url, options) => {
    const path = new URL(url).pathname;
    assert.equal(new URL(url).hostname, '127.0.0.1');
    if (path === '/v1/status') return Response.json({ signed_in: !!active, account: { id: active, email: catalog().email } });
    if (path.endsWith('/people')) return Response.json({ items: [{ id: active + '-peer', handle: active + '-peer' }] });
    if (path.endsWith('/conversations')) return Response.json({ items: [conv] });
    if (path.endsWith('/messages')) {
      reads++;
      if (offline) throw Error('offline');
      const body = active;
      if (paused) await paused;
      return Response.json({ items: [{ id: reads, body }] });
    }
    if (path.endsWith('/spaces')) return Response.json({ items: ['X', 'Y'].map((id) => ({ id, project_id: 'app' })) });
    if (path.endsWith('/passes')) {
      assert.equal(options.headers['Megamind-Account'], active);
      passes.push(path);
    }
    return Response.json({ items: [] });
  };
  const cx = { spawn: (fn) => fn(cx), notify() {} };
  localStorage.setItem('cache', '[{"slug":"old"}]');
  localStorage.setItem('seen:a', '{');
  const hub = new Hub();
  assert.deepEqual(hub.companies, []);
  await hub.load(catalog(), true);
  const open = () => hub.show(cx, { slug: 'team', with: 'general', kind: 'group' });
  await open();
  assert.ok(hub.unread(conv, 'team'));
  offline = false;
  await hub.load(catalog(), false);
  assert.equal(reads, 2);
  assert.equal(hub.messages[0].body, 'a');
  assert.equal(hub.open.readError, '');
  assert.ok(!hub.unread(conv, 'team'));
  let release;
  paused = new Promise((resolve) => { release = resolve; });
  const oldRequest = open();
  active = 'b';
  await hub.load(catalog(), false);
  release(); await oldRequest;
  assert.equal(hub.company('team').people[0].handle, 'b-peer');
  assert.equal(hub.open, null);
  assert.deepEqual(hub.messages, []);
  assert.ok(hub.unread(conv, 'team'));
  hub.refresh(cx, null);
  assert.equal(hub.company('team'), undefined);
  localStorage.setItem('cache', '{');
  assert.deepEqual(new Hub().companies, []);

  state.spaces = ['X', 'Y'].map((id) => ({ id, folder: 'C:\\Work', name: 'same' }));
  const records = { 'c:/work': { company: 'team', project: 'app', name: 'same', hub: { id: 'Y', account: 'b' } } };
  state.shared = { 'mm.catalog': catalog(), 'mm.spaces': records };
  assert.equal(projectOf(state.spaces[0], 'team'), 'app');
  await assert.rejects(shareSpace('X'), /verify/);
  assert.deepEqual(passes, []);
  for (const id of ['X','Y']) records[spaceKey('b', id)] = { ...records['c:/work'], folder: 'c:/work', account: 'b', hub: { id, account: 'b' } };
  await shareSpace('X'); await shareSpace('Y');
  assert.deepEqual(passes, ['/v1/companies/team/spaces/X/passes', '/v1/companies/team/spaces/Y/passes']);
  const target = destination('X');
  state.spaces[0].name = 'renamed';
  await assert.rejects(shareSpace('X', target), /changed/);
  active = 'c';
  await assert.rejects(shareSpace('X'), /account changed/);
  assert.equal(passes.length, 2);
  console.log('PASS: account isolation, corrupt cache, stale replies, reconnect, Windows paths and guest destinations');
} finally { await rm(root, { recursive: true, force: true }); }
