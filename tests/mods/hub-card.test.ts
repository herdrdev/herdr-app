// P5: the board's card for a hub ticket (its hub, repos and analysis; «Aprobar arreglos»).
import { describe, it } from 'node:test';
import assert from 'node:assert';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { enT } from './i18n-en.ts';

const modelPath = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'defaults', 'mods', 'bond-board', 'model.js');
const model = await import(modelPath);
model.setTranslator(enT); // bond-board's texts in English

const hubTicket = {
  id: 't1', title: 'US', repo_url: 'https://github.com/o/hub.git', hub_url: 'https://github.com/o/hub.git',
  mode: 'hub', repos: [], target_branch: 'feat/t1', status: 'blocked', agent: 'pi', budget_usd: 1, timeout_minutes: 20,
};
const analysis = {
  status: 'gaps', hub: 'hub', created: false, warnings: ['w'], agent_summary: 'falta x', checked_at: 'now',
  repos: [{ name: 'front', path: 'repos/front', url: 'u', base: 'main', link: 'submodule' }],
  gaps: [
    { id: 'g1', kind: 'missing_repo', repo: 'x', message: 'falta x', fix: { action: 'hub_add', name: 'x', url: 'https://github.com/o/x.git', base_branch: 'main' } },
    { id: 'g2', kind: 'unsupported_url', repo: 'c', message: 'gitlab', fix: null },
  ],
};
const run = (over = {}) => ({
  id: 'r1', ticket_id: 't1', state: 'blocked', failure_reason: 'hub_incomplete', cost_usd: 0,
  created_at: '2026-11-11T10:00:00Z', hub_analysis: analysis, ...over,
});

describe('P5 board: hub cards', () => {
  it('a blocked hub run shows its hub, repos and gaps, and offers «Aprobar arreglos» (not the nudge)', () => {
    const [card] = model.buildCards([hubTicket], [run()]);
    assert.strictEqual(card.repo, 'hub o/hub · 1 repos');
    assert.deepStrictEqual(card.hub.repos, ['front']);
    assert.strictEqual(card.analysis.fixable, 1);
    assert.deepStrictEqual(card.analysis.gaps.map((g: { fixable: boolean }) => g.fixable), [true, false]);
    assert.strictEqual(card.canApprove, true);
    assert.strictEqual(card.canNudge, true, '«Desbloquear» sends instructions to the hub agent (review M-2)');
    assert.strictEqual(card.hubBlocked, true);
    assert.strictEqual(card.status, 'blocked');
  });

  it('without a fixable gap there is nothing to approve', () => {
    const only = { ...analysis, gaps: [analysis.gaps[1]] };
    const [card] = model.buildCards([hubTicket], [run({ hub_analysis: only })]);
    assert.strictEqual(card.canApprove, false);
  });

  it('«Seguir sin ellos» only when every gap is the hub agent\'s opinion', async () => {
    assert.strictEqual(model.buildCards([hubTicket], [run()])[0].canProceed, false, 'a fixed check (unsupported_url) must be fixed first');
    const opinion = { ...analysis, gaps: [{ ...analysis.gaps[0], fix: null }, { id: 'g3', kind: 'agent_not_ready', message: 'no', fix: null }] };
    assert.strictEqual(model.buildCards([hubTicket], [run({ hub_analysis: opinion })])[0].canProceed, true);
    assert.strictEqual(model.buildCards([hubTicket], [run({ state: 'running', failure_reason: null, hub_analysis: opinion })])[0].canProceed, false);
    const calls: unknown[] = [];
    await model.proceedHub(async (p: string, o: unknown) => { calls.push([p, o]); return {}; }, 'r 1');
    assert.deepStrictEqual(calls, [['/runs/r%201/hub/proceed', { method: 'POST', body: {} }]]);
  });

  it('an analyzing run sits in Ready and says so; a running hub run can be delivered', () => {
    const [a] = model.buildCards([hubTicket], [run({ state: 'analyzing', failure_reason: null, hub_analysis: null })]);
    assert.strictEqual(a.agentState, 'analyzing the hub…');
    const cols = model.groupByColumn([a]);
    assert.strictEqual(cols.find((c: { id: string }) => c.id === 'ready').cards.length, 1);
    const [r] = model.buildCards([hubTicket], [run({ state: 'running', failure_reason: null, hc_terminal: 'bond-r1/t1' })]);
    assert.strictEqual(r.canDeliver, undefined);
    assert.strictEqual(r.canOpen, true);
  });

  it('a delivered hub run shows each repo with its PR (and the hub)', () => {
    const states = {
      front: { url: 'u', base: 'main', branch: 'feat/t1', status: 'pr_opened', pr_url: 'https://github.com/o/front/pull/3', pr_number: 3 },
      back: { url: 'u', base: 'main', branch: 'feat/t1', status: 'no_changes' },
      _hub_: { url: 'u', base: 'main', branch: 'feat/t1', status: 'failed', error: 'push failed', hub: true },
    };
    const [c] = model.buildCards([hubTicket], [run({ state: 'blocked', failure_reason: 'delivery_failed: hub', repo_states: states })]);
    assert.deepStrictEqual(c.deliveries.map((d: { name: string; status: string; prNumber: number | null }) => [d.name, d.status, d.prNumber]), [
      ['front', 'pr_opened', 3], ['back', 'no_changes', null], ['hub', 'failed', null],
    ]);
    assert.strictEqual(c.canApprove, false);
    assert.strictEqual(c.canNudge, true);
  });

  it('a ticket that creates its hub shows its listed repos; a single-repo ticket is unchanged', () => {
    const created = { ...hubTicket, hub_url: null, repos: [{ url: 'https://github.com/o/a.git' }, { url: 'https://github.com/o/b.git' }] };
    const [c] = model.buildCards([created], []);
    assert.strictEqual(c.repo, 'new hub · 2 repos');
    assert.deepStrictEqual(c.hub.repos, ['a', 'b']);
    const single = { ...hubTicket, hub_url: null, mode: 'single', repos: [{ url: 'https://github.com/o/a.git' }], repo_url: 'https://github.com/o/a.git' };
    const [s] = model.buildCards([single], [run({ state: 'running', failure_reason: null, hub_analysis: null })]);
    assert.strictEqual(s.hub, null);
    assert.strictEqual(s.repo, 'o/a');
    assert.strictEqual(s.canFinish, true);
  });

  it('approving posts to the run\'s hub/approve endpoint', async () => {
    const calls: Array<[string, unknown]> = [];
    await model.approveHubFixes(async (p: string, o: unknown) => { calls.push([p, o]); return {}; }, 'r 1');
    assert.deepStrictEqual(calls, [['/runs/r%201/hub/approve', { method: 'POST', body: {} }]]);
  });

  it('Plan 2026-11-30 P3: outdated image enables «Actualizar contenedor…» only in waiting/blocked', async () => {
    const [w] = model.buildCards([hubTicket], [run({ state: 'waiting', container_name: 'c1', image_outdated: true })]);
    assert.strictEqual(w.imageOutdated, true);
    assert.strictEqual(w.canUpgrade, true);
    const [b] = model.buildCards([hubTicket], [run({ state: 'blocked', container_name: 'c1', image_outdated: true })]);
    assert.strictEqual(b.canUpgrade, true);
    const [r] = model.buildCards([hubTicket], [run({ state: 'running', failure_reason: null, container_name: 'c1', image_outdated: true })]);
    assert.strictEqual(r.imageOutdated, true);
    assert.strictEqual(r.canUpgrade, false, 'running runs cannot upgrade directly');
    const [cur] = model.buildCards([hubTicket], [run({ state: 'waiting', container_name: 'c1', image_outdated: false })]);
    assert.strictEqual(cur.imageOutdated, false);
    assert.strictEqual(cur.canUpgrade, true, 'waiting runs can upgrade even when image is up to date to enable new capabilities');

    assert.deepStrictEqual(model.upgradeDefaults(cur), { host_browser: true, compress_context: true, docker: true });
    const [single] = model.buildCards([{ ...hubTicket, hub_url: null, mode: 'single', repo_url: 'https://github.com/o/a.git', host_browser: false, compress_context: false, docker: false }], [run({ state: 'waiting', container_name: 'c2' })]);
    assert.deepStrictEqual(model.upgradeDefaults(single), { host_browser: false, compress_context: false, docker: false });

    const calls: Array<[string, unknown]> = [];
    await model.upgradeRunContainer(async (p: string, o: unknown) => { calls.push([p, o]); return {}; }, 'r 1', { host_browser: true });
    assert.deepStrictEqual(calls, [['/runs/r%201/upgrade-container', { method: 'POST', body: { host_browser: true } }]]);
  });
});
