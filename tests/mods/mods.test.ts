/**
 * P3 (D19): the herdr-app frontend. Without a window:
 * - the board's model (pure JS in the mod) against fake API data: columns, card fields,
 *   actions, and that a refresh only reads (a Ready ticket never starts on its own, D4);
 * - `herdr-app check` for every mod, and for each dialog view with its props fixed;
 * - the layout references mods that exist and has unique ids;
 * - the shared api.js/config.js copies stay identical and no token is in the repo.
 */
import { describe, it, before, after } from 'node:test';
import assert from 'node:assert';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { enT } from './i18n-en.ts';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const modsDir = path.join(repoRoot, 'defaults', 'mods');
const SHIPPED_MODS = new Set(['tabs', 'agents', 'spaces', 'pane']);

// The mod's model is plain JS (no types): loaded by path at run time.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
let model: any;

// bond-app: the app under test: $BOND_APP_BIN, else this checkout's debug build, else `bond-app` on PATH.
const BOND_APP = process.env.BOND_APP_BIN
  || (fs.existsSync(path.join(repoRoot, 'target', 'debug', 'bond-app')) ? path.join(repoRoot, 'target', 'debug', 'bond-app') : 'bond-app');

function hasHerdrApp(): boolean {
  try {
    execFileSync(BOND_APP, ['--version'], { stdio: 'pipe' });
    return true;
  } catch {
    return false;
  }
}

const NOW = Date.parse('2026-11-11T10:10:00Z');
const tickets = [
  { id: 't-ready', title: 'Ready one', repo_url: 'https://github.com/org/app.git', target_branch: '', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'ready' },
  { id: 't-run', title: 'Running one', repo_url: 'https://github.com/org/api', target_branch: 'feat/x', agent: 'claude', budget_usd: 2, timeout_minutes: 30, status: 'running' },
  { id: 't-fail', title: 'Failed one', repo_url: 'https://github.com/org/app.git', target_branch: 'feat/f', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'failed' },
  { id: 't-q', title: 'Queued one', repo_url: 'https://github.com/org/app.git', target_branch: 'feat/q', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'queued' },
];
const runs = [
  { id: 'r-run', ticket_id: 't-run', state: 'running', cost_usd: 0.25, started_at: '2026-11-11T10:05:30Z', hc_machine: 'bond-r-run', hc_terminal: 'bond-r-run/t1', created_at: '2026-11-11T10:05:00Z' },
  { id: 'r-old', ticket_id: 't-fail', state: 'failed', cost_usd: 0.1, failure_reason: 'timeout', started_at: '2026-11-11T09:00:00Z', finished_at: '2026-11-11T09:20:00Z', created_at: '2026-11-11T09:00:00Z' },
  { id: 'r-q', ticket_id: 't-q', state: 'queued', cost_usd: 0, hc_terminal: null, created_at: '2026-11-11T10:09:00Z' },
];

describe('bond-board model (P3 criteria 1 and 2)', () => {
  before(async () => {
    const modelPath = path.join(modsDir, 'bond-board', 'model.js');
    model = await import(modelPath);
    model.setTranslator(enT); // bond-board's texts in English
  });

  it('puts tickets in their status columns, queued with ready (P7)', () => {
    const cols = model.groupByColumn(model.buildCards(tickets, runs, {}, NOW));
    const ids = Object.fromEntries(cols.map((c: { id: string; cards: Array<{ id: string }> }) => [c.id, c.cards.map((x) => x.id)]));
    assert.deepStrictEqual(ids.ready, ['t-ready', 't-q']);
    assert.deepStrictEqual(ids.running, ['t-run']);
    assert.deepStrictEqual(ids.error, ['t-fail']);
    assert.deepStrictEqual(cols.map((c: { label: string }) => c.label), ['Ready', 'Running', 'Waiting', 'Finished', 'Failed']);
  });

  it('shows ticket, repo, branch, time, cost and agent state on each card', () => {
    const status = { 'bond-r-run/t1': { state: 'live', status: 'working' } };
    const cards = model.buildCards(tickets, runs, status, NOW);
    const c = cards.find((x: { id: string }) => x.id === 't-run');
    assert.strictEqual(c.title, 'Running one');
    assert.strictEqual(c.repo, 'org/api');
    assert.strictEqual(c.branch, 'feat/x');
    assert.strictEqual(c.elapsed, '4 min 30 s');
    assert.strictEqual(c.costUsd, 0.25);
    assert.strictEqual(c.budgetUsd, 2);
    assert.strictEqual(c.agentState, 'agent: working');
    assert.strictEqual(c.terminal, 'bond-r-run/t1');
    assert.strictEqual(c.canOpen, true);
    assert.strictEqual(c.canCancel, true);
    assert.strictEqual(c.canLaunch, false);

    const ready = cards.find((x: { id: string }) => x.id === 't-ready');
    assert.strictEqual(ready.branch, 'feat/t-ready', 'default branch feat/<ticket>');
    assert.strictEqual(ready.canLaunch, true);
    assert.strictEqual(ready.canOpen, false, 'no session without an active run');
    assert.strictEqual(ready.elapsed, null);

    const failed = cards.find((x: { id: string }) => x.id === 't-fail');
    assert.strictEqual(failed.elapsed, '20 min 00 s', 'finished runs show their duration');
    assert.strictEqual(failed.failureReason, 'timeout');
    assert.strictEqual(failed.canLaunch, true, 'a failed ticket can be relaunched');

    const queued = cards.find((x: { id: string }) => x.id === 't-q');
    assert.strictEqual(queued.canOpen, false, 'no session while the run is still starting');
    assert.strictEqual(queued.agentState, 'starting…');
  });

  it('P4 criterion 7: shows the live agent status hc reports, in the {app, state} shape of hc 0.1.20 too', () => {
    const run = runs[0];
    assert.strictEqual(model.agentStateLabel(run, { state: 'live', status: { app: 'pi', state: 'working' } }), 'agent: working');
    assert.strictEqual(model.agentStateLabel(run, { state: 'live', status: { app: 'pi', state: 'blocked' } }), 'agent: blocked (waiting for an answer)');
    assert.strictEqual(model.agentStateLabel(run, { state: 'live', status: 'idle' }), 'agent: waiting');
    assert.strictEqual(model.agentStateLabel(run, { state: 'live', status: { app: 'pi', state: 'done' } }), 'agent: waiting (finished its turn)');
    assert.ok(!model.agentStateLabel(run, { state: 'live', status: { app: 'pi' } }).includes('object'), 'never [object Object]');
  });

  it('P4: running cards offer «Entregar», blocked ones «Desbloquear» with the reason, PR Ready ones their PR', () => {
    const p4Tickets = [
      { id: 't-b', title: 'Blocked', repo_url: 'https://github.com/o/r', target_branch: 'feat/b', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'blocked' },
      { id: 't-w', title: 'Waiting', repo_url: 'https://github.com/o/r', target_branch: 'feat/w', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'waiting' },
      { id: 't-pr', title: 'Done', repo_url: 'https://github.com/o/r', target_branch: 'feat/p', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'pr_ready' },
    ];
    const p4Runs = [
      { id: 'r-b', ticket_id: 't-b', state: 'blocked', failure_reason: 'verification_failed', verify_failures: 3, hc_terminal: 'bond-r-b/t1', created_at: '2026-11-11T10:00:00Z' },
      { id: 'r-w', ticket_id: 't-w', state: 'waiting', failure_reason: 'Esperando respuesta: pi', hc_terminal: 'bond-r-w/t1', created_at: '2026-11-11T10:00:00Z' },
      { id: 'r-pr', ticket_id: 't-pr', state: 'pr_ready', pr_url: 'https://github.com/o/r/pull/3', pr_number: 3, created_at: '2026-11-11T10:00:00Z' },
    ];
    const cards = model.buildCards([...tickets, ...p4Tickets], [...runs, ...p4Runs], {}, NOW);
    const by = (id: string) => cards.find((x: { id: string }) => x.id === id);
    assert.strictEqual(by('t-run').canDeliver, undefined);
    assert.strictEqual(by('t-run').canFinish, true);
    assert.strictEqual(by('t-run').canNudge, false);
    assert.strictEqual(by('t-b').canNudge, true);
    assert.strictEqual(by('t-b').canFinish, false);
    assert.strictEqual(by('t-b').canDeliver, undefined);
    assert.strictEqual(by('t-b').failureReason, 'verification_failed');
    assert.strictEqual(by('t-b').verifyFailures, 3);
    assert.strictEqual(by('t-b').canOpen, true, 'a blocked run keeps its session');
    assert.strictEqual(by('t-w').canNudge, false, 'waiting runs do not offer Desbloquear button (unlocking is via console typing)');
    assert.strictEqual(by('t-w').canFinish, true);
    assert.strictEqual(by('t-w').canOpen, true);
    assert.strictEqual(by('t-pr').prUrl, 'https://github.com/o/r/pull/3');
    assert.strictEqual(by('t-pr').canDeliver, undefined);
    assert.strictEqual(by('t-pr').canFinish, false);

    // D23: every live run card (any column) offers «Shell del contenedor» and shows the docker exec command
    assert.strictEqual(by('t-run').canShell, true);
    assert.strictEqual(by('t-run').containerCommand, 'docker exec -it -u runner bond-app-r-run bash');
    assert.strictEqual(by('t-b').canShell, true);
    assert.strictEqual(by('t-b').containerCommand, 'docker exec -it -u runner bond-app-r-b bash');
    assert.strictEqual(by('t-w').canShell, true);
    assert.strictEqual(by('t-w').containerCommand, 'docker exec -it -u runner bond-app-r-w bash');
    assert.strictEqual(by('t-pr').canShell, true);
    assert.strictEqual(by('t-pr').containerCommand, 'docker exec -it -u runner bond-app-r-pr bash');
    assert.strictEqual(by('t-ready').canShell, false);
    assert.strictEqual(by('t-ready').containerCommand, null);

    const cols = model.groupByColumn(cards);
    assert.deepStrictEqual(cols.find((c: { id: string }) => c.id === 'waiting').cards.map((c: { id: string }) => c.id), ['t-b', 't-w']);
    assert.deepStrictEqual(cols.find((c: { id: string }) => c.id === 'finished').cards.map((c: { id: string }) => c.id), ['t-pr']);
  });

  it('W-P2: el wizard solo se ofrece con la configuración incompleta y sin terminar', () => {
    assert.strictEqual(model.needsWizard({ complete: false, setup_done: false }), true);
    assert.strictEqual(model.needsWizard({ complete: true, setup_done: false }), false, 'todo listo: no sale');
    assert.strictEqual(model.needsWizard({ complete: false, setup_done: true }), false, 'setup_done: no molesta (D-W2)');
    assert.strictEqual(model.needsWizard(null), false, 'sin datos: no sale');
    assert.strictEqual(model.needsWizard({}), false, 'agregado raro: no sale');
  });

  it('P4: «Entregar» and the nudge call their endpoints; an empty nudge is refused before any call', async () => {
    const calls: Array<[string, unknown]> = [];
    const api = async (p: string, opts: { method?: string; body?: unknown } = {}) => {
      calls.push([`${opts.method || 'GET'} ${p}`, opts.body]);
      return { id: 'r-b', state: 'running' };
    };
    await model.deliverRun(api, 'r-run');
    await model.nudgeRun(api, 'r-b', '  mira los tests  ');
    await model.finishRun(api, 'r-run');
    await assert.rejects(() => model.nudgeRun(api, 'r-b', '   '), /Write what you tell/);
    assert.deepStrictEqual(calls, [
      ['POST /runs/r-run/deliver', {}],
      ['POST /runs/r-b/nudge', { message: 'mira los tests' }],
      ['POST /runs/r-run/finish', {}],
    ]);
  });

  it('falls back to the API run state when hc gives no agent status (no "vivo sin estado")', () => {
    const run = runs[0];
    assert.strictEqual(model.agentStateLabel(run, null), 'run: running');
    assert.strictEqual(model.agentStateLabel(run, { state: 'live', status: null }), 'run: running');
    assert.notStrictEqual(model.agentStateLabel(run, { state: 'live', status: null }), 'agente: vivo (sin estado)');
    assert.strictEqual(model.agentStateLabel(run, { state: 'finished', status: null }), 'agent: finished');
    assert.strictEqual(model.agentStateLabel(null, null), 'no run');
  });

  it('a refresh only reads: a Ready ticket never starts on its own (D4, negative)', async () => {
    const calls: Array<{ path: string; method: string }> = [];
    const fakeApi = async (p: string, opts: { method?: string } = {}) => {
      calls.push({ path: p, method: opts.method ?? 'GET' });
      if (p === '/tickets') return tickets;
      if (p === '/runs') return runs;
      throw new Error(`unexpected ${p}`);
    };
    const hcAsked: string[] = [];
    for (let i = 0; i < 5; i++) {
      await model.loadBoard(fakeApi, async (addr: string) => {
        hcAsked.push(addr);
        return { state: 'live', status: null };
      });
    }
    assert.ok(calls.length > 0);
    assert.ok(calls.every((c) => c.method === 'GET'), `only GETs: ${JSON.stringify(calls)}`);
    assert.ok(!calls.some((c) => c.path.includes('/start')), 'never /start on refresh');
    assert.deepStrictEqual([...new Set(hcAsked)], ['bond-r-run/t1'], 'asks hc only about active runs with a terminal');
  });

  it('a refresh survives hc failures, and an API failure surfaces as an error (the view says so and retries)', async () => {
    const okApi = async (p: string) => (p === '/tickets' ? tickets : runs);
    const res = await model.loadBoard(okApi, async () => {
      throw new Error('hc down');
    });
    assert.deepStrictEqual(res.agentStatus, {});
    await assert.rejects(() => model.loadBoard(async () => {
      throw new Error('connection refused');
    }, async () => ({})), /connection refused/);
    assert.ok(model.POLL_MS <= 5000, 'criterion 2: at most 5 s between refreshes');
  });

  it('launching is an explicit action that reuses a ready run or creates one, then starts it with the token', async () => {
    const calls: Array<{ path: string; method: string; body?: unknown }> = [];
    const fakeApi = async (p: string, opts: { method?: string; body?: unknown } = {}) => {
      calls.push({ path: p, method: opts.method ?? 'GET', body: opts.body });
      if (p === '/runs') return { id: 'r-new', state: 'ready' };
      return { id: 'started', state: 'running' };
    };
    await model.launchTicket(fakeApi, 't-ready', runs, 'github_pat_x');
    assert.deepStrictEqual(calls, [
      { path: '/runs', method: 'POST', body: { ticket_id: 't-ready' } },
      { path: '/runs/r-new/start', method: 'POST', body: { github_token: 'github_pat_x' } },
    ]);
    calls.length = 0;
    await model.launchTicket(fakeApi, 't-x', [{ id: 'r-ready', ticket_id: 't-x', state: 'ready', created_at: 'z' }], '');
    assert.deepStrictEqual(calls, [{ path: '/runs/r-ready/start', method: 'POST', body: {} }]);
    calls.length = 0;
    await model.cancelRun(fakeApi, 'r-run');
    assert.deepStrictEqual(calls, [{ path: '/runs/r-run/cancel', method: 'POST', body: {} }]);
    assert.match(model.launchSummary(tickets[1]), /\$2\.00 USD.*30 min.*claude/);
    // 0 (el defecto) es sin timeout (decisión 2026-11-24).
    assert.match(model.launchSummary({ ...tickets[1], timeout_minutes: 0 }), /no timeout/);
  });
});

describe('herdr-app mods and layout (P3 criterion 6)', () => {
  let scratch: string;

  before(() => {
    scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'bond-app-mods-'));
  });
  after(() => {
    fs.rmSync(scratch, { recursive: true, force: true });
  });

  const check = (dir: string) =>
    execFileSync(BOND_APP, ['check', dir], {
      env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' },
      encoding: 'utf8',
      stdio: 'pipe',
      timeout: 60_000,
    });

  it('herdr-app check passes for every bond-* mod', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const mods = fs.readdirSync(modsDir).filter((n) => n.startsWith('bond-'));
    assert.deepStrictEqual(mods.sort(), ['bond-agents', 'bond-board', 'bond-pane', 'bond-settings', 'bond-status', 'bond-tabs', 'bond-titlebar']);
    for (const m of mods) {
      const out = check(path.join(modsDir, m));
      assert.match(out, /check passed/);
    }
  });

  it('herdr-app check passes for each dialog view (props fixed in a scratch copy)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    // [mod, props, name, [find, replace] pairs that fix an async state for the one render]
    const views: Array<[string, Record<string, unknown>, string, Array<[string, string]>]> = [
      ['bond-board', { view: 'launch', overlay: 'o1', ticket: tickets[0], runs }, 'launch-checking', []],
      ['bond-board', { view: 'launch', overlay: 'o1', ticket: tickets[0], runs }, 'launch-github-ready',
        [['this.github = null;', 'this.github = { configured: true, login: "octo-cat" }; return;']]],
      ['bond-board', { view: 'launch', overlay: 'o1', ticket: tickets[0], runs }, 'launch-no-github',
        [['this.github = null;', 'this.github = { configured: false }; return;']]],
      ['bond-board', { view: 'cancel', overlay: 'o1', runId: 'r-run', title: 'Running one' }, 'cancel', []],
      ['bond-board', {}, 'board-with-p4-cards',
        [['this.tickets = [];', `this.tickets = ${JSON.stringify([
          ...tickets,
          { id: 't-b', title: 'Blocked', repo_url: 'https://github.com/o/r', target_branch: 'feat/b', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'blocked' },
          { id: 't-pr', title: 'Done', repo_url: 'https://github.com/o/r', target_branch: 'feat/p', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'pr_ready' },
        ])};`],
         ['this.runs = [];', `this.runs = ${JSON.stringify([
          ...runs,
          { id: 'r-b', ticket_id: 't-b', state: 'blocked', failure_reason: 'verification_failed', verify_failures: 3, hc_terminal: 'bond-r-b/t1', created_at: '2026-11-11T10:00:00Z' },
          { id: 'r-pr', ticket_id: 't-pr', state: 'pr_ready', pr_url: 'https://github.com/o/r/pull/3', pr_number: 3, created_at: '2026-11-11T10:00:00Z' },
        ])};`],
         ['this.agentStatus = {};', 'this.agentStatus = { "bond-r-run/t1": { state: "live", status: "working" } };'],
         ['this.loaded = false;', 'this.loaded = true;'],
         ['    this.refresh(cx);\n    cx.timer', '    cx.timer'],
         ['    this.checkSetup(cx);\n', '']]],
      // Real-shaped hub runs (hub object without url, repos as objects, null fields)
      ['bond-board', {}, 'board-with-hub-runs',
        [['this.tickets = [];', `this.tickets = ${JSON.stringify([
          {
            id: 't-hub-1',
            title: 'Hub Task Waiting',
            mode: 'hub',
            hub_url: null,
            repos: [{ url: 'https://github.com/org/sandbox-1' }, { url: 'https://github.com/org/sandbox-2' }],
            agent: 'pi',
            budget_usd: 1,
            timeout_minutes: 20,
            status: 'waiting',
          },
          {
            id: 't-hub-2',
            title: 'Hub Task Blocked with Nulls',
            mode: 'hub',
            hub_url: 'https://github.com/org/sandbox-hub',
            repos: [null, { url: null }, { name: 'sandbox-3' }],
            agent: 'pi',
            budget_usd: 1,
            timeout_minutes: 20,
            status: 'blocked',
          },
        ])};`],
         ['this.runs = [];', `this.runs = ${JSON.stringify([
          {
            id: 'r-hub-1',
            ticket_id: 't-hub-1',
            state: 'waiting',
            failure_reason: 'hub_incomplete',
            hub_analysis: {
              status: 'incomplete',
              repos: [{ name: 'sandbox-1' }, { name: 'sandbox-2' }],
              gaps: [{ id: 'gap-1', message: 'Falta submódulo sandbox-2', fix: true }],
            },
            created_at: '2026-11-12T10:00:00Z',
          },
          {
            id: 'r-hub-2',
            ticket_id: 't-hub-2',
            state: 'blocked',
            failure_reason: null,
            hub_analysis: null,
            created_at: null,
            started_at: null,
            finished_at: null,
          },
        ])};`],
         ['this.agentStatus = {};', 'this.agentStatus = {};'],
         ['this.loaded = false;', 'this.loaded = true;'],
         ['    this.refresh(cx);\n    cx.timer', '    cx.timer'],
         ['    this.checkSetup(cx);\n', '']]],
      // P6: the new-ticket dialog (each mode, and with errors shown), the filter picker,
      // and the board filtered to one column.
      // «Nuevo hub» (menu Hubs): empty; creating a repo with the owner search open, gitflow,
      // repos with their base combo and ⚠, a job running; an existing repo with commits and a job done with PRs.
      ['bond-board', { view: 'hub-new', overlay: 'o1' }, 'hub-new-empty', []],
      ['bond-board', { view: 'catalog-new', overlay: 'o1' }, 'catalog-new-empty', []],
      ['bond-board', { view: 'catalog-new', overlay: 'o1' }, 'catalog-new-create',
        [['      this.initHubNew(cx, "catalog");\n', '      this.initHubNew(cx, "catalog"); this.hub.targets = { github: { login: "jose", orgs: ["acme"] }, azure: null, errors: {} }; this.hub.pick = { kind: "create", owner: { key: "gh:acme", host: "github", kind: "org", owner: "acme", label: "acme" }, ownerCheck: null, private: true }; this.hubFields.name.set_value("skills"); this.hub.job = { id: "a1b2c3d4e5f6", kind: "catalog", name: "skills", state: "done", step: "Catálogo creado", hub_url: "https://github.com/acme/skills.git", created_repo: true, log: ["Creando el repo acme/skills en GitHub", "Preparando un contenedor", "Creando el catálogo", "Subiendo la rama main"], prs: [], pr_problems: [] };\n']]],
      ['bond-board', { view: 'hub-new', overlay: 'o1' }, 'hub-new-create',
        [['      this.initHubNew(cx);\n', '      this.initHubNew(cx); this.hub.targets = { github: { login: "jose", orgs: ["agenticsquad", "Velorum-Labs"] }, azure: { org_url: "https://dev.azure.com/veltechai", projects: ["NAVIS"] }, errors: {} }; this.hub.pick = { kind: "create", owner: { key: "gh:agenticsquad", host: "github", kind: "org", owner: "agenticsquad", label: "agenticsquad" }, ownerCheck: null, private: true }; this.hub.ownerOpen = true; this.hubFields.name.set_value("tienda-hub"); this.hub.hubBase = "develop"; this.hub.repos = [{ url: "https://github.com/agenticsquad/front", label: "agenticsquad/front", host: "github", base: "develop", branches: ["main", "develop"], defaultBranch: "main", noDevelop: false, baseTouched: false, open: false, branchError: null, otherHubs: [], description: InputState.new({ placeholder: "qué es" }), open: true }, { url: "https://github.com/agenticsquad/back", label: "agenticsquad/back", host: "github", base: "main", branches: ["main"], defaultBranch: "main", baseTouched: false, open: false, branchError: null, description: InputState.new({ placeholder: "qué es" }), noDevelop: true, otherHubs: [{ hub: "demohub", hub_url: "u", base: "develop" }] }]; this.hub.job = { id: "a1b2c3d4e5f6", name: "tienda-hub", state: "running", step: "Creando el hub con 2 repos", created_repo: true, log: ["Creando el repo agenticsquad/tienda-hub en GitHub", "Preparando un contenedor", "Creando el hub con 2 repos"], prs: [], pr_problems: [] };\n']]],
      ['bond-board', { view: 'hub-new', overlay: 'o1' }, 'hub-new-existing-done',
        [['      this.initHubNew(cx);\n', '      this.initHubNew(cx); this.hub.targets = { github: { login: "jose", orgs: ["agenticsquad", "Velorum-Labs"] }, azure: { org_url: "https://dev.azure.com/veltechai", projects: ["NAVIS"] }, errors: {} }; this.hub.pick = { kind: "existing", url: "https://github.com/agenticsquad/demohub", label: "agenticsquad/demohub", host: "github", empty: false, error: null }; this.hubFields.name.set_value("demohub"); this.hub.job = { id: "a1b2c3d4e5f6", name: "demohub", state: "done", step: "Hub creado", hub_url: "https://github.com/agenticsquad/demohub", created_repo: false, log: ["Preparando un contenedor", "Creando el hub con 1 repo", "Subiendo la rama main", "Abriendo la PR de config de bond en agenticsquad/front"], prs: [{ repo: "agenticsquad/front", url: "https://github.com/agenticsquad/front/pull/4" }, { repo: "agenticsquad/back", url: "https://github.com/agenticsquad/back/pull/9", reused: true }], pr_problems: ["agenticsquad/api: la config de bond no encaja en develop"] };\n']]],
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-repo', []],
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-repo-docker',
        [['this.devcontainerRepo = null;', 'this.devcontainerRepo = "o/r"; this.docker = true; this.dockerTouched = true;']]],
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-list-errors',
        [['this.mode = "repo";', 'this.mode = "list";'], ['this.errors = {};', 'this.errors = { title: "Pon un título", repos: "Una lista lleva al menos dos repos" };']]],
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-hub', [['this.mode = "repo";', 'this.mode = "hub";']]],
      // LOOP P1: «Modo loop» in the options of a hub ticket, ticked, and «sin límite».
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-repo-loop-off', [['this.optionsOpen = false;', 'this.optionsOpen = true;']]],
      // Issue #4 (P2): «Login de Azure» ticked, with two subscriptions to pick from.
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-azure-login', [['this.optionsOpen = false;', 'this.optionsOpen = true;'],
        ['this.azureLoginOn = false;', 'this.azureLoginOn = true;'],
        ['this.azureSession = null;', 'this.azureSession = { configured: true, user: "ana@contoso.com", subscription: { id: "s1", name: "Dev" }, subscriptions: [{ id: "s1", name: "Dev" }, { id: "s2", name: "Prod" }] };']]],
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-azure-no-session', [['this.optionsOpen = false;', 'this.optionsOpen = true;'],
        ['this.azureSession = null;', 'this.azureSession = { configured: false };']]],
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-hub-loop', [['this.mode = "repo";', 'this.mode = "hub";'], ['this.optionsOpen = false;', 'this.optionsOpen = true;'], ['this.loop = false;', 'this.loop = true;']]],
      ['bond-board', { view: 'create', overlay: 'o1' }, 'create-hub-loop-unlimited', [['this.mode = "repo";', 'this.mode = "hub";'], ['this.optionsOpen = false;', 'this.optionsOpen = true;'], ['this.loop = false;', 'this.loop = true;'], ['this.loopUnlimited = false;', 'this.loopUnlimited = true;']]],
      ['bond-board', { view: 'pick', overlay: 'o1', field: 'repo', options: ['org/api', 'org/app'], current: 'org/api' }, 'pick', []],
      ['bond-board', { view: 'pick', overlay: 'o1', field: 'agent', options: [], current: null }, 'pick-empty', []],
      ['bond-board', {}, 'board-filtered',
        [['this.tickets = [];', `this.tickets = ${JSON.stringify(tickets)};`],
         ['this.runs = [];', `this.runs = ${JSON.stringify(runs)};`],
         ['this.loaded = false;', 'this.loaded = true; this.search.set_value("one");'],
         ['    this.refresh(cx);\n    cx.timer', '    cx.timer'],
         ['    this.checkSetup(cx);\n', '']]],
      // P7 criterion 10: session mode with collapsed bar showing active card and return button
      ['bond-board', {}, 'board-session-mode',
        [['this.tickets = [];', `this.tickets = ${JSON.stringify(tickets)};`],
         ['this.runs = [];', `this.runs = ${JSON.stringify(runs)};`],
         ['this.boardMode = "kanban";', 'this.boardMode = "session"; this.selectedCardId = "t-run";'],
         ['this.loaded = false;', 'this.loaded = true;'],
         ['    this.refresh(cx);\n    cx.timer', '    cx.timer'],
         ['    this.checkSetup(cx);\n', '']]],
      ['bond-status', {}, 'status-up',
        [['this.state = { api: null, github: null, runs: null };', `this.state = ${JSON.stringify({ api: { ok: true }, github: { configured: true, login: 'octo-cat' }, runs })}; return;`]]],
      // «Hay versión nueva»: bond-app and bond newer on npm, in the status bar.
      // The title bar's «⋯» menu (P1 of «hub, catálogo y tema desde la UI»).
      ['bond-titlebar', { view: 'menu', overlay: 'o1' }, 'titlebar-menu', []],
      // «Más temas» with two previews loaded (no network in tests).
      ['bond-titlebar', { view: 'themes', overlay: 'o1', before: 'bond' }, 'titlebar-themes', [
        ['    for (const [slug] of THEME_PICKS) {', `    this.th.previews = { 'catppuccin-mocha': { background: '#1e1e2e', foreground: '#cdd6f4', selection: '#353748', cursor: '#f5e0dc', ansi: Array(16).fill('#f38ba8') }, 'solarized-light': { background: '#fdf6e3', foreground: '#657b83', selection: '#eee8d5', cursor: '#657b83', ansi: Array(16).fill('#268bd2') } };\n    for (const [slug] of []) {`]]],
      ['bond-status', {}, 'status-update',
        [['this.state = { api: null, github: null, runs: null };', `this.state = ${JSON.stringify({ api: { ok: true }, github: { configured: true, login: 'octo-cat' }, runs, updates: { available: true, bond_app: { installed: '0.3.0', latest: '0.3.1', update: true }, bond: { installed: '1.17.0', latest: '1.17.1', update: true } } })}; return;`]]],
      ['bond-settings', { section: 'advanced' }, 'advanced-versions',
        [['this.azureDevOps = null;', 'this.azureDevOps = null; this.updates = { available: true, bond_app: { installed: "0.3.0", latest: "0.3.1", update: true }, bond: { installed: "1.17.0", latest: "1.17.0", update: false } };'],
         ['    this.load(cx);\n', '']]],
      ['bond-status', {}, 'status-down',
        [['this.state = { api: null, github: null, runs: null };', 'this.state = { api: { ok: false, error: "x" }, github: null, runs: null }; return;']]],
      ['bond-board', { view: 'deliver', overlay: 'o1', runId: 'r-run', title: 'Running one', branch: 'feat/x', repo: 'org/api' }, 'deliver', []],
      ['bond-board', { view: 'nudge', overlay: 'o1', runId: 'r-b', title: 'Blocked', reason: 'verification_failed' }, 'nudge', []],
      ['bond-board', { view: 'delete', overlay: 'o1', ticketId: 't-b', title: 'Blocked' }, 'delete', []],
      ['bond-board', { view: 'finish', overlay: 'o1', runId: 'r-run', title: 'Running one' }, 'finish', []],
      ['bond-board', { view: 'card-menu', overlay: 'o1', cardId: 't-run', card: { id: 't-run', title: 'Running one', canOpen: true, canShell: true, canDeliver: true, canCancel: true, canFinish: true, containerCommand: 'docker exec -it -u runner c bash' } }, 'card-menu', []],
      ['bond-settings', { view: 'credential', overlay: 'o1', agent: 'pi', provider: 'llamaswap' }, 'credential', []],
      ['bond-settings', { view: 'agy-login', overlay: 'o1' }, 'agy-login', []],
      ['bond-settings', { view: 'agy-login', overlay: 'o1', agent: 'claude' }, 'claude-login',
        [['this.agyStatus = "starting";\n      this.agyUrl', 'this.agyStatus = "waiting_code";\n      this.agyUrl']]],
      ['bond-settings', { view: 'rebuild', overlay: 'o1' }, 'rebuild', []],
      // Issue #4 (P1): Ajustes → Azure with a session (two subscriptions) and the login dialog.
      ['bond-settings', { section: 'azure' }, 'azure-session',
        [['this.azureDevOps = null;', 'this.azureDevOps = { configured: false }; this.azureLogin = { configured: true, user: "ana@contoso.com", subscription: { id: "s1", name: "Dev" }, subscriptions: [{ id: "s1", name: "Dev" }, { id: "s2", name: "Prod" }], expires_at: "2099-01-01T00:00:00Z", expired: false };'],
         ['    this.load(cx);\n', '']]],
      ['bond-settings', { section: 'azure' }, 'azure-no-session',
        [['this.azureDevOps = null;', 'this.azureDevOps = { configured: false }; this.azureLogin = { configured: false };'],
         ['    this.load(cx);\n', '']]],
      ['bond-settings', { view: 'agy-login', overlay: 'o1', agent: 'azure' }, 'azure-login',
        [['this.agyStatus = "starting";\n      this.agyUrl', 'this.agyStatus = "waiting_code";\n      this.agyUrl']]],
      ['bond-settings', {}, 'github-stored-and-session',
        [['this.github = null;', 'this.github = { configured: true, login: "octo-cat" };'],
         ['this.ghLocal = null;', 'this.ghLocal = { installed: true, ok: true, login: "octo-cat" };'],
         ['    this.load(cx);\n', '']]],
      ['bond-settings', {}, 'github-none-no-session',
        [['this.github = null;', 'this.github = { configured: false };'],
         ['this.ghLocal = null;', 'this.ghLocal = { installed: true, ok: false, login: null };'],
         ['    this.load(cx);\n', '']]],
      ['bond-settings', {}, 'github-gh-missing',
        [['this.ghLocal = null;', 'this.ghLocal = { installed: false, ok: false, login: null };'],
         ['    this.load(cx);\n', '']]],
      // P7 criterion 10: bond-agents with real-shaped team-status data containing null fields,
      // and with selectedRunId set or null (following active run or listing prompt when unselected).
      ['bond-agents', {}, 'agents-with-nulls',
        [['this.runs = [];', `this.runs = ${JSON.stringify([
          { id: 'run-w', ticket_id: 't-w', state: 'waiting' },
          { id: 'run-r', ticket_id: 't-r', state: 'running' },
        ])};`],
         ['this.tickets = [];', `this.tickets = ${JSON.stringify([
          { id: 't-w', title: 'Ticket Waiting' },
          { id: 't-r', title: 'Ticket Running' },
        ])};`],
         ['this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;', 'this.selectedRunId = "run-w";'],
         ['this.teamStatusByRun = {};', `this.teamStatusByRun = ${JSON.stringify({
          'run-w': [
            {
              branch: 'feat/w',
              path: '/workspace/hub/repos/frontend',
              repo: 'frontend',
              state: 'bloqueado',
              ahead: 0,
              files: [],
              dirty: 0,
              integrated: false,
              agent: {
                name: 'pi',
                kind: 'pi',
                status: 'blocked',
                question: 'Trust parent folder?',
                pane: 'w1:p2',
              },
            },
            {
              branch: null,
              path: null,
              repo: null,
              state: 'sin commits',
              ahead: null,
              files: null,
              dirty: null,
              integrated: null,
              agent: null,
            },
          ],
          'run-r': [
            {
              branch: 'feat/r',
              path: '/workspace/hub/repos/backend',
              repo: 'backend',
              state: 'trabajando',
              ahead: 2,
              files: ['index.ts'],
              dirty: 1,
              integrated: false,
              agent: {
                name: 'kevin',
                kind: 'agy',
                status: 'working',
                question: null,
                pane: null,
              },
            },
          ],
        })};`],
         ['    this.refresh(cx);\n    cx.timer', '    cx.timer']]],
      ['bond-agents', {}, 'agents-selected-run',
        [['this.runs = [];', `this.runs = ${JSON.stringify([
          { id: 'run-w', ticket_id: 't-w', state: 'waiting' },
        ])};`],
         ['this.tickets = [];', `this.tickets = ${JSON.stringify([
          { id: 't-w', title: 'Ticket Waiting' },
        ])};`],
         ['this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;', 'this.selectedRunId = "run-w";'],
         ['this.teamStatusByRun = {};', `this.teamStatusByRun = ${JSON.stringify({
          'run-w': [
            {
              branch: 'feat/w',
              repo: 'frontend',
              state: 'trabajando',
              ahead: 1,
              files: ['a.ts'],
              agent: { name: 'pi', status: 'working', question: null, pane: 'w1:p1' },
            },
          ],
        })};`],
         ['    this.refresh(cx);\n    cx.timer', '    cx.timer']]],
      ['bond-agents', {}, 'agents-hub-leader',
        [['this.runs = [];', `this.runs = ${JSON.stringify([
          {
            id: 'run-hl',
            ticket_id: 't-hl',
            state: 'waiting',
            failure_reason: 'hub_incomplete',
            hub_analysis: {
              status: 'incomplete',
              gaps: [
                { id: 'g1', message: 'Falta submódulo repo-b', fix: true },
                { id: 'g2', message: 'Falta configuración hub.toml', fix: false },
              ],
              summary: 'análisis pendiente de confirmación',
            },
          },
        ])};`],
         ['this.tickets = [];', `this.tickets = ${JSON.stringify([
          { id: 't-hl', title: 'Hub Leader Waiting', mode: 'hub' },
        ])};`],
         ['this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;', 'this.selectedRunId = "run-hl";'],
         ['this.teamStatusByRun = {};', `this.teamStatusByRun = ${JSON.stringify({
          'run-hl': [
            {
              branch: 'feat/hub',
              path: '/workspace/hub',
              repo: 'orquestador',
              state: 'bloqueado',
              ahead: 0,
              files: [],
              dirty: 0,
              integrated: false,
              agent: {
                name: 'hub leader',
                kind: 'pi',
                status: 'en espera',
                question: '¿Confirmar migración del hub?',
                pane: 'w1:p1',
              },
            },
            {
              branch: 'feat/hub',
              path: '/workspace/hub/repos/repo-a',
              repo: 'repo-a',
              state: 'trabajando',
              ahead: 1,
              files: ['index.js'],
              dirty: 0,
              integrated: false,
              agent: {
                name: 'backend',
                kind: 'pi',
                status: 'working',
                pane: 'w1:p2',
              },
            },
          ],
        })};`],
         ['    this.refresh(cx);\n    cx.timer', '    cx.timer']]],
      ['bond-agents', {}, 'agents-solo-orchestrator', [
        ['this.runs = [];', `this.runs = ${JSON.stringify([
          { id: 'run-solo', ticket_id: 't-solo', state: 'waiting' },
        ])};`],
        ['this.tickets = [];', `this.tickets = ${JSON.stringify([
          { id: 't-solo', title: 'Solo Ticket', mode: 'single' },
        ])};`],
        ['this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;', 'this.selectedRunId = "run-solo";'],
        ['this.teamStatusByRun = {};', `this.teamStatusByRun = ${JSON.stringify({
          'run-solo': [
            {
              branch: 'feat/solo',
              path: '/workspace/repo',
              repo: 'orquestador',
              state: 'bloqueado',
              ahead: 0,
              files: [],
              dirty: 0,
              integrated: false,
              agent: {
                name: 'pi',
                kind: 'pi',
                status: 'en espera',
                question: 'Esperando respuesta: pi',
                pane: 'bond-run-test/t1',
              },
            },
          ],
        })};`],
        ['    this.refresh(cx);\n    cx.timer', '    cx.timer']]],
      ['bond-agents', {}, 'agents-unselected', []],
      // A hub run being analysed: no agents yet, the panel says what is going on.
      ['bond-agents', {}, 'agents-analyzing', [
        ['this.runs = [];', `this.runs = ${JSON.stringify([{ id: 'run-hub', ticket_id: 't-hub', state: 'analyzing', updated_at: '2026-11-27T07:06:27Z' }])};`],
        ['this.tickets = [];', `this.tickets = ${JSON.stringify([{ id: 't-hub', title: 'Hub', mode: 'hub' }])};`],
        ['this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;', 'this.selectedRunId = "run-hub";'],
        ['    this.refresh(cx);\n    cx.timer', '    cx.timer']]],
      // LOOP P3: the loop strip of a hub run (running, iteration 2 of 10).
      ['bond-agents', {}, 'agents-loop-running', [
        ['this.runs = [];', `this.runs = ${JSON.stringify([{ id: 'run-hub', ticket_id: 't-hub', state: 'running', loop_state: 'running', loop_iteration: 2 }])};`],
        ['this.tickets = [];', `this.tickets = ${JSON.stringify([{ id: 't-hub', title: 'Hub', mode: 'hub', loop: { enabled: true, max_iterations: 10 } }])};`],
        ['this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;', 'this.selectedRunId = "run-hub";'],
        ['    this.refresh(cx);\n    cx.timer', '    cx.timer']]],
      // The hub analysis dialog (gaps the run went on without, and warnings).
      ['bond-agents', { view: 'analysis', title: 'Hub', warn: { blocking: false, count: 3, label: 'x', gaps: [{ id: 'g1', repo: 'r', message: 'falta r', fixable: false }], warnings: ['w1', 'w2'], summary: 'resumen', checkedAt: 'ayer' } }, 'analysis', []],
      // «Iniciar loop» with its plans loaded, and «Mensaje a gru».
      ['bond-agents', { view: 'loop-start', runId: 'run-1', max: 10, title: 'Hub' }, 'loop-start', [
        ['    if (!start) return;\n    cx.spawn', `    this.ld.plans = ['docs/plans/2026-11-25-caso.md', 'docs/plans/2026-11-20-viejo.md']; this.ld.loading = false;\n    return;\n    cx.spawn`]]],
      ['bond-agents', { view: 'loop-start', runId: 'run-1', max: null }, 'loop-start-unlimited', []],
      ['bond-agents', { view: 'loop-message', runId: 'run-1', title: 'Hub' }, 'loop-message', []],
      // Issue #3: the right-click menu and the «Relanzar con resumen» dialog (options loaded).
      ['bond-agents', { view: 'agent-menu', runId: 'run-1', name: 'gru' }, 'agent-menu', []],
      ['bond-agents', { view: 'relaunch', runId: 'run-1', name: 'gru' }, 'relaunch-loading', []],
      ['bond-agents', { view: 'relaunch', runId: 'run-1', name: 'gru' }, 'relaunch-pi', [
        ['    this.loadHandoff(cx);\n  }\n\n  /** Fetches', `    this.rl.options = { name: 'gru', from: 'pi', cwd: '/workspace/repo', default_model: null, agents: [{ agent: 'pi', available: true }, { agent: 'claude', available: true }, { agent: 'codex', available: false, reason: 'no está en la imagen del run' }], handoff: '# Traspaso' }; this.rl.agent = 'pi'; this.rl.reason = 'presupuesto'; this.rl.loading = false;\n  }\n\n  /** Fetches`]]],
    ];
    for (const [mod, props, name, replacements] of views) {
      const dir = path.join(scratch, `${mod}-${name}`);
      fs.cpSync(path.join(modsDir, mod), dir, {
        recursive: true,
        filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
      });
      const main = path.join(dir, 'main.js');
      const src = fs.readFileSync(main, 'utf8');
      let patched = /\bprops, /.test(src)
        ? src.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify(props)}; }\n`
        : src;
      assert.ok(patched !== src || Object.keys(props).length === 0, `${mod}: props import found`);
      for (const [find, replace] of replacements) {
        assert.ok(patched.includes(find), `${mod} ${name}: '${find}' found`);
        patched = patched.replace(find, replace);
      }
      fs.writeFileSync(main, patched);
      const out = check(dir);
      assert.match(out, /check passed/, `${mod} ${name}`);
    }
  });

  it('primer arranque: sin API tarjeta dedicada, en vuelo loading, caída tras cargar kanban con aviso; barra sin estadísticas con «—» (2026-11-19)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const checkSpec = (dir: string) =>
      execFileSync(BOND_APP, ['check', dir, '--print-spec'], {
        env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' },
        encoding: 'utf8',
        stdio: 'pipe',
        timeout: 60_000,
      });
    const patch = (mod: string, name: string, replacements: Array<[string, string]>) => {
      const dir = path.join(scratch, `${mod}-${name}`);
      fs.cpSync(path.join(modsDir, mod), dir, {
        recursive: true,
        filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
      });
      const main = path.join(dir, 'main.js');
      let patched = fs.readFileSync(main, 'utf8');
      for (const [find, replace] of replacements) {
        assert.ok(patched.includes(find), `${mod} ${name}: '${find}' found`);
        patched = patched.replace(find, replace);
      }
      fs.writeFileSync(main, patched);
      return dir;
    };
    const noRefresh: [string, string] = ['    this.refresh(cx);\n    cx.timer', '    cx.timer'];
    const noCheckSetup: [string, string] = ['    this.checkSetup(cx);\n', ''];
    const apiDown: [string, string] = ['this.apiError = null;', 'this.apiError = "fetching http://127.0.0.1:3000/api/v1/tickets failed: error sending request for url";'];

    // 1. Sin API desde el arranque: tarjeta dedicada, sin kanban de ceros; el crudo solo para revisar.
    const downSpec = checkSpec(patch('bond-board', 'board-api-down', [apiDown, noRefresh, noCheckSetup]));
    assert.match(downSpec, /check passed/);
    assert.ok(downSpec.includes('No connection to the orchestrator'), 'api-down card');
    assert.ok(downSpec.includes('btn-api-retry'), 'retry button');
    assert.ok(downSpec.includes('bond-orchestrator start'), 'says how to fix it');
    assert.ok(!downSpec.includes('col-ready'), 'no kanban of fakes');

    // 2. Primer refresco en vuelo: cargando, no un tablero vacio.
    const loadingSpec = checkSpec(patch('bond-board', 'board-loading', [noRefresh, noCheckSetup]));
    assert.match(loadingSpec, /check passed/);
    assert.ok(loadingSpec.includes('Loading the board'), 'loading state');
    assert.ok(!loadingSpec.includes('col-ready'), 'no kanban while loading');

    // 3. La API cae tras cargar: se conserva el kanban con aviso compacto, sin el crudo.
    const staleSpec = checkSpec(patch('bond-board', 'board-api-stale', [
      ['this.tickets = [];', `this.tickets = ${JSON.stringify(tickets)};`],
      ['this.runs = [];', `this.runs = ${JSON.stringify(runs)};`],
      apiDown,
      ['this.loaded = false;', 'this.loaded = true;'],
      noRefresh,
      noCheckSetup,
    ]));
    assert.match(staleSpec, /check passed/);
    assert.ok(staleSpec.includes('No answer from the orchestrator'), 'compact banner');
    assert.ok(staleSpec.includes('col-ready'), 'last board kept');
    assert.ok(!staleSpec.includes('error sending request'), 'no raw error on the banner');

    // 4. Barra de título: sin estadísticas «—»; con ellas, los números de siempre.
    const barDownSpec = checkSpec(patch('bond-titlebar', 'titlebar-no-stats', []));
    assert.match(barDownSpec, /check passed/);
    assert.ok(barDownSpec.includes('Board:') && /text "—"/.test(barDownSpec), 'dashes without stats');
    const barUpSpec = checkSpec(patch('bond-titlebar', 'titlebar-with-stats', [
      ['const stats = shared("bond.board_stats") ?? null;', 'const stats = { total: 3, counts: { ready: 1, running: 1, waiting: 0, finished: 0, error: 1 }, cost: 1.5, budget: 5 };'],
    ]));
    assert.match(barUpSpec, /check passed/);
    assert.ok(barUpSpec.includes('3 tickets'), 'stats render');
    assert.ok(!barUpSpec.includes('$1.50'), 'costes ocultos por defecto (CONFIG.costs)');
    assert.ok(!/text "—"/.test(barUpSpec), 'no dashes with stats');
  });

  it('pantalla principal (2026-11-24): columnas en español y a todo el ancho, tarjeta compacta, contadores con nombre, Azure/Jira en la barra de estado', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const specOf = (mod: string, name: string, fixedProps: Record<string, unknown>, patches: Array<[string, string]>) => {
      const dir = path.join(scratch, `${mod}-${name}`);
      fs.cpSync(path.join(modsDir, mod), dir, { recursive: true, filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src) });
      const main = path.join(dir, 'main.js');
      let out = fs.readFileSync(main, 'utf8');
      out = out.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify(fixedProps)}; }\n`;
      for (const [a, b] of patches) {
        assert.ok(out.includes(a), `${mod} ${name}: '${a}' found`);
        out = out.replace(a, b);
      }
      fs.writeFileSync(main, out);
      return execFileSync(BOND_APP, ['check', dir, '--print-spec'], { env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' }, encoding: 'utf8', stdio: 'pipe', timeout: 60_000 });
    };
    const withJira = [...tickets, { id: 'jira-corp-vel-7', title: 'Arreglar el zip', repo_url: 'https://dev.azure.com/acme/P/_git/api', target_branch: 'feat/jira-corp-vel-7', agent: 'pi', budget_usd: 1, timeout_minutes: 20, status: 'ready', issue_url: 'https://corp.atlassian.net/browse/VEL-7' }];
    const BOARD: Array<[string, string]> = [
      ['this.tickets = [];', `this.tickets = ${JSON.stringify(withJira)};`],
      ['this.runs = [];', `this.runs = ${JSON.stringify(runs)};`],
      ['this.loaded = false;', 'this.loaded = true;'],
      ['    this.refresh(cx);\n    cx.timer', '    cx.timer'],
      ['    this.checkSetup(cx);\n', ''],
    ];
    const board = specOf('bond-board', 'main-board', {}, BOARD);
    assert.match(board, /check passed/);
    for (const label of ['"READY"', '"RUNNING"', '"FAILED"']) assert.ok(board.includes(label), label);
    assert.ok(!/"LISTOS"|"EN CURSO"|"EN ESPERA"|"TERMINADOS"/.test(board), 'columns in Bond\'s language (English in tests)');
    // En espera y Terminados, vacías: abiertas con una línea corta, sin el hueco punteado.
    assert.ok(board.includes('col-waiting') && board.includes('Nothing waiting') && board.includes('Nothing finished') && !board.includes('No tasks finished today'));
    // Tarjeta: chip de la issue (Jira), host AZ/GH, rama; fuera las etiquetas y el pie de siempre.
    assert.ok(board.includes('card-issue-jira-corp-vel-7') && board.includes('"VEL-7"') && board.includes('"AZ"') && board.includes('"GH"'));
    assert.ok(!board.includes('Haz clic para') && !board.includes('"repo:"') && !board.includes('historia:'));
    assert.ok(board.includes('"acme/P/api"'), 'repo de Azure abreviado, no la URL');
    // La acción principal aparece al pasar el ratón.
    const hover = specOf('bond-board', 'main-hover', {}, [...BOARD, ['this.boardMode = "kanban";', 'this.boardMode = "kanban"; this.hoveredCard = "t-ready";']]);
    assert.ok(hover.includes('card-act-t-ready') && hover.includes('Launch…'));
    // Filtrar por columna (contadores de la barra de título): solo esa, con la vuelta a todas.
    const only = specOf('bond-board', 'main-only', {}, [...BOARD, ['this.loaded = true;', 'this.loaded = true; setShared("bond.board.filter", { column: "running" });']]);
    assert.ok(only.includes('card-t-run') && !only.includes('card-t-ready') && !only.includes('col-ready') && only.includes('col-show-all') && only.includes('Show all columns'));
    // Tablero sin tickets: «Listos» abierta con su pista (no «arrastra»).
    const empty = specOf('bond-board', 'main-empty', {}, [['this.loaded = false;', 'this.loaded = true;'], ['    this.refresh(cx);\n    cx.timer', '    cx.timer'], ['    this.checkSetup(cx);\n', '']]);
    assert.ok(empty.includes('No pending tasks') && empty.includes('+ New ticket') && !empty.includes('arrastra'));

    // Barra de título: «Ajustes», singular, contadores con nombre y filtro.
    const STATS = (column: string | null) => [['this.seenStats = null;', `this.seenStats = null; setShared("bond.board_stats", ${JSON.stringify({ total: 1, counts: { ready: 1, running: 0, waiting: 0, finished: 0, error: 0 } })}); setShared("bond.board.filter", ${JSON.stringify({ column })});`]] as Array<[string, string]>;
    const bar = specOf('bond-titlebar', 'main-bar', {}, STATS(null));
    assert.ok(bar.includes('"Settings"') && !bar.includes('"Ajustes"') && bar.includes('1 ticket"') && bar.includes('1 ready') && bar.includes('0 running'));
    assert.ok(!/ wait"/.test(bar) && !bar.includes('count-error'), 'sin «wait»; «con error» solo si hay');
    assert.ok(specOf('bond-titlebar', 'main-bar-f', {}, STATS('ready')).includes('Clear the filter'));

    // Barra de estado: Azure y Jira configurados.
    const st = specOf('bond-status', 'main-status', {}, [['this.state = { api: null, github: null, runs: null };', `this.state = ${JSON.stringify({ api: { ok: true }, github: { configured: true, login: 'octo' }, runs: [], azure: { configured: true, org_url: 'https://dev.azure.com/acme' }, jira: { configured: true, site: 'https://corp.atlassian.net' } })}; return;`]]);
    assert.ok(st.includes('st-azure') && st.includes('Azure: acme') && st.includes('st-jira') && st.includes('Jira: corp'));

    // Pestañas sin nombre: el agente y su terminal, no la posición.
    const tabsSrc = fs.readFileSync(path.join(modsDir, 'bond-tabs', 'main.js'), 'utf8');
    assert.match(tabsSrc, /c\.named === false/);
    // Panel de Agentes: sin el título ni la rama repetidos; estado en español.
    const agentsSrc = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
    assert.ok(!agentsSrc.includes('agents-run-title') && agentsSrc.includes('tr(`bond-agents.run_state.${s.state}`)'));
    // Ningún color fijo en los mods: todos salen del tema o de markColor/stateColor.
    for (const m of ['bond-board', 'bond-titlebar', 'bond-agents', 'bond-status', 'bond-tabs', 'bond-settings', 'bond-pane']) {
      assert.ok(!/"#[0-9a-fA-F]{6}"/.test(fs.readFileSync(path.join(modsDir, m, 'main.js'), 'utf8')), `${m} sin hex fijos`);
    }
  });

  it('alta en tres bloques (Qué · Dónde · Quién, 2026-11-24): origen, historia editable, repo aparte, opciones plegadas y resumen', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const dir = path.join(scratch, 'bond-board-create-3b');
    fs.cpSync(path.join(modsDir, 'bond-board'), dir, { recursive: true, filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src) });
    const main = path.join(dir, 'main.js');
    let src = fs.readFileSync(main, 'utf8');
    src = src.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify({ view: 'create', overlay: 'o1' })}; }\n`;
    const spec = (patches: Array<[string, string]> = []) => {
      let out = src;
      for (const [a, b] of patches) {
        assert.ok(out.includes(a), `'${a}' found`);
        out = out.replace(a, b);
      }
      fs.writeFileSync(main, out);
      return execFileSync(BOND_APP, ['check', dir, '--print-spec'], { env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' }, encoding: 'utf8', stdio: 'pipe', timeout: 60_000 });
    };
    const GH = `[{ url: "https://github.com/org/repo/issues/42", number: 42, owner: "org", repo: "repo", title: "Preparar el informe", ready: true, labels: ["ready"], body: "Cuerpo" }, { url: "https://github.com/other/x/issues/7", number: 7, owner: "other", repo: "x", title: "Pulir borde", ready: false, labels: [] }]`;

    // 1. Por defecto: tres bloques, origen GitHub/Jira/a mano, historia editable, opciones plegadas.
    const plain = spec();
    assert.match(plain, /check passed/);
    for (const id of ['create-block-1', 'create-block-2', 'create-block-3', 'src-github', 'src-jira', 'src-manual', 'create-summary', 'opts-toggle']) assert.ok(plain.includes(id), id);
    assert.ok(plain.includes('Story (what the agent reads; editable)') && plain.includes("the repo need not be the issue's"));
    assert.ok(!plain.includes('Descripción') && !plain.includes('Encargo') && !plain.includes('Verificación'), 'campos fuera');
    assert.ok(plain.includes('Model') && !plain.includes('USD cap'), 'modelo para pi; tope USD oculto sin costes');
    assert.ok(!plain.includes('ticket-docker') && plain.includes('bondify yes · Docker no · no timeout'), 'opciones plegadas con su resumen (un repo: solo Bondificar, decisión 2026-11-27)');
    assert.ok(plain.includes('no repo chosen') && plain.includes("Ready: it doesn't start until you launch it"));

    // 2. Issues de GitHub asignadas en la lista; elegida, se pliega y precarga su repo (cambiable).
    const list = spec([['this.assignedPool = null;', `this.assignedPool = ${GH};`]]);
    assert.ok(list.includes('iss-row-org-repo-42') && list.includes('iss-row-other-x-7') && list.includes('Preparar el informe'));
    const picked = spec([
      ['this.pickedIssue = null;', 'this.pickedIssue = { url: "https://github.com/org/repo/issues/42", owner: "org", repo: "repo", number: 42, title: "Haz esto", ready: true };'],
      ['this.choosing = true;', 'this.choosing = false;'],
      ['this.repoSel = null;', 'this.repoSel = { url: "https://github.com/org/repo", label: "org/repo", host: "github" };'],
      ['this.repoChoosing = true;', 'this.repoChoosing = false;'],
    ]);
    assert.ok(picked.includes('iss-change') && picked.includes('repo-change') && picked.includes('from #42'));
    assert.ok(picked.includes('branch feat/gh-org-repo-42') && picked.includes('"GitHub"'), 'resumen con la rama y el host');

    // 3. Jira: su buscador y sus issues.
    const jira = spec([
      ['this.source = "github";', 'this.source = "jira"; this.issueProvider = "jira";'],
      ['this.assignedPool = null;', 'this.assignedPool = [{ key: "PROJ-101", summary: "Support Jira Cloud", url: "https://corp.atlassian.net/browse/PROJ-101", status: "To Do", project: "Core" }];'],
    ]);
    assert.ok(jira.includes('iss-jira-go') && jira.includes('iss-row-PROJ-101') && jira.includes('Support Jira Cloud') && jira.includes('"To Do"'));
    assert.ok(jira.includes('iss-jira-mine') && jira.includes('✓ Assigned to me'), 'filtro «Asignadas a mí», activo por defecto');
    const jiraAll = spec([['this.source = "github";', 'this.source = "jira"; this.issueProvider = "jira";'], ['this.jiraMine = true;', 'this.jiraMine = false;'], ['this.assignedPool = null;', 'this.assignedPool = [];']]);
    assert.ok(jiraAll.includes('iss-jira-mine') && !jiraAll.includes('✓ Assigned to me') && jiraAll.includes('No issues: search by text'));
    assert.ok(!jira.includes('Jira (después)'));

    // 4. Dónde: favoritos, recientes, GitHub y Azure con filtros; ★ marca el favorito.
    const repos = spec([['this.repoSuggest = null;', 'this.repoSuggest = [{ url: "https://dev.azure.com/acme/P/_git/api", label: "acme/P/api", host: "azure", base: "main", favorite: true, recent: true }, { url: "https://github.com/org/web", label: "org/web", host: "github", favorite: false, recent: true }];']]);
    for (const id of ['rf-todos', 'rf-recientes', 'rf-github', 'rf-azure', 'repo-row-https___dev.azure.com_acme_P__git_api', 'repo-fav-https___github.com_org_web']) assert.ok(repos.includes(id), id);
    assert.ok(repos.includes('"★"') && repos.includes('"↺"') && repos.includes('"Azure"'));

    // 5. Varios (hub): chips de repos y aviso de que solo GitHub.
    const hub = spec([['this.mode = "repo";', 'this.mode = "list";'], ['this.listRepos = [];', 'this.listRepos = [{ url: "https://github.com/org/a", label: "org/a" }];']]);
    assert.ok(hub.includes('list-chip-https___github.com_org_a') && hub.includes('A hub only takes GitHub repos'));

    // 6. Opciones abiertas: bondificar, Docker (con el aviso y la marca de devcontainer) y timeout.
    const opts = spec([['this.optionsOpen = false;', 'this.optionsOpen = true;'], ['this.devcontainerRepo = null;', 'this.devcontainerRepo = "o/r"; this.docker = true; this.dockerTouched = true;']]);
    assert.ok(opts.includes('ticket-bondify') && opts.includes('ticket-docker') && opts.includes('is privileged') && opts.includes('Timeout min'));
    assert.ok(opts.includes('This repo has a devcontainer'), 'aviso en Dónde');

    // 7. Hub detectado (hub.toml): sin botones de modo; leyenda y paso a hub, o repo normal.
    assert.ok(!plain.includes('mode-hub') && !plain.includes('mode-repo'), 'el modo no se elige a mano');
    const SEL: Array<[string, string]> = [
      ['this.repoSel = null;', 'this.repoSel = { url: "https://github.com/org/hub", label: "org/hub", host: "github" };'],
      ['this.repoChoosing = true;', 'this.repoChoosing = false;'],
      ['this.hubDetected = null;', 'this.hubDetected = "https://github.com/org/hub";'],
    ];
    const hubSel = spec([...SEL, ['this.mode = "repo";', 'this.mode = "hub";']]);
    assert.ok(hubSel.includes('repo-hub-detected') && hubSel.includes('Hub detected') && hubSel.includes('Treat it as a plain repo'));
    assert.ok(hubSel.includes('org/hub (hub)') && hubSel.includes("Hub's base branch"), 'resumen y rama del hub');
    const asRepo = spec([...SEL, ['this.hubAsRepo = false;', 'this.hubAsRepo = true;']]);
    assert.ok(asRepo.includes('Hub detected, treated as a plain repo') && asRepo.includes('Use it as a hub') && !asRepo.includes('org/hub (hub)'));
  });

  it('Nuevo ticket «Desde una PR» (P3): selector De cero | Desde una PR, búsqueda, forks/cerradas deshabilitadas, resumen y hub', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const dir = path.join(scratch, 'bond-board-create-pr');
    fs.cpSync(path.join(modsDir, 'bond-board'), dir, { recursive: true, filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src) });
    const main = path.join(dir, 'main.js');
    let src = fs.readFileSync(main, 'utf8');
    src = src.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify({ view: 'create', overlay: 'o1' })}; }\n`;
    const spec = (patches: Array<[string, string]> = []) => {
      let out = src;
      for (const [a, b] of patches) {
        assert.ok(out.includes(a), `'${a}' found`);
        out = out.replace(a, b);
      }
      fs.writeFileSync(main, out);
      return execFileSync(BOND_APP, ['check', dir, '--print-spec'], { env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' }, encoding: 'utf8', stdio: 'pipe', timeout: 60_000 });
    };

    // 1. Selector visible al principio: De cero (por defecto) | Desde una PR.
    const scratchSpec = spec();
    assert.match(scratchSpec, /check passed/);
    assert.ok(scratchSpec.includes('kind-scratch') && scratchSpec.includes('kind-pr') && scratchSpec.includes('From scratch') && scratchSpec.includes('From a PR'));

    // 2. Modo «Desde una PR»: lista con loading/error/vacío, chip de host y PR de fork deshabilitada.
    const prList = spec([
      ['this.createKind = "scratch";', 'this.createKind = "pr";'],
      ['this.prResults = null;', 'this.prResults = [{ url: "https://github.com/org/api/pull/42", host: "github", number: 42, title: "Arreglar login", repo_label: "org/api", draft: false }, { url: "https://dev.azure.com/acme/P/_git/web/pullrequest/9", host: "azure", number: 9, title: "Fork PR", repo_label: "acme/P/web", is_fork: true }];'],
    ]);
    assert.ok(prList.includes('pr-list') && prList.includes('Arreglar login') && prList.includes('#42'));
    assert.ok(prList.includes('"GitHub"') && prList.includes('"Azure"'));
    assert.ok(prList.includes('fork, read-only'), 'PR de fork deshabilitada con motivo');
    // Filtros de la búsqueda: dónde (Todas · GitHub · Azure) y de quién (Todas · Asignadas a mí · Mías).
    for (const id of ['prh-todas', 'prh-github', 'prh-azure', 'prm-todas', 'prm-assigned', 'prm-author']) assert.ok(prList.includes(id), id);
    assert.ok(prList.includes('Assigned to me') && prList.includes('"Mine"'));
    assert.ok(prList.includes('First choose a PR or paste its URL above'), 'Dónde espera la PR');

    // 3. PR elegida: rellena Qué (título/historia editables), fija Dónde (sin buscador ni base editable) y resumen «PR #n · rama X → base».
    const prPicked = spec([
      ['this.createKind = "scratch";', 'this.createKind = "pr";'],
      ['this.pickedPr = null;', 'this.pickedPr = { kind: "pr", host: "github", url: "https://github.com/org/api/pull/42", repo_url: "https://github.com/org/api.git", repo_label: "org/api", number: 42, title: "Arreglar login", body: "Detalle", head: "feat/login", base: "main", state: "open", is_fork: false, is_hub: false };'],
      ['this.prChoosing = true;', 'this.prChoosing = false;'],
    ]);
    assert.ok(prPicked.includes('pr-change') && prPicked.includes('from PR #42'));
    assert.ok(prPicked.includes('pr-where-repo') && prPicked.includes('pr-where-branch') && prPicked.includes('feat/login → main'));
    assert.ok(!prPicked.includes('repo-change') && !prPicked.includes('rf-todos'), 'repo y base no editables');
    assert.ok(prPicked.includes('PR #42 · branch feat/login → main'), 'resumen con PR, rama y base');

    // 4. Rama sin PR y hub: resumen «rama X → base» y «hub» (y Motor de equipo al abrir Opciones).
    const branchHub = spec([
      ['this.createKind = "scratch";', 'this.createKind = "pr";'],
      ['this.pickedPr = null;', 'this.pickedPr = { kind: "branch", host: "github", url: "https://github.com/org/hub/tree/feat/x", repo_url: "https://github.com/org/hub.git", repo_label: "org/hub", title: "feat/x", body: "", head: "feat/x", base: "main", state: "open", is_fork: false, is_hub: true };'],
      ['this.prChoosing = true;', 'this.prChoosing = false;'],
      ['this.optionsOpen = false;', 'this.optionsOpen = true;'],
    ]);
    assert.ok(branchHub.includes('branch feat/x → main') && !branchHub.includes('PR #'));
    assert.ok(branchHub.includes('pr-where-hub') && branchHub.includes('"hub"') && branchHub.includes('Team engine'));

    // 5. P5: PR de un repo con hubs propuestos -> selector 'Hub' + 'Ninguno (solo este repo)', lista de repos del hub y resumen.
    const repoWithHubs = spec([
      ['this.createKind = "scratch";', 'this.createKind = "pr";'],
      ['this.pickedPr = null;', 'this.pickedPr = { kind: "pr", host: "azure", url: "https://dev.azure.com/veltechai/NAVIS/_git/api/pullrequest/17", repo_url: "https://dev.azure.com/veltechai/NAVIS/_git/api", repo_label: "veltechai/NAVIS/api", number: 17, title: "Vertical", body: "", head: "feat/v", base: "develop", state: "open", is_fork: false, is_hub: false, hubs: [{ url: "https://dev.azure.com/veltechai/NAVIS/_git/ismHUB", name: "ismHUB" }], hub: { url: "https://dev.azure.com/veltechai/NAVIS/_git/ismHUB", name: "ismHUB", base: "develop", repos: [{ name: "api", url: "https://dev.azure.com/veltechai/NAVIS/_git/api", base: "develop", branch_exists: true, pr_url: "https://dev.azure.com/veltechai/NAVIS/_git/api/pullrequest/17" }, { name: "web", url: "https://dev.azure.com/veltechai/NAVIS/_git/web", base: "develop", branch_exists: false, pr_url: null }] } }; this.pickedPrHub = "https://dev.azure.com/veltechai/NAVIS/_git/ismHUB";'],
      ['this.prChoosing = true;', 'this.prChoosing = false;'],
    ]);
    assert.ok(repoWithHubs.includes('pr-hub-selector') && repoWithHubs.includes('None (this repo only)') && repoWithHubs.includes('ismHUB'));
    assert.ok(repoWithHubs.includes('pr-hub-repos') && repoWithHubs.includes('PR #17 · branch feat/v') && repoWithHubs.includes('no branch: base develop'));
    assert.ok(repoWithHubs.includes('veltechai/NAVIS/api · hub ismHUB'));
  });

  it('Ajustes P1 (2026-11-24): diálogo modal con secciones y marcas; el asistente recorre las mismas secciones (Agentes → GitHub → Imagen)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const checkSpec = (dir: string) =>
      execFileSync(BOND_APP, ['check', dir, '--print-spec'], {
        env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' },
        encoding: 'utf8',
        stdio: 'pipe',
        timeout: 60_000,
      });
    const settings = (name: string, fixedProps: Record<string, unknown>, replacements: Array<[string, string]>) => {
      const dir = path.join(scratch, `bond-settings-${name}`);
      fs.cpSync(path.join(modsDir, 'bond-settings'), dir, {
        recursive: true,
        filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
      });
      const main = path.join(dir, 'main.js');
      let patched = fs.readFileSync(main, 'utf8');
      patched = patched.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify(fixedProps)}; }\n`;
      for (const [find, replace] of [['    this.load(cx);\n    cx.timer.every(1000', '    cx.timer.every(1000'], ...replacements]) {
        assert.ok(patched.includes(find), `bond-settings ${name}: '${find}' found`);
        patched = patched.replace(find, replace);
      }
      fs.writeFileSync(main, patched);
      return checkSpec(dir);
    };
    const SETUP = (over: Record<string, unknown> = {}) => JSON.stringify({
      complete: false,
      setup_done: false,
      agents_selected: ['pi', 'claude'],
      agents: ['pi', 'claude', 'codex', 'copilot', 'agy'].map((agent) => ({ agent, configured: agent === 'pi' })),
      github: { configured: false },
      image: { present: false },
      ...over,
    });
    const CREDS_PI = JSON.stringify([{ agent: 'pi', provider: 'anthropic', configured: true, updated_at: '2026-11-01T10:00:00Z' }]);
    const withSetup = (json: string): [string, string] => ['this.setup = null; // W-P2', `this.setup = ${json}; //`];
    const withCreds = (json: string): [string, string] => ['    this.creds = [];', `    this.creds = ${json};`];
    const withConn = (state: string): [string, string] => ['this.conn = null;', `this.conn = { state: "${state}", detail: "x" };`];

    // 1. Ajustes: cabecera, las secciones y la sección pedida.
    const agents = settings('dlg-agents', { view: 'settings', section: 'agents' }, [withSetup(SETUP()), withCreds(CREDS_PI), withConn('ok')]);
    assert.match(agents, /check passed/);
    assert.ok(agents.includes('"Settings"') && agents.includes('bond-settings-dialog'));
    for (const id of ['orchestrator', 'agents', 'github', 'azure', 'jira', 'image', 'advanced']) assert.ok(agents.includes(`nav-${id}`), `sección ${id}`);
    assert.ok(!/W-P\d|\(D\d+\)/.test(agents), 'sin códigos internos en pantalla');
    // Agentes: solo los elegidos, con estado y una acción; el resto para añadir.
    assert.ok(agents.includes('agent-row-pi') && agents.includes('agent-row-claude') && !agents.includes('agent-row-codex'));
    assert.ok(agents.includes('"anthropic"') && agents.includes('no credential · its tickets get blocked'), 'estado por agente');
    assert.ok(agents.includes('"Configure"') && agents.includes('"Connect"'));
    for (const a of ['codex', 'copilot', 'agy']) assert.ok(agents.includes(`agent-add-${a}`), `añadir ${a}`);
    assert.ok(agents.includes('local model / OpenAI-compatible'), 'pi ofrece el formulario');
    // Marcas: Agentes (claude sin credencial), GitHub e Imagen pendientes; Orquestador bien; Jira opcional sin marca.
    assert.ok(agents.includes('nav-mark-agents') && agents.includes('nav-mark-github') && agents.includes('nav-mark-image'));
    assert.ok(!agents.includes('nav-mark-orchestrator') && !agents.includes('nav-mark-jira'));

    // 2. Imagen desfasada: faltan agentes elegidos y grupos → ⟳ en la navegación, aviso en la
    //    fila y en la sección; los grupos como casillas, los SDK aparte y desmarcados (P3).
    const CATALOG = [
      { id: 'esenciales', label: 'Esenciales para agentes', description: 'ripgrep, jq', default: true, size_mb: 480 },
      { id: 'busqueda', label: 'Búsqueda de código', description: 'ast-grep', default: true, size_mb: 60 },
      { id: 'shell', label: 'Shell para humanos', description: 'zsh', default: true, size_mb: 80 },
      { id: 'go', label: 'Go', description: 'toolchain', default: false, size_mb: 250 },
      { id: 'cloud', label: 'Cloud', description: 'az', default: false, size_mb: 1200 },
    ];
    const stale = SETUP({
      agents_selected: ['pi', 'codex'], tools_selected: ['esenciales', 'shell'], apt_extra: ['tmux'], catalog: CATALOG,
      image: { present: true, agents: ['pi', 'claude'], tools: ['esenciales', 'busqueda'], stale: true, missing_agents: ['codex'], missing_tools: ['shell'], extra_tools: ['busqueda'], apt_changed: true },
    });
    const img = settings('dlg-image', { view: 'settings', section: 'image' }, [withSetup(stale), withConn('ok')]);
    assert.match(img, /check passed/);
    assert.ok(img.includes('"Out of date"') && img.includes('image-agent-pi') && img.includes('image-agent-claude'));
    assert.ok(img.includes('⟳ Changes not applied yet: add codex · install shell · remove busqueda · apt packages. Rebuild to apply them.'));
    assert.ok(img.includes("It also carries claude, which you haven't chosen."));
    assert.ok(img.includes('"⟳"') && img.includes('"Rebuild"'));
    for (const id of ['esenciales', 'busqueda', 'shell', 'go', 'cloud']) assert.ok(img.includes(`tool-${id}`), `grupo ${id}`);
    assert.ok(img.includes('SDKs and extras (optional'), 'los SDK aparte');
    assert.ok(img.includes('tool-state-shell') && img.includes('"missing"') && img.includes('"extra"') && img.includes('"in the image"'));
    assert.ok(img.includes('"~1.2 GB"') && img.includes('"~480 MB"'), 'tamaño por grupo');
    assert.ok(img.includes('Chosen tools: ~0.6 GB'), 'total de lo elegido');
    assert.ok(img.includes('Extra Debian packages') && img.includes('apt-save'));
    const fresh = settings('dlg-image-ok', { view: 'settings', section: 'image' }, [withSetup(SETUP({
      agents_selected: ['pi'], tools_selected: ['esenciales'], catalog: CATALOG,
      image: { present: true, agents: ['pi'], tools: ['esenciales'], stale: false, missing_agents: [], missing_tools: [], extra_tools: [], apt_changed: false },
    })), withConn('ok')]);
    assert.ok(fresh.includes('"Up to date"') && !fresh.includes('image-stale') && !fresh.includes('nav-mark-image'));
    // Solo cambió la receta (setup.sh, versions.env…): desfasada con ese motivo.
    const recipe = settings('dlg-image-recipe', { view: 'settings', section: 'image' }, [withSetup(SETUP({
      agents_selected: ['pi'], tools_selected: ['esenciales'], catalog: CATALOG,
      image: { present: true, agents: ['pi'], tools: ['esenciales'], stale: true, missing_agents: [], missing_tools: [], extra_tools: [], apt_changed: false, recipe_changed: true },
    })), withConn('ok')]);
    assert.ok(recipe.includes('"Out of date"') && recipe.includes('image recipe updated in bond-app') && recipe.includes('nav-mark-image'));
    // Build en marcha: barra con paso, total y lo que hace; el botón no relanza.
    const building = settings('dlg-image-building', { view: 'settings', section: 'image' }, [withSetup(stale), withConn('ok'),
      ['this.rbStatus = null;', 'this.rbStatus = { running: true, step: 12, total: 27, detail: "agente instalado: claude@2.1.328", started_at: "2026-11-24T09:00:00Z" };']]);
    assert.match(building, /check passed/);
    assert.ok(building.includes('image-progress') && building.includes('"Step 12 of 27"') && building.includes('agente instalado: claude@2.1.328'));
    assert.ok(building.includes('.w[Str("44%")]'), 'barra al 44 %');
    assert.ok(building.includes('"Rebuilding…"') && building.includes('you can close Settings, the build keeps going'));
    const failed = settings('dlg-image-failed', { view: 'settings', section: 'image' }, [withSetup(stale), withConn('ok'),
      ['this.rbStatus = null;', 'this.rbStatus = { running: false, ok: false, error: "Runner image build failed for bond-app-runner:p7" };']]);
    assert.ok(failed.includes('image-build-error') && failed.includes('The last build failed: Runner image build failed'));
    const staleRow = settings('dlg-agents-stale', { view: 'settings', section: 'agents' }, [withSetup(stale), withConn('ok')]);
    assert.ok(staleRow.includes('agent-noimage-codex') && !staleRow.includes('agent-noimage-pi'));

    // 3. GitHub: un solo estado; con sesión local, «Usar la sesión de gh».
    const gh = settings('dlg-github', { view: 'settings', section: 'github' }, [withSetup(SETUP()), withConn('ok'),
      ['this.ghLocal = null;', 'this.ghLocal = { installed: true, ok: true, login: "octo-cat" };']]);
    assert.match(gh, /check passed/);
    assert.ok(gh.includes('"Not connected"') && gh.includes('Use the gh session (octo-cat)'));
    const ghOk = settings('dlg-github-ok', { view: 'settings', section: 'github' }, [withSetup(SETUP()), withConn('ok'),
      ['this.github = null;', 'this.github = { configured: true, login: "octo-cat" };'],
      ['this.ghLocal = null;', 'this.ghLocal = { installed: true, ok: true, login: "octo-cat" };']]);
    assert.ok(ghOk.includes('Connected as octo-cat') && ghOk.includes('"Remove"') && !ghOk.includes('Use the gh session'), 'sin estados contradictorios');

    // 3b. Azure DevOps (plan bond-app-azure-jira P1): opcional, campos, interruptor de agentes.
    const az0 = settings('dlg-azure-none', { view: 'settings', section: 'azure' }, [withSetup(SETUP()), withConn('ok')]);
    assert.match(az0, /check passed/);
    assert.ok(az0.includes('nav-azure') && az0.includes('"Not connected"') && az0.includes('Optional: only needed'));
    assert.ok(az0.includes('azure-agents') && az0.includes('Available to the run') && az0.includes('AZURE_DEVOPS_PAT'));
    assert.ok(!az0.includes('nav-mark-azure'), 'opcional: sin marca de pendiente');
    const az1 = settings('dlg-azure-ok', { view: 'settings', section: 'azure' }, [withSetup(SETUP()), withConn('ok'),
      ['this.azureDevOps = null;', 'this.azureDevOps = { configured: true, org_url: "https://dev.azure.com/acme", account: "Ana <ana@acme.com>", agents_enabled: true };']]);
    assert.ok(az1.includes('Connected as Ana <ana@acme.com>') && az1.includes('Organization: https://dev.azure.com/acme'));
    assert.ok(az1.includes('PAT (empty: keeps the stored one)') && az1.includes('azure-remove'));
    // 3b. Jira: estado, campos, interruptor para agentes y sin enseñar el token
    const jiraUnconfigured = settings('dlg-jira-unconfigured', { view: 'settings', section: 'jira' }, [withSetup(SETUP()), withConn('ok')]);
    assert.match(jiraUnconfigured, /check passed/);
    assert.ok(jiraUnconfigured.includes('"Not connected"') && jiraUnconfigured.includes('jira-save'));
    assert.ok(!jiraUnconfigured.includes('nav-mark-jira'), 'Jira es opcional: sin marca si no está configurado');

    const jiraConfigured = settings('dlg-jira-configured', { view: 'settings', section: 'jira' }, [
      withSetup(SETUP()), withConn('ok'),
      ['this.jira = null;', 'this.jira = { configured: true, site: "https://my-team.atlassian.net", email: "user@example.com", account_name: "Jane Doe", agents_enabled: true };']
    ]);
    assert.match(jiraConfigured, /check passed/);
    assert.ok(jiraConfigured.includes('Connected as Jane Doe on https://my-team.atlassian.net'));
    assert.ok(jiraConfigured.includes('"Remove"') && jiraConfigured.includes('"Save"'));
    assert.ok(jiraConfigured.includes('Available to the agents'));
    assert.ok(jiraConfigured.includes('Risk warning'));
    assert.ok(jiraConfigured.includes('empty to keep'), 'token vacío = conservar el guardado (F8)');
    assert.ok(!jiraConfigured.includes('nav-mark-jira'), 'sin marca cuando está configurado correctamente');

    const jiraInvalid = settings('dlg-jira-invalid', { view: 'settings', section: 'jira' }, [
      withSetup(SETUP()), withConn('ok'),
      ['this.jira = null;', 'this.jira = { configured: true, site: "https://my-team.atlassian.net", email: "user@example.com", invalid: true };']
    ]);
    assert.ok(jiraInvalid.includes('nav-mark-jira'), 'marca ⚠ solo con credencial inválida');

    // 4. Orquestador caído: marca, «Arrancar» y el diagnóstico.
    const down = settings('dlg-orch', { view: 'settings', section: 'orchestrator' }, [withSetup(SETUP()), withConn('down')]);
    assert.match(down, /check passed/);
    assert.ok(down.includes('"Not responding"') && down.includes('"Start"') && down.includes('nav-mark-orchestrator'));

    // 5. Asistente: cuatro pasos con «Azure DevOps y Jira» opcional/saltable entre GitHub e Imagen.
    const w1 = settings('wiz-1', { view: 'wizard', step: 1 }, [withSetup(SETUP()), withCreds(CREDS_PI)]);
    assert.match(w1, /check passed/);
    assert.ok(w1.includes('Initial setup') && w1.includes('Step 1 of 4') && w1.includes('bond-wizard'));
    assert.ok(
      w1.includes('1  Agents') && w1.includes('2  GitHub') && w1.includes('3  Azure DevOps and Jira') && w1.includes('4  Image')
      && !w1.includes('nav-advanced'),
    );
    assert.ok(w1.includes('agent-row-pi') && w1.includes('"Next"') && !w1.includes('"Back"'));

    const w3 = settings('wiz-3', { view: 'wizard', step: 3 }, [withSetup(SETUP())]);
    assert.match(w3, /check passed/);
    assert.ok(w3.includes('Step 3 of 4') && w3.includes('wiz-integrations') && w3.includes('wiz-skip') && w3.includes('"Skip"'));
    assert.ok(w3.includes('azure-save') && w3.includes('jira-save') && w3.includes('"Next"') && w3.includes('"Back"'));

    const w4 = settings('wiz-4', { view: 'wizard', step: 4 }, [withSetup(SETUP())]);
    assert.ok(w4.includes('Step 4 of 4') && w4.includes('"Finish"') && w4.includes('"Back"') && w4.includes('"Build"'));
    assert.ok(w4.includes('Still pending after you finish: GitHub · runner image'));
    assert.ok(w4.includes('"✓"'), 'pasos anteriores marcados');

    // 6. Comportamiento en el código: la selección se guarda con cada clic, Esc cierra sin
    //    perder nada, y Agentes exige selección y una credencial para seguir.
    const src = fs.readFileSync(path.join(modsDir, 'bond-settings', 'main.js'), 'utf8');
    assert.ok(src.includes('this.setup = await api("/setup", { method: "PUT", body: { agents_selected: sel } });'), 'cada clic guarda la selección');
    assert.match(src, /if \(e\.key === "escape"\) \{\n\s*closeOverlay\(props\(\)\.overlay\);/);
    assert.ok(src.includes('this.error = tr("wizard.need_agent");') && src.includes('this.error = tr("wizard.need_credential");'));
    assert.ok(src.includes('body: agents.length ? { agents } : {}'), 'el rebuild lleva los agentes elegidos');
    assert.ok(src.includes('body: { tools_selected: sel }'), 'cada casilla de herramientas se guarda');
    assert.match(fs.readFileSync(path.join(modsDir, 'bond-board', 'main.js'), 'utf8'),
      /const SHELL_ARGV = \["sh", "-c", "if command -v zsh >\/dev\/null 2>&1; then exec zsh -l; else exec bash -l; fi"\]/, 'Shell abre zsh si está');

    // 7. Quién lo abre: la barra de título, la de estado y el aviso del tablero, como diálogo;
    //    y el tablero ofrece el asistente una vez por sesión.
    // Avanzado: los repos favoritos del alta (★), cada uno con ✕ para quitarlo.
    const favNone = settings('dlg-fav-none', { view: 'settings', section: 'advanced' }, [withSetup(SETUP()), withConn('ok')]);
    assert.ok(favNone.includes('Favorite repos') && favNone.includes('No favorites'));
    const favs = settings('dlg-fav', { view: 'settings', section: 'advanced' }, [withSetup(SETUP()), withConn('ok'),
      ['this.favorites = null;', 'this.favorites = ["https://github.com/org/web", "https://dev.azure.com/acme/Web%20App/_git/api"];'],
      ['this.doctor = null;', 'this.doctor = { ok: false, platform: "linux", summary: { ok: 1, warn: 1, fail: 1 }, checks: [{ id: "node", name: "Node.js", status: "ok", essential: true, detail: "v22.15.0" }, { id: "gh", name: "GitHub CLI", status: "warn", essential: false, detail: "not found", fix: "install gh" }, { id: "docker", name: "Docker", status: "fail", essential: true, detail: "daemon down", fix: "systemctl start docker" }] };']]);
    assert.ok(favs.includes('org/web') && favs.includes('acme/Web App/api') && favs.includes('fav-del-https___github.com_org_web'));
    assert.ok(favs.includes('doctor-block') && favs.includes('Installation status') && favs.includes('doctor-refresh') && favs.includes('"Check again"'));
    assert.ok(favs.includes('versions-block') && favs.includes('updates-check') && favs.includes('diagnose-block') && favs.includes('diagnose-issue'), 'Versiones and «Informar de un problema»');
    assert.ok(favs.includes('doctor-summary') && favs.includes('1 ok · 1 warnings · 1 failures'));
    assert.ok(favs.includes('doctor-check-node') && favs.includes('doctor-check-gh') && favs.includes('doctor-check-docker'));
    assert.ok(favs.includes('doctor-fix-docker') && favs.includes('Fix: systemctl start docker'));
    const brandSrc = fs.readFileSync(path.join(modsDir, 'bond-settings', 'brand.js'), 'utf8');
    assert.match(brandSrc, /export function settingsOverlay/);
    assert.match(fs.readFileSync(path.join(modsDir, 'bond-titlebar', 'main.js'), 'utf8'), /openOverlay\(settingsOverlay\(\)\)/);
    assert.match(fs.readFileSync(path.join(modsDir, 'bond-status', 'main.js'), 'utf8'), /openOverlay\(settingsOverlay\(/);
    const boardSrc = fs.readFileSync(path.join(modsDir, 'bond-board', 'main.js'), 'utf8');
    assert.match(boardSrc, /let wizardOffered = false/, 'una vez por sesión');
    assert.match(boardSrc, /needsWizard\(state\)/);
    assert.match(boardSrc, /settingsOverlay\(\{ view: "wizard", step: 1 \}\)/);
    // «Nuevo ticket» se abre siempre con la misma medida (con altura: su cuerpo hace scroll).
    assert.match(brandSrc, /export function createOverlay\(\) \{\n\s+return \{ mod: "bond-board", kind: "dialog", modal: true, width: 820, height: 0\.92/);
    for (const m of ['bond-board', 'bond-titlebar']) {
      const s = fs.readFileSync(path.join(modsDir, m, 'main.js'), 'utf8');
      assert.match(s, /openOverlay\(createOverlay\(\)\)/, `${m} abre el alta con createOverlay`);
    }
    for (const m of ['bond-board', 'bond-status', 'bond-titlebar', 'bond-agents', 'bond-tabs', 'bond-settings']) {
      assert.ok(!/view: "create"/.test(fs.readFileSync(path.join(modsDir, m, 'main.js'), 'utf8')), `${m} no abre el alta a mano`);
    }
    for (const m of ['bond-board', 'bond-status', 'bond-titlebar', 'bond-agents', 'bond-tabs']) {
      assert.ok(!fs.readFileSync(path.join(modsDir, m, 'main.js'), 'utf8').includes('id: "settings"'), `${m} ya no alterna un bloque settings`);
    }
  });

  it('the launch dialog has no token field and settings never keep the gh token (D20)', () => {
    const board = fs.readFileSync(path.join(modsDir, 'bond-board', 'main.js'), 'utf8');
    assert.ok(!/set_masked|github_pat|github_token/.test(board), 'no token field anywhere on the board');
    // P6: the board has inputs now (new ticket, search), but the launch dialog has none.
    const launch = board.slice(board.indexOf('if (this.view === "launch") {', board.indexOf('  render() {')));
    const launchView = launch.slice(0, launch.indexOf('if (this.view === "cancel")'));
    assert.ok(launchView.length > 0 && !/Input\.new|Textarea\.new/.test(launchView), 'no input in the launch dialog');
    assert.match(board, /tr\("bond-board\.launch\.no_github"\)/, 'says to connect GitHub in Settings');
    const settings = fs.readFileSync(path.join(modsDir, 'bond-settings', 'main.js'), 'utf8');
    assert.match(settings, /exec\("gh", \["auth", "token", "--hostname", "github\.com"\]\)/);
    assert.match(settings, /\["gh", "auth", "login", "--web"\]/);
    assert.match(settings, /cx\.write_to_clipboard\(text\)/, 'uses native write_to_clipboard');
    assert.ok(!/this\.[A-Za-z]+ = r\.stdout|console\.log|localStorage|setShared\([^)]*stdout/.test(settings), 'the token is not kept on the view, logged or stored');
  });

  it('wizard W-P3: constructor de providers de pi — formulario de cuatro campos, modo avanzado JSON y validación (2026-11-19)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const checkSpec = (dir: string) =>
      execFileSync(BOND_APP, ['check', dir, '--print-spec'], {
        env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' },
        encoding: 'utf8',
        stdio: 'pipe',
        timeout: 60_000,
      });
    const settings = (name: string, fixedProps: Record<string, unknown>, replacements: Array<[string, string]>) => {
      const dir = path.join(scratch, `bond-settings-${name}`);
      fs.cpSync(path.join(modsDir, 'bond-settings'), dir, {
        recursive: true,
        filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
      });
      const main = path.join(dir, 'main.js');
      let src = fs.readFileSync(main, 'utf8');
      src = src.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify(fixedProps)}; }\n`;
      for (const [find, replace] of replacements) {
        assert.ok(src.includes(find), `bond-settings ${name}: '${find}' found`);
        src = src.replace(find, replace);
      }
      fs.writeFileSync(main, src);
      return dir;
    };
    const CRED_PI = { view: 'credential', overlay: 'o1', agent: 'pi', provider: 'lan' };

    // 1. pi arranca en el constructor «modelo local / OpenAI-compatible»: los cuatro
    //    campos del plan (nombre, base URL, API key opcional, modelos) y el toggle.
    const builder = checkSpec(settings('pi-builder', CRED_PI, []));
    assert.match(builder, /check passed/);
    assert.ok(builder.includes('local model / OpenAI-compatible'), 'título del formulario');
    for (const f of ['PROVIDER NAME', 'BASE URL', 'API KEY (OPTIONAL)']) {
      assert.ok(builder.includes(f), `campo ${f}`);
    }
    // W-P5: sin campo MODELOS duplicado y sin botón de cargar (la lista sale sola).
    assert.ok(!builder.includes('MODELS (IDS'), 'sin textarea duplicado con la lista');
    assert.ok(!builder.includes('Load from the provider'), 'sin botón de cargar');
    assert.ok(builder.includes('Advanced mode: paste JSON'), 'toggle al modo avanzado');
    assert.ok(builder.includes('the network is not checked'), 'criterio 5: guardar no toca la red');

    // 2. Modo avanzado: el pegado del JSON completo de W-P2 sigue tal cual, con
    //    botón para volver al formulario.
    const advanced = checkSpec(settings('pi-advanced', CRED_PI, [['this.advanced = !this.isPi;', 'this.advanced = true; //']]));
    assert.match(advanced, /check passed/);
    assert.ok(advanced.includes('Use the form'), 'toggle de vuelta');
    assert.ok(!advanced.includes('PROVIDER NAME'), 'el formulario deja sitio al textarea');

    // 3. Los demás agentes no cambian: solo el pegado de siempre, sin constructor.
    const claude = checkSpec(settings('claude-cred', { view: 'credential', overlay: 'o1', agent: 'claude', provider: '' }, []));
    assert.match(claude, /check passed/);
    assert.ok(claude.includes('claude credential') && !claude.includes('Advanced mode'), 'sin constructor para claude');

    // 4. Guardar: pi pasa por el builder (criterio 1) y ningún JSON inválido sale del
    //    diálogo (criterio 4); el provider elegido se guarda como etiqueta.
    const src = fs.readFileSync(path.join(modsDir, 'bond-settings', 'main.js'), 'utf8');
    assert.match(src, /const built = buildPiModelsDoc\(\{[\s\S]{0,260}?if \(built\.error\)/, 'guardar usa el builder');
    assert.match(src, /const badJson = validateConfigJson\(configJson, tr\)/, 'el JSON pegado se parsea antes de guardar');
    assert.match(src, /body: \{ config_json: configJson, provider \}/);
    // W-P5: la carga se dispara al perder el foco la URL, y el diálogo tiene cuerpo con
    // scroll para que los botones (Guardar/Cancelar) queden siempre visibles.
    assert.match(src, /this\.piUrl\.on\("blur"/, 'carga automática al perder el foco la URL');
    assert.ok(src.includes('.id("bond-settings-dialog-body").flex_1().min_h(0).gap(10).pr(4).overflow_y_scrollbar()'), 'cuerpo del diálogo con scroll');
    assert.ok(src.includes('.size_full().min_h(0).p(18)'), 'la raíz se encoge al alto del overlay: los botones no se cortan');

    // 5. El paso 2 del wizard dice que pi ofrece el formulario (plan: «la entrada de pi
    //    ofrece modelo local / OpenAI-compatible»).
    assert.ok(src.includes('? tr("agents.pi_tip")'), 'pista del paso 2');
    assert.ok(JSON.parse(fs.readFileSync(path.join(repoRoot, 'defaults', 'i18n', 'en', 'bond-settings.json'), 'utf8'))['agents.pi_tip'].includes('“local model / OpenAI-compatible” form (name, URL, optional key)'), 'pista del paso 2 (texto)');
  });

  it('claude P3: «Login con Claude…» en Ajustes con su caducidad y el diálogo de setup-token (2026-11-24)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const settings = (name: string, fixedProps: Record<string, unknown>, replacements: Array<[string, string]>) => {
      const dir = path.join(scratch, `bond-settings-${name}`);
      fs.cpSync(path.join(modsDir, 'bond-settings'), dir, {
        recursive: true,
        filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
      });
      const main = path.join(dir, 'main.js');
      let src = fs.readFileSync(main, 'utf8');
      src = src.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify(fixedProps)}; }\n`;
      for (const [find, replace] of replacements) {
        assert.ok(src.includes(find), `bond-settings ${name}: '${find}' found`);
        src = src.replace(find, replace);
      }
      fs.writeFileSync(main, src);
      return execFileSync(BOND_APP, ['check', dir, '--print-spec'], {
        env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' },
        encoding: 'utf8',
        stdio: 'pipe',
        timeout: 60_000,
      });
    };
    const creds = [
      { agent: 'agy', configured: true, provider: 'oauth', email: 'a@b.c' },
      { agent: 'claude', configured: true, provider: 'setup-token', updated_at: '2026-11-24T10:00:00Z', expires_at: '2027-11-24T10:00:00Z' },
    ];
    const setup = { complete: true, setup_done: true, agents_selected: ['agy', 'claude'], agents: [{ agent: 'agy', configured: true }, { agent: 'claude', configured: true }], github: { configured: true }, image: { present: true, agents: ['agy', 'claude'] } };
    const panel = settings('claude-panel', { view: 'settings', section: 'agents' }, [['this.creds = [];', `this.creds = ${JSON.stringify(creds)};`],
      ['this.setup = null; // W-P2', `this.setup = ${JSON.stringify(setup)}; //`], ['    this.load(cx);\n    cx.timer.every(1000', '    cx.timer.every(1000']]);
    assert.match(panel, /check passed/);
    assert.ok(panel.includes('agent-cred-claude') && panel.includes('Sign in with Claude in a throwaway container'), 'login de claude');
    assert.ok(panel.includes('agy OAuth sign-in in a throwaway container'), 'agy sigue con el suyo');
    assert.ok(panel.includes('expires on 2027-11-24'), 'caducidad del token');

    const dialog = settings('claude-dialog', { view: 'agy-login', overlay: 'o1', agent: 'claude' },
      [['this.startAgyLogin(cx);\n      cx.timer', 'this.agyStatus = "waiting_code"; this.agyUrl = "https://claude.ai/oauth/authorize?x=1";\n      cx.timer']]);
    assert.match(dialog, /check passed/);
    assert.ok(dialog.includes('Sign in with Claude'), 'título');
    assert.ok(dialog.includes('claude.ai/settings/claude-code'), 'cómo revocarlo');
    assert.ok(dialog.includes('Authorize and paste the code'), 'paso del código');
    assert.ok(!dialog.includes('Google'), 'sin textos de agy');
  });

  it('codex y copilot P3: diálogos de login (dirección de vuelta de ChatGPT y código de dispositivo de GitHub) (2026-11-24)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const dialog = (name: string, agent: string, replacements: Array<[string, string]>) => {
      const dir = path.join(scratch, `bond-settings-${name}`);
      fs.cpSync(path.join(modsDir, 'bond-settings'), dir, { recursive: true, filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src) });
      const main = path.join(dir, 'main.js');
      let src = fs.readFileSync(main, 'utf8');
      src = src.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify({ view: 'agy-login', overlay: 'o1', agent })}; }\n`;
      for (const [find, replace] of replacements) {
        assert.ok(src.includes(find), `${name}: '${find}' found`);
        src = src.replace(find, replace);
      }
      fs.writeFileSync(main, src);
      return execFileSync(BOND_APP, ['check', dir, '--print-spec'], { env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' }, encoding: 'utf8', stdio: 'pipe', timeout: 60_000 });
    };
    const codex = dialog('codex-login', 'codex', [['this.startAgyLogin(cx);\n      cx.timer', 'this.agyStatus = "waiting_code"; this.agyUrl = "https://auth.openai.com/oauth/authorize?state=x";\n      cx.timer']]);
    assert.match(codex, /check passed/);
    assert.ok(codex.includes('Sign in with ChatGPT (codex)') && codex.includes('personal ones too'));
    assert.ok(codex.includes('127.0.0.1:1455') && codex.includes('"Send address"'), 'pide la dirección de vuelta');
    assert.ok(!codex.includes('login-user-code'));
    // Con la vuelta recogida por el orquestador: nada que pegar salvo que se pida.
    const auto = dialog('codex-login-auto', 'codex', [['this.startAgyLogin(cx);\n      cx.timer', 'this.agyStatus = "waiting_code"; this.agyUrl = "https://auth.openai.com/oauth/authorize?state=x"; this.agyAuto = true;\n      cx.timer']]);
    assert.match(auto, /check passed/);
    assert.ok(auto.includes('login-auto') && auto.includes('bond-app catches the return by itself'));
    assert.ok(auto.includes('login-show-paste') && !auto.includes('agy-submit'), 'pegar queda como alternativa');
    const copilot = dialog('copilot-login', 'copilot', [['this.startAgyLogin(cx);\n      cx.timer', 'this.agyStatus = "waiting_code"; this.agyUrl = "https://github.com/login/device"; this.agyUserCode = "A10B-9346"; this.agyDevice = true;\n      cx.timer']]);
    assert.match(copilot, /check passed/);
    assert.ok(copilot.includes('Sign in with Copilot') && copilot.includes('“repo” scope'), 'avisa del alcance del token');
    assert.ok(copilot.includes('login-user-code') && copilot.includes('"A10B-9346"') && copilot.includes('"Copy code"'));
    assert.ok(copilot.includes('closes by itself when done') && !copilot.includes('agy-submit'), 'nada que enviar');
  });

  it('wizard W-P4: multiselector de modelos cargado del provider y modelo de sugerencias (2026-11-19)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const checkSpec = (dir: string) =>
      execFileSync(BOND_APP, ['check', dir, '--print-spec'], {
        env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' },
        encoding: 'utf8',
        stdio: 'pipe',
        timeout: 60_000,
      });
    const settings = (name: string, replacements: Array<[string, string]>) => {
      const dir = path.join(scratch, `bond-settings-${name}`);
      fs.cpSync(path.join(modsDir, 'bond-settings'), dir, {
        recursive: true,
        filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
      });
      const main = path.join(dir, 'main.js');
      let src = fs.readFileSync(main, 'utf8');
      src = src.replace(/(import \{[^}]*?)\bprops, /, '$1') + `\nfunction props() { return ${JSON.stringify({ view: 'credential', overlay: 'o1', agent: 'pi', provider: 'lan' })}; }\n`;
      for (const [find, replace] of replacements) {
        assert.ok(src.includes(find), `bond-settings ${name}: '${find}' found`);
        src = src.replace(find, replace);
      }
      fs.writeFileSync(main, src);
      return dir;
    };
    // Lista del provider fijada y dos modelos marcados (el textarea es la fuente de
    // verdad de lo marcado; el valor entra por el TextareaState inicial).
    const LIST: [string, string] = ['this.piModelList = null; // ids loaded', 'this.piModelList = ["gpt-4o", "llama-3b:free", "qwen-flash", "otro modelo raro"]; //'];
    const CHECKED: [string, string] = ['TextareaState.new({ placeholder: tr("pi.models_placeholder") })', 'TextareaState.new({ placeholder: "x", value: "gpt-4o\\nllama-3b:free" })'];

    // 1. Criterios 1 y 2: lista con checkboxes (marcados = textarea), estado cargando, y
    //    con fallo de red aviso + entrada manual sigue operativa.
    const loaded = checkSpec(settings('wp4-loaded', [LIST, CHECKED]));
    assert.match(loaded, /check passed/);
    assert.ok(!loaded.includes('Load from the provider'), 'W-P5: sin botón, la lista se carga al perder el foco la URL');
    assert.ok(!loaded.includes('MODELS (IDS'), 'W-P5: sin campo duplicado, solo la lista');
    assert.ok(loaded.includes('pi-model-gpt-4o') && loaded.includes('pi-model-llama-3b_free') && loaded.includes('pi-model-otro_modelo_raro'), 'filas por modelo (id saneado)');
    assert.ok(loaded.includes('[x]') && loaded.includes('[ ]'), 'checkboxes: marcados y sin marcar');
    assert.ok(loaded.includes('only those go into the models.json'), 'criterio 2 a la vista');

    const loading = checkSpec(settings('wp4-loading', [['this.piListBusy = false;', 'this.piListBusy = true; //']]));
    assert.match(loading, /check passed/);
    assert.ok(loading.includes('Loading the provider'), 'estado cargando animado');

    const failed = checkSpec(settings('wp4-error', [['this.piListError = null;', 'this.piListError = "No se pudieron listar los modelos (could not reach the provider). Puedes escribirlos a mano arriba."; //']]));
    assert.match(failed, /check passed/);
    assert.ok(failed.includes('Puedes escribirlos a mano arriba'), 'criterio 1: aviso con la red');
    assert.ok(failed.includes('MODELS (IDS, ONE PER LINE)'), 'la entrada manual sigue en pantalla');

    // 2. Sugerencias: se elige solo entre los marcados; la heurística propone el gratis
    //    («llama-3b:free» gana a «gpt-4o») y «sin sugerencias» está siempre.
    assert.ok(loaded.includes('SUGGESTIONS MODEL') && loaded.includes('pi-sug-gpt-4o') && loaded.includes('pi-sug-llama-3b_free') && loaded.includes('pi-sug-none'), 'selector entre los marcados');
    assert.ok(loaded.includes('llama-3b:free · suggested'), 'criterio 3: la heurística propone el pequeño/gratis');
    assert.ok(loaded.includes('no suggestions'), 'opción «sin sugerencias» (guarda null)');
    assert.ok(loaded.includes('P2 of the image plan, pending'), 'aviso: supi aún no está en la imagen');
    assert.ok(loaded.includes('DEFAULT WORKING MODEL') && loaded.includes('pi-def-gpt-4o') && loaded.includes('pi-def-none'), 'selector de default_model');
    assert.ok(loaded.includes('gpt-4o · suggested'), 'criterio D-M1: la heurística de default propone modelo con tools');
    assert.ok(loaded.includes('no default model'), 'opción «sin modelo por defecto»');
    const nothingChecked = checkSpec(settings('wp4-nothing', [LIST]));
    assert.match(nothingChecked, /check passed/);
    assert.ok(!nothingChecked.includes('SUGGESTIONS MODEL'), 'sin marcados no hay selector de sugerencias');
    assert.ok(!nothingChecked.includes('DEFAULT WORKING MODEL'), 'sin marcados no hay selector de default_model');

    // W-P5 (regresiones del usuario): el id que se guarda lleva prefijo `provider/`
    // (así lo espera supi/pi), la elección se persiste al hacer clic —no solo al
    // Guardar— y la elección explícita manda mientras su modelo siga marcado.
    const mainSrc = fs.readFileSync(path.join(modsDir, 'bond-settings', 'main.js'), 'utf8');
    assert.match(mainSrc, /suggestions_model: cur \? this\.piFullId\(cur\) : null/, 'id de sugerencia con prefijo provider/');
    assert.match(mainSrc, /default_model: curDef \? this\.piFullId\(curDef\) : null/, 'id de default_model con prefijo provider/');
    assert.match(mainSrc, /default_model: curDef \? this\.piFullId\(curDef\) : null,\s*models/, 'models enviado en PUT /setup junto a default_model');
    assert.match(mainSrc, /if \(Array\.isArray\(s\?\.models\) && s\.models\.length > 0 && !this\.piModels\.value\(\)\.trim\(\)\)/, 'precarga de models desde GET /setup');
    assert.match(mainSrc, /setPiSuggest\(cx, id\)[\s\S]{0,500}?api\("\/setup"/, 'la elección de sugerencia se guarda al hacer clic');
    assert.match(mainSrc, /setPiDefault\(cx, id\)[\s\S]{0,500}?api\("\/setup"/, 'la elección de default se guarda al hacer clic');
    assert.match(mainSrc, /if \(checked\.includes\(this\.piSuggest\)\) return this\.piSuggest;/, 'la elección explícita no se ancla en el primero');
    assert.match(mainSrc, /if \(checked\.includes\(this\.piDefault\)\) return this\.piDefault;/, 'la elección explícita de default no se ancla en el primero');
    // W-P5: overlays altos acotados a la ventana (height: 0.92) con cuerpo que rota
    // dentro; así los botones nunca se cortan por debajo del borde.
    assert.ok(mainSrc.includes('width: 480, height: 0.92'), 'overlay de credencial con altura acotada');
    assert.match(mainSrc, /v_flex\(\)\.id\("bond-settings-dialog-body"\)\.flex_1\(\)\.min_h\(0\)[^\n]*\.overflow_y_scrollbar\(\)/, 'cuerpo con scroll cuando el overlay va acotado');

    // 3. Contrato con el orquestador: la lista va al proxy con la clave solo en el body
    //    de esa petición, y la elección viaja en PUT /setup { suggestions_model }.
    const src = fs.readFileSync(path.join(modsDir, 'bond-settings', 'main.js'), 'utf8');
    assert.match(src, /const body = \{ base_url: url \};\n\s*const key = this\.piKey\.value\(\)\.trim\(\);\n\s*if \(key\) body\.api_key = key;/, 'la key solo viaja en la petición de listado');
    assert.match(src, /await api\("\/setup\/models", \{ method: "POST", body \}\)/);
    assert.match(src, /api\("\/setup", \{ method: "PUT", body: \{ suggestions_model: cur \? this\.piFullId\(cur\) : null \} \}\)/, 'la elección viaja en PUT /setup');
    // «Renovar» sin tocar el selector no borra la elección guardada.
    assert.match(src, /this\.checkedModels\(\)\.length > 0 \|\| this\.piSuggest !== undefined/);
  });

  it('herdr-app check passes for bond-titlebar with window buttons drawn (Linux/Windows, maximized or not)', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    for (const maximized of [false, true]) {
      const dir = path.join(scratch, `bond-titlebar-${maximized}`);
      fs.cpSync(path.join(modsDir, 'bond-titlebar'), dir, {
        recursive: true,
        filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
      });
      const main = path.join(dir, 'main.js');
      const src = fs.readFileSync(main, 'utf8');
      const fake = { platform: 'linux', titlebar: 'none', buttons: true, maximized, fullscreen: false, active: true };
      const patched = src.replace(', window as win }', ' }') + `\nfunction win() { return ${JSON.stringify(fake)}; }\n`;
      // (P6) the logo images and the panel toggles render in the same check.
      assert.notStrictEqual(patched, src, 'window import found');
      fs.writeFileSync(main, patched);
      assert.match(check(dir), /check passed/, `maximized=${maximized}`);
    }
    for (const icon of ['min', 'max', 'restore', 'close']) {
      assert.ok(fs.existsSync(path.join(modsDir, 'bond-titlebar', `${icon}.svg`)), `${icon}.svg`);
    }
    const src = fs.readFileSync(path.join(modsDir, 'bond-titlebar', 'main.js'), 'utf8');
    for (const cmd of ['window.minimize', 'window.maximize', 'window.close']) assert.ok(src.includes(`"${cmd}"`), cmd);
    assert.match(src, /on_mouse_down\("left", \(_e, cx\) => cx\.stop_propagation\(\)\)/, 'buttons keep their presses');
  });

  it('the bond layout is valid JSON, has unique ids and only references existing mods', () => {
    const layout = JSON.parse(fs.readFileSync(path.join(repoRoot, 'defaults', 'layouts', 'bond.json'), 'utf8'));
    const ids: string[] = [];
    const mods: string[] = [];
    let hasTab = false;
    const walk = (n: Record<string, unknown>) => {
      ids.push(String(n.id));
      const content = n.content as Record<string, unknown> | undefined;
      if (content?.mod) mods.push(String(content.mod));
      if (content?.tab) hasTab = true;
      for (const c of (n.children as Array<Record<string, unknown>> | undefined) ?? []) walk(c);
    };
    walk(layout);
    assert.strictEqual(new Set(ids).size, ids.length, 'unique node ids');
    for (const m of mods) {
      assert.ok(SHIPPED_MODS.has(m) || fs.existsSync(path.join(modsDir, m, 'main.js')), `mod ${m} exists`);
    }
    assert.ok(mods.includes('bond-board') && mods.includes('bond-titlebar'));
    // Plan bond-app-ajustes-imagen P1: Ajustes is a modal dialog now, not a layout block.
    assert.ok(!mods.includes('bond-settings') && !ids.includes('settings'), 'Ajustes no es un bloque del layout');
    assert.ok(hasTab, 'a tab block, so peeked/kept run terminals have a place');
    assert.strictEqual(layout.preview, 'layouts/bond.svg');
    // Own title bar on top, body, status bar below (P6 criterion 4).
    assert.strictEqual(layout.titlebar, 'none');
    assert.strictEqual(layout.type, 'column');
    assert.strictEqual(layout.children.length, 3);
    const [bar, body, status] = layout.children;
    assert.deepStrictEqual(bar.content, { mod: 'bond-titlebar' });
    assert.strictEqual(bar.window_drag, true);
    assert.deepStrictEqual(status.content, { mod: 'bond-status' });
    assert.ok(status.size.px <= 30, 'a thin status bar');
    assert.strictEqual(body.type, 'row');
    // P6: bond's themes follow the system's appearance; fonts are the ones herdr-app ships.
    assert.deepStrictEqual(layout.theme, { light: 'bond-light', dark: 'bond-dark' });
    for (const name of ['bond-light', 'bond-dark']) assert.ok(fs.existsSync(path.join(repoRoot, 'defaults', 'themes', `${name}.json`)), name);
    // The «⋯» menu (was the sun): the mode goes to settings.json's appearance (live; absent =
    // the system's), the theme through app.theme («bond» puts its light/dark pair back).
    const barSrc = fs.readFileSync(path.join(modsDir, 'bond-titlebar', 'main.js'), 'utf8');
    assert.match(barSrc, /writeTextFile\(path, next, text\)/, 'writes only over the settings.json it read');
    const fn = (name: string) => /export function NAME\([^)]*\) \{[\s\S]*?\n\}/.source.replace('NAME', name);
    const load = (name: string) => new Function(`${new RegExp(fn(name)).exec(barSrc)![0].replace('export ', '')}; return ${name};`)();
    const withAppearance = load('withAppearance') as (text: string | null, mode: string) => string | null;
    assert.deepStrictEqual(JSON.parse(withAppearance('{"zoom":1,"appearance":"dark","font_size":14}', 'light')!), { zoom: 1, appearance: 'light', font_size: 14 });
    assert.deepStrictEqual(JSON.parse(withAppearance('{"zoom":1,"appearance":"dark"}', 'system')!), { zoom: 1 }, 'Sistema: no appearance');
    assert.deepStrictEqual(JSON.parse(withAppearance(null, 'dark')!), { appearance: 'dark' });
    assert.strictEqual(withAppearance('{broken', 'dark'), null, 'never rewrites a settings.json it cannot read');
    const currentMode = load('currentMode') as (c: unknown) => string;
    assert.deepStrictEqual([currentMode({ appearance: 'dark' }), currentMode({}), currentMode(null)], ['dark', 'system', 'system']);
    const activeTheme = load('activeTheme') as (list: unknown[], colors: Record<string, string>) => string | null;
    const list = [{ name: 'bond-dark', colors: { background: '#111', foreground: '#eee', accent: '#09f' } }, { name: 'win98', colors: { background: '#008080', foreground: '#000', accent: '#000080' } }];
    assert.strictEqual(activeTheme(list, { background: '#008080', foreground: '#000', accent: '#000080' }), 'win98');
    assert.strictEqual(activeTheme(list, { background: '#fff', foreground: '#000', accent: '#f00' }), null);
    assert.match(barSrc, /run\("app\.theme", \{ name: "bond-light" \}\);\s*run\("app\.theme", \{ name: "bond-dark" \}\)/, '«bond» restores both halves');
    // «Más temas» (terminalcolors.com): its Alacritty file becomes a herdr-app theme.
    const toml = ['[colors.primary]', 'foreground = "#CDD6F4"', 'background = "#1e1e2e"', '', '[colors.cursor]', 'text = "#11111b"', 'cursor = "#f5e0dc"',
      '[colors.selection]', 'text = "#cdd6f4"', 'background = "#353748"',
      '[colors.normal]', ...['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'].map((n, i) => `${n} = "#00000${i}"`),
      '[colors.bright]', ...['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'].map((n, i) => `${n} = "#11111${i}"`)].join('\n');
    const themeFromAlacritty = load('themeFromAlacritty') as (t: string) => any;
    const parsed = themeFromAlacritty(toml);
    assert.deepStrictEqual([parsed.background, parsed.foreground, parsed.selection, parsed.cursor], ['#1e1e2e', '#cdd6f4', '#353748', '#f5e0dc']);
    assert.strictEqual(parsed.ansi.length, 16);
    assert.deepStrictEqual([parsed.ansi[0], parsed.ansi[8], parsed.ansi[15]], ['#000000', '#111110', '#111117']);
    assert.strictEqual(themeFromAlacritty('[colors.primary]\nbackground = "#000000"'), null, 'missing colors: no theme');
    const themeSlugFromUrl = load('themeSlugFromUrl') as (u: string) => string | null;
    assert.strictEqual(themeSlugFromUrl('https://terminalcolors.com/themes/catppuccin/mocha/'), 'catppuccin-mocha');
    assert.strictEqual(themeSlugFromUrl('https://terminalcolors.com/themes/tokyo-night/default'), 'tokyo-night-default');
    for (const bad of ['https://evil.com/themes/a/b/', 'https://terminalcolors.com/themes/../x/', 'http://terminalcolors.com/themes/a/b/', 'catppuccin']) assert.strictEqual(themeSlugFromUrl(bad), null, bad);
    const isLightTheme = load('isLightTheme') as (t: unknown) => boolean;
    assert.deepStrictEqual([isLightTheme({ background: '#eff1f5' }), isLightTheme({ background: '#1e1e2e' })], [true, false]);
    assert.match(barSrc, /`\$\{TERMINALCOLORS\}\/downloads\/alacritty\/\$\{slug\}\.toml`/);
    // The board and the session get the room (Ajustes is a modal dialog, plan bond-app-ajustes-imagen P1).
    const find = (n: Record<string, unknown>, id: string): Record<string, unknown> | null => {
      if (n.id === id) return n;
      for (const c of (n.children as Array<Record<string, unknown>> | undefined) ?? []) {
        const f = find(c, id);
        if (f) return f;
      }
      return null;
    };
    assert.strictEqual(find(layout, 'settings'), null);
    assert.deepStrictEqual(find(layout, 'agents')?.content, { mod: 'bond-agents' });
    assert.deepStrictEqual((find(layout, 'board')?.size as { weight: number }).weight, 3);
    // El bloque board admite encogerse hasta 38 px para la barra de sesión (P1).
    assert.ok(Number(find(layout, 'board')?.min) >= 38, 'board min keeps the session bar usable without crushing');
    assert.deepStrictEqual((find(layout, 'main')?.size as { weight: number }).weight, 3);
    assert.strictEqual(find(layout, 'console')?.hidden, true, 'console starts collapsed/hidden in kanban mode');
    // P7: board and console split is resizable without fixed px blocking dragging
    const work = find(layout, 'work') as { resizable?: boolean; divider?: unknown };
    assert.strictEqual(work.resizable, true, 'work column is resizable');
    assert.ok(work.divider, 'work column has divider');
    const bodyNode = find(layout, 'body') as { resizable?: boolean; divider?: unknown };
    assert.strictEqual(bodyNode.resizable, true, 'body row is resizable');
    assert.ok(bodyNode.divider, 'body row has divider');
    const titlebar = fs.readFileSync(path.join(modsDir, 'bond-titlebar', 'main.js'), 'utf8');
    assert.ok(titlebar.includes('"agents")'), 'the title bar toggles agents');
    assert.match(titlebar, /openOverlay\(settingsOverlay\(\)\)/, 'and opens the Ajustes dialog');
    assert.match(titlebar, /run\("layout\.toggle", \{ id: node \}\)/);
    assert.ok(fs.existsSync(path.join(repoRoot, 'defaults', 'layouts', 'bond.svg')));
  });

  it('api.js, config.js and brand.js are the same in every bond-* mod (mods cannot share a folder)', () => {
    for (const [f, mods] of [
      ['api.js', ['bond-agents', 'bond-board', 'bond-settings', 'bond-status']],
      ['config.js', ['bond-agents', 'bond-board', 'bond-settings', 'bond-status']],
      ['brand.js', ['bond-agents', 'bond-board', 'bond-settings', 'bond-status', 'bond-tabs', 'bond-titlebar']],
    ] as const) {
      const a = fs.readFileSync(path.join(modsDir, mods[0], f), 'utf8');
      for (const m of mods.slice(1)) {
        assert.strictEqual(fs.readFileSync(path.join(modsDir, m, f), 'utf8'), a, `${f} differs between ${mods[0]} and ${m}`);
      }
    }
  });

  it('the mods read the token from its file and never carry one; only loopback API', () => {
    const cfg = fs.readFileSync(path.join(modsDir, 'bond-board', 'config.js'), 'utf8');
    assert.match(cfg, /api: "http:\/\/127\.0\.0\.1:6969\/api\/v1"/);
    assert.match(cfg, /tokenFile: null/);
    for (const m of ['bond-board', 'bond-settings', 'bond-status']) {
      for (const f of fs.readdirSync(path.join(modsDir, m)).filter((x) => x.endsWith('.js') && x !== 'gpui-kit.d.ts')) {
        const src = fs.readFileSync(path.join(modsDir, m, f), 'utf8');
        assert.ok(!/[a-f0-9]{64}/.test(src), `${m}/${f}: no hex token literal`);
      }
    }
    const apiSrc = fs.readFileSync(path.join(modsDir, 'bond-board', 'api.js'), 'utf8');
    assert.match(apiSrc, /readTextFile\(path\)/);
    assert.match(apiSrc, /Authorization: `Bearer \$\{auth\}`/);
  });

  it('bond-tabs console header has no window buttons, hides main without killing run terminal, and guards run tabs', () => {
    const layout = JSON.parse(fs.readFileSync(path.join(repoRoot, 'defaults', 'layouts', 'bond.json'), 'utf8'));
    const find = (n: Record<string, unknown>, id: string): Record<string, unknown> | null => {
      if (n.id === id) return n;
      for (const c of (n.children as Array<Record<string, unknown>> | undefined) ?? []) {
        const f = find(c, id);
        if (f) return f;
      }
      return null;
    };
    const tabsBlock = find(layout, 'tabs');
    assert.deepStrictEqual(tabsBlock?.content, { mod: 'bond-tabs' }, 'bond.json tabs block uses bond-tabs');

    const tabsSrc = fs.readFileSync(path.join(modsDir, 'bond-tabs', 'main.js'), 'utf8');
    // 1. Console area must not show window buttons (only bond-titlebar has them)
    assert.strictEqual(tabsSrc.includes('window.close'), false, 'bond-tabs must never call window.close');
    assert.strictEqual(tabsSrc.includes('window.minimize'), false, 'bond-tabs must never call window.minimize');
    assert.strictEqual(tabsSrc.includes('window.maximize'), false, 'bond-tabs must never call window.maximize');
    assert.strictEqual(tabsSrc.includes('close-window'), false, 'no window close button in bond-tabs');

    // 2. Closes/hides only the console view ('main' block) without killing terminal
    assert.match(tabsSrc, /layout\.(hide|show)/, 'toggles console block using layout.hide / layout.show');
    assert.strictEqual(tabsSrc.includes('pane.close'), false, 'bond-tabs must never call pane.close');

    // 3. Run space tabs are non-closable (no close-${c.id} rendered for run space)
    assert.match(tabsSrc, /isRunSpace/, 'detects run spaces');
    assert.match(tabsSrc, /!isRun/, 'protects run tabs from closing');
  });

  it('H-1, M-1, M-5: «Terminado» has confirmation dialog, notify uses object, and no broken (_e, cx) wiring', () => {
    const boardSrc = fs.readFileSync(path.join(modsDir, 'bond-board', 'main.js'), 'utf8');

    // H-1: must not pass (_e, cx) => this.finishCard(card, cx) which left cx undefined
    assert.strictEqual(boardSrc.includes('(_e, cx) => this.finishCard'), false, 'no broken (_e, cx) wiring for finishCard');

    // M-5: Terminado opens confirmation dialog like other actions
    assert.match(boardSrc, /openFinish\(card\)/, 'uses openFinish dialog for confirmation');
    assert.match(boardSrc, /this\.view === "finish"/, 'renders finish dialog view');
    assert.match(boardSrc, /tr\("bond-board\.finish\.title", \{ title: p\.title \?\? "" \}\)/, 'dialog has confirmation title');

    // M-1: notify must pass object with title, body, level
    assert.strictEqual(boardSrc.includes('notify("Run marcado como terminado")'), false, 'notify string literal is gone');
    assert.match(boardSrc, /notify\(\{\s*title:\s*tr\("bond-board\.toast\.finished"\),\s*body:\s*[^,]+,\s*level:\s*"success"\s*\}\)/, 'notify receives {title, body, level}');
  });

  it('P2: menu de tarjeta accesible (⋯) en cada tarjeta y borrado de tickets', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const checkSpec = (dir: string) =>
      execFileSync(BOND_APP, ['check', dir, '--print-spec'], {
        env: { ...process.env, HERDR_APP_HOME: path.join(scratch, 'home'), BOND_LANGUAGE: 'en' },
        encoding: 'utf8',
        stdio: 'pipe',
        timeout: 60_000,
      });
    const dir = path.join(scratch, 'bond-board-card-menu-btn');
    fs.cpSync(path.join(modsDir, 'bond-board'), dir, {
      recursive: true,
      filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
    });
    const main = path.join(dir, 'main.js');
    let src = fs.readFileSync(main, 'utf8');
    src = src.replace('this.tickets = [];', `this.tickets = ${JSON.stringify(tickets)};`);
    src = src.replace('this.runs = [];', `this.runs = ${JSON.stringify(runs)};`);
    src = src.replace('this.loaded = false;', 'this.loaded = true;');
    src = src.replace('    this.refresh(cx);\n    cx.timer', '    cx.timer');
    src = src.replace('    this.checkSetup(cx);\n', '');
    fs.writeFileSync(main, src);
    const spec = checkSpec(dir);
    assert.match(spec, /check passed/);
    assert.ok(spec.includes('card-menu-btn-t-ready'), 'boton de menu en t-ready');
    assert.ok(spec.includes('card-menu-btn-t-run'), 'boton de menu en t-run');
    assert.ok(spec.includes('card-menu-btn-t-fail'), 'boton de menu en t-fail (ERROR)');
    assert.ok(spec.includes('⋯'), 'simbolo ⋯ visible en cada tarjeta');

    const boardSrc = fs.readFileSync(path.join(modsDir, 'bond-board', 'main.js'), 'utf8');
    assert.match(boardSrc, /card-menu-btn-\$\{card\.id\}/, 'id card-menu-btn-<id>');
    assert.match(boardSrc, /on_click\(\(_e, cx\) => \{\s*cx\.stop_propagation\(\);\s*this\.openCardMenu\(card\);/, 'stop_propagation y openCardMenu');
    assert.match(boardSrc, /on_mouse_down\("right", \(_e, cx\) => \{\s*cx\.stop_propagation\(\);\s*this\.openCardMenu\(card\);/, 'clic derecho preservado');
  });
});

describe('bond-agents: sin reescribir el layout ni terminal.peek (C4; E2 sustituye C1, C3, C5 y C6)', () => {
  const agentsMainSrc = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
  it('C4: nunca terminal.peek; Sincronizar = keep en pestaña + pane.focus', () => {
    assert.strictEqual(agentsMainSrc.includes('terminal.peek'), false);
    assert.match(agentsMainSrc, /run\("terminal\.keep",\s*\{\s*terminal:\s*addr,\s*place:\s*"tab"\s*\}\)/);
    assert.match(agentsMainSrc, /run\("pane\.focus",\s*\{\s*terminal:\s*addr\s*\}\)/);
  });
  it('E2: el mod no escribe el layout (sin bond-runterm, writeTextFile ni appHome)', () => {
    for (const banned of ['writeTextFile', 'appHome', 'bond-runterm', 'applyPanelLayout', 'planViewActions']) {
      assert.ok(!agentsMainSrc.includes(banned), `sin ${banned}`);
    }
  });
});

describe('bond-agents solo agentes y purga de espejados (plan bond-app-agentes-modos-view P2)', () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let agentsModel: any;
  const agentsMainSrc = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
  let scratchDir = '';

  before(async () => {
    agentsModel = await import(path.join(modsDir, 'bond-agents', 'model.js'));
    scratchDir = fs.mkdtempSync(path.join(os.tmpdir(), 'bond-agents-p2-'));
  });
  after(() => {
    if (scratchDir) fs.rmSync(scratchDir, { recursive: true, force: true });
  });

  const run = { id: 'r1', ticket_id: 't1', state: 'running', hc_machine: 'bond-run-r1', hc_terminal: 'bond-run-r1/t1' };
  const terms = [
    { address: 'bond-run-r1/t1', name: 't1', agent: 'bond', state: 'live', exit_code: null },
    { address: 'bond-run-r1/t2', name: 't2', agent: 'npm', state: 'live', exit_code: null, where: '/workspace/repo' },
    { address: 'bond-run-r1/t3', name: 'dev-agy-1', agent: 'antigravity', state: 'live', exit_code: null, where: '/workspace/repo' },
  ];

  it('C7: clasifica programas: agentes de código sí, dev-servers y shells no', () => {
    for (const p of ['bond', 'pi', 'antigravity', 'agy', 'claude', 'claude-code', 'codex', 'copilot', 'github-copilot', 'opencode', 'gemini', 'gemini-cli', 'dev-agy-1', '/usr/bin/claude']) {
      assert.strictEqual(agentsModel.isCodingAgentProgram(p), true, `${p} es agente`);
    }
    for (const p of ['npm', 'node', 'zsh', 'bash', 'sh', 'npx', 'pnpm', 'python3', 'npm-run-claude', '', null, undefined, 't2']) {
      assert.strictEqual(agentsModel.isCodingAgentProgram(p), false, `${p} no es agente`);
    }
  });

  it('C7: la terminal del orquestador (/t1, bond) es agente; npm no; los delegados reales sí', () => {
    assert.strictEqual(agentsModel.isAgentTerminal(terms[0]), true);
    assert.strictEqual(agentsModel.isAgentTerminal({ address: 'bond-run-r1/t1', agent: 'zsh' }), true, '/t1 siempre');
    assert.strictEqual(agentsModel.isAgentTerminal(terms[1]), false);
    assert.strictEqual(agentsModel.isAgentTerminal(terms[2]), true);
    assert.strictEqual(agentsModel.isAgentTerminal({ address: 'm/t4', name: 'dev-server' }), false, 'sin programa conocido');
    assert.strictEqual(agentsModel.isAgentTerminal({ address: 'm/t5', program: { key: 'claude' } }), true, 'program.key de herdr');
  });

  it('C7: el panel no lista ni cuenta la terminal npm; sí bond y antigravity', () => {
    const sections = agentsModel.buildAgentsSections([run], [{ id: 't1', title: 'T' }], 'r1', {}, null, { r1: terms });
    const panes = sections[0].rows.map((r: { pane: string }) => r.pane);
    assert.deepStrictEqual(panes, ['bond-run-r1/t1', 'bond-run-r1/t3']);
    assert.strictEqual(sections[0].rows.length, 2, '«2 activos», npm fuera');
    assert.ok(!sections[0].rows.some((r: { agentName: string }) => r.agentName === 'npm'));
  });

  it('C7: filas de team-status con programa no-agente (hub) fuera; sin programa o líder se quedan', () => {
    const rows = [
      { repo: 'orquestador', path: '/workspace/hub', agent: { name: 'hub leader', kind: 'bond', pane: 'bond-run-r1/t1' } },
      { repo: 'web', agent: { name: 't2', kind: 'npm', pane: 'bond-run-r1/t2' } },
      { repo: 'api', agent: { name: 'api', kind: 'pi', pane: 'bond-run-r1/t3' } },
      { repo: 'x', agent: { name: 'pi', pane: 'w1:p1' } },
    ];
    const sections = agentsModel.buildAgentsSections([run], [], 'r1', { r1: rows }, null, {});
    assert.deepStrictEqual(sections[0].rows.map((r: { repo: string }) => r.repo), ['orquestador', 'api', 'x']);
  });

  it('run de hub: gru es el líder aunque la shell de bond-init sea /t1; tiene pestaña y bond-init se cierra', () => {
    const M = 'bond-run-h1';
    const hub = [
      { address: `${M}/t1`, name: 't1', agent: 'sh' },
      { address: `${M}/t2`, name: 'gru', agent: 'pi' },
      { address: `${M}/t3`, name: 'kevin', agent: 'claude-code' },
    ];
    assert.deepStrictEqual(agentsModel.runAgentAddrs(hub), [`${M}/t2`, `${M}/t3`], 'la shell sale; gru primero');
    // gru metido en la pestaña de bond-init junto a la shell: ya no es «sobrante», se le da pestaña.
    const paneList = [{ tab: 'init', terminal: `${M}/t1` }, { tab: 'init', terminal: `${M}/t2` }];
    const plan = agentsModel.planTabs({ machine: M, agentAddrs: agentsModel.runAgentAddrs(hub), paneList, canKeep: true });
    assert.ok(!plan.park.includes(`${M}/t2`), 'gru no se esconde');
    const space = { machine: M, tabs: [{ id: 'init', name: 'bond-init' }, { id: 'g', name: 'gru' }] };
    assert.strictEqual(agentsModel.initTabToClose(space, [{ tab: 'init', terminal: `${M}/t1` }, { tab: 'g', terminal: `${M}/t2` }], M, [`${M}/t2`], `${M}/t2`), 'init');
    // Run de un repo: /t1 sigue siendo el líder (aunque hc lo vea como shell al arrancar).
    const single = [{ address: 'bond-run-s1/t1', name: 't1', agent: 'sh' }, { address: 'bond-run-s1/t2', name: 'agent-2', agent: 'pi' }];
    assert.deepStrictEqual(agentsModel.runAgentAddrs(single), ['bond-run-s1/t1', 'bond-run-s1/t2']);
  });

  it('E3 (sustituye C8): main.js reconcilia deseado-contra-real con planTabs, sin autoMirror', () => {
    assert.ok(!agentsMainSrc.includes('autoMirror'), 'sin memoria propia de espejados');
    assert.ok(!agentsMainSrc.includes('bond.agents.mirrored'));
    assert.match(agentsMainSrc, /const canKeep = Boolean\(space\?\.active\);/, 'solo keep con el espacio del run a la vista');
    assert.match(agentsMainSrc, /planTabs\(\{ machine, agentAddrs, paneList, hidden, canKeep \}\)/);
    assert.match(agentsMainSrc, /planPanels\(\{ machine, agentAddrs, paneList, hidden, canKeep \}\)/);
    assert.match(agentsMainSrc, /initTabToClose\(space, panes\(\) \?\? \[\], machine, agentAddrs, agentAddrs\[0\] \?\? null\)/, 'cierra la pestaña bond-init si no tiene agentes');
    assert.match(agentsMainSrc, /this\.syncHidden\(machine,/, 'olvida ocultos muertos');
  });

  it('C7: el panel renderizado no muestra la fila npm y cuenta «2 activos»', { skip: !hasHerdrApp() && 'herdr-app not installed' }, () => {
    const dir = path.join(scratchDir, 'bond-agents-npm');
    fs.cpSync(path.join(modsDir, 'bond-agents'), dir, {
      recursive: true,
      filter: (src) => !/gpui-kit\.d\.ts$|jsconfig\.json$/.test(src),
    });
    const main = path.join(dir, 'main.js');
    let src = fs.readFileSync(main, 'utf8');
    const repl: Array<[string, string]> = [
      ['this.runs = [];', `this.runs = ${JSON.stringify([run])};`],
      ['this.tickets = [];', `this.tickets = ${JSON.stringify([{ id: 't1', title: 'Ticket P2' }])};`],
      ['this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;', 'this.selectedRunId = "r1";'],
      ['this.terminalsByRun = {};', `this.terminalsByRun = ${JSON.stringify({ r1: terms })};`],
      ['    this.refresh(cx);\n    cx.timer', '    cx.timer'],
    ];
    for (const [find, replace] of repl) {
      assert.ok(src.includes(find), `'${find}' found`);
      src = src.replace(find, replace);
    }
    fs.writeFileSync(main, src);
    const spec = execFileSync(BOND_APP, ['check', dir, '--print-spec'], {
      env: { ...process.env, HERDR_APP_HOME: path.join(scratchDir, 'home'), BOND_LANGUAGE: 'en' },
      encoding: 'utf8',
      stdio: 'pipe',
      timeout: 60_000,
    });
    assert.match(spec, /check passed/);
    assert.ok(spec.includes('text "2 active"'), '2 activos');
    assert.ok(spec.includes('antigravity'), 'delegado antigravity listado');
    assert.ok(spec.includes('icons/antigravity.svg'), 'la fila del delegado lleva el icono de su agente');
    assert.ok(!/agent-row-npm/.test(spec), 'sin fila npm');
  });
});

describe('bond-agents: espacio por run, PESTAÑAS deseado-contra-real y ocultar (plan bond-app-pestanas-paneles P1)', () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let m: any;
  before(async () => {
    m = await import(path.join(modsDir, 'bond-agents', 'model.js'));
  });
  const M = 'bond-run-r1';

  it('machineOf / runMachine / orderLeaderFirst', () => {
    assert.strictEqual(m.machineOf('bond-run-r1/t3'), 'bond-run-r1');
    assert.strictEqual(m.machineOf('t3'), null);
    assert.strictEqual(m.runMachine({ hc_machine: 'x' }), 'x');
    assert.strictEqual(m.runMachine({ hc_terminal: 'y/t1' }), 'y');
    assert.deepStrictEqual(m.orderLeaderFirst([`${M}/t10`, `${M}/t2`, `${M}/t1`, `${M}/t2`]), [`${M}/t1`, `${M}/t2`, `${M}/t10`]);
  });

  const P = (tab: string, ...ts: string[]) => ts.map((n) => ({ tab, terminal: n.includes('/') ? n : `${M}/${n}` }));
  const A = (...ts: string[]) => ts.map((n) => `${M}/${n}`);
  const cases: Array<[string, Record<string, unknown>, { keep: string[]; park: string[] }]> = [
    ['espacio a la vista y nada abierto: orquestador primero y luego delegados',
      { agentAddrs: A('t3', 't1'), paneList: [], canKeep: true },
      { keep: A('t1', 't3'), park: [] }],
    ['ya abiertos, cada uno en su pestaña: idempotente',
      { agentAddrs: A('t1', 't3'), paneList: [...P('a', 't1'), ...P('b', 't3')], canKeep: true },
      { keep: [], park: [] }],
    ['vuelta de PANELES (rejilla en una pestaña): aparca los que comparten pestaña con el orquestador; el siguiente pase les da pestaña',
      { agentAddrs: A('t1', 't2', 't3'), paneList: P('g', 't1', 't3', 't2'), canKeep: true },
      { keep: [], park: A('t2', 't3') }],
    ['tras aparcar la rejilla: solo falta dar pestaña a los delegados',
      { agentAddrs: A('t1', 't2', 't3'), paneList: P('g', 't1'), canKeep: true },
      { keep: A('t2', 't3'), park: [] }],
    ['pestaña perdida o aparcada fuera del panel: se repone',
      { agentAddrs: A('t1', 't2'), paneList: P('a', 't1'), canKeep: true },
      { keep: A('t2'), park: [] }],
    ['oculto: no se repone y, si tiene pane, se aparca',
      { agentAddrs: A('t1', 't2', 't3'), paneList: [...P('a', 't1'), ...P('c', 't3')], hidden: A('t2', 't3'), canKeep: true },
      { keep: [], park: A('t3') }],
    ['otro espacio a la vista: no se intenta keep (fallaría en otra máquina)',
      { agentAddrs: A('t1'), paneList: [], canKeep: false },
      { keep: [], park: [] }],
    ['nunca toca otras máquinas ni shells que no son agente',
      { agentAddrs: [...A('t1'), 'bond-run-r9/t2'], paneList: [...P('a', 't1', 't4'), ...P('x', 'bond-run-r9/t2')], hidden: ['bond-run-r9/t2'], canKeep: true },
      { keep: [], park: [] }],
  ];
  for (const [name, input, want] of cases) {
    it(`planTabs: ${name}`, () => {
      assert.deepStrictEqual(m.planTabs({ machine: M, ...input }), want);
    });
  }

  const pcases: Array<[string, Record<string, unknown>, { park: string[]; build: string[]; baseShown: boolean }]> = [
    ['de PESTAÑAS a PANELES: aparca las pestañas de los delegados; el orquestador (base) nunca',
      { agentAddrs: A('t1', 't2', 't3'), paneList: [...P('a', 't1'), ...P('b', 't2'), ...P('c', 't3')], canKeep: true },
      { park: A('t2', 't3'), build: [], baseShown: false }],
    ['con la base sola en su pestaña: construye alrededor de ella',
      { agentAddrs: A('t1', 't2', 't3'), paneList: P('a', 't1'), canKeep: true },
      { park: [], build: A('t1', 't2', 't3'), baseShown: true }],
    ['sin ninguno a la vista: construye desde cero, orquestador primero',
      { agentAddrs: A('t3', 't1', 't2'), paneList: [], canKeep: true },
      { park: [], build: A('t1', 't2', 't3'), baseShown: false }],
    ['rejilla ya correcta: idempotente',
      { agentAddrs: A('t1', 't2'), paneList: P('g', 't1', 't2'), canKeep: true },
      { park: [], build: [], baseShown: false }],
    ['máximo 4: el quinto no entra ni se toca su pestaña',
      { agentAddrs: A('t1', 't2', 't3', 't4', 't5'), paneList: [...P('g', 't1', 't2', 't3', 't4'), ...P('e', 't5')], canKeep: true },
      { park: [], build: [], baseShown: false }],
    ['delegado nuevo: aparca los demás de la rejilla y luego la rehace alrededor de la base',
      { agentAddrs: A('t1', 't2', 't3'), paneList: P('g', 't1', 't2'), canKeep: true },
      { park: A('t2'), build: [], baseShown: false }],
    ['delegado muerto: su pane ya no cuenta y la rejilla de los vivos sigue igual',
      { agentAddrs: A('t1'), paneList: P('g', 't1', 'bond-run-r1/t2'), canKeep: true },
      { park: [], build: [], baseShown: false }],
    ['oculto: sale de la rejilla y el resto se queda',
      { agentAddrs: A('t1', 't2'), paneList: P('g', 't1', 't2'), hidden: A('t2'), canKeep: true },
      { park: A('t2'), build: [], baseShown: false }],
    ['otro espacio a la vista: no se toca la rejilla, solo se aparcan ocultos',
      { agentAddrs: A('t1', 't2'), paneList: [...P('a', 't1'), ...P('b', 't2')], hidden: A('t2'), canKeep: false },
      { park: A('t2'), build: [], baseShown: false }],
  ];
  for (const [name, input, want] of pcases) {
    it(`planPanels: ${name}`, () => {
      assert.deepStrictEqual(m.planPanels({ machine: M, ...input }), want);
    });
  }

  it('PESTAÑAS -> PANELES -> PESTAÑAS converge y el orquestador nunca se queda sin pane (el espacio no se vacía)', () => {
    // A tiny herdr-app: park removes the pane; keep tab adds a tab; right/down join the base's tab.
    const sim = (mode: 'tabs' | 'panels', start: Array<{ tab: string; terminal: string }>) => {
      let panes = [...start];
      let n = 0;
      const agentAddrs = A('t1', 't2', 't3');
      for (let pass = 0; pass < 4; pass++) {
        if (mode === 'tabs') {
          const plan = m.planTabs({ machine: M, agentAddrs, paneList: panes, canKeep: true });
          panes = panes.filter((p) => !plan.park.includes(p.terminal));
          for (const a of plan.keep) panes.push({ tab: `n${n++}`, terminal: a });
        } else {
          const plan = m.planPanels({ machine: M, agentAddrs, paneList: panes, canKeep: true });
          panes = panes.filter((p) => !plan.park.includes(p.terminal));
          let tab = panes.find((p) => p.terminal === plan.build[0])?.tab ?? '';
          for (const [cmd, args] of m.panelBuildSteps(plan.build, plan.baseShown)) {
            if (cmd !== 'terminal.keep') continue;
            if (args.place === 'tab') tab = `n${n++}`;
            panes.push({ tab, terminal: args.terminal });
          }
        }
        if (start.length || pass > 0) assert.ok(panes.some((p) => p.terminal === `${M}/t1`), `pase ${pass} (${mode}): t1 con pane`);
      }
      return panes;
    };
    const tabs1 = sim('tabs', []);
    assert.strictEqual(new Set(tabs1.map((p) => p.tab)).size, 3, 'PESTAÑAS: una pestaña por agente');
    const grid = sim('panels', tabs1);
    assert.strictEqual(new Set(grid.map((p) => p.tab)).size, 1, 'PANELES: una pestaña');
    assert.deepStrictEqual(grid.map((p) => p.terminal).sort(), A('t1', 't2', 't3'));
    const tabs2 = sim('tabs', grid);
    assert.strictEqual(new Set(tabs2.map((p) => p.tab)).size, 3, 'de vuelta: una pestaña por agente, orquestador incluido');
    assert.deepStrictEqual(tabs2.map((p) => p.terminal).sort(), A('t1', 't2', 't3'));
  });

  it('panelBuildSteps: rejilla 2x2 (tab, right, down, down) y foco final en el orquestador', () => {
    const steps = m.panelBuildSteps(A('t1', 't2', 't3', 't4'));
    const keeps = steps.filter(([c]: [string]) => c === 'terminal.keep').map(([, a]: [string, { terminal: string; place: string }]) => `${a.terminal.split('/')[1]}:${a.place}`);
    assert.deepStrictEqual(keeps, ['t1:tab', 't2:right', 't3:down', 't4:down']);
    assert.deepStrictEqual(steps[steps.length - 1], ['pane.focus', { terminal: `${M}/t1` }]);
    assert.deepStrictEqual(m.panelBuildSteps([]), []);
    const around = m.panelBuildSteps(A('t1', 't2'), true);
    assert.ok(!around.some(([c, a]: [string, { place?: string }]) => c === 'terminal.keep' && a.place === 'tab'), 'con la base a la vista no se le da otra pestaña');
  });

  it('modo por run: alternar uno no cambia el de otro', () => {
    const src = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
    assert.match(src, /const modes = \{ \.\.\.this\.panelModes\(\) \};/);
  });

  it('planTabs sin máquina no hace nada', () => {
    assert.deepStrictEqual(m.planTabs({ machine: null, agentAddrs: ['a/t1'], canKeep: true }), { keep: [], park: [] });
  });

  it('pruneHidden olvida solo los muertos de esa máquina; readHidden ignora basura', () => {
    assert.deepStrictEqual(m.pruneHidden([`${M}/t2`, `${M}/t5`, 'otra/t2'], M, [`${M}/t1`, `${M}/t2`]), [`${M}/t2`, 'otra/t2']);
    assert.deepStrictEqual([...m.readHidden({ a: 1 })], []);
    assert.deepStrictEqual([...m.readHidden(['x/t1', 3, ''])], ['x/t1']);
  });

  it('initTabToClose: cierra bond-init solo cuando el orquestador ya tiene otra pestaña en ese espacio', () => {
    const space = { machine: M, tabs: [{ id: 'tbI', name: m.INIT_TAB }, { id: 'tbA', name: 'agent' }] };
    assert.strictEqual(m.initTabToClose(space, [{ tab: 'tbI', terminal: `${M}/t3` }], M), null, 'aún no hay orquestador');
    assert.strictEqual(m.initTabToClose(space, [{ tab: 'tbI', terminal: `${M}/t3` }, { tab: 'tbA', terminal: `${M}/t1` }], M), 'tbI');
    assert.strictEqual(m.initTabToClose({ machine: M, tabs: [{ id: 'tbA', name: 'agent' }] }, [{ tab: 'tbA', terminal: `${M}/t1` }], M), null, 'sin bond-init');
    assert.strictEqual(m.initTabToClose({ ...space, machine: 'otra' }, [{ tab: 'tbA', terminal: `${M}/t1` }], M), null, 'otro espacio');
    assert.strictEqual(m.initTabToClose(space, [{ tab: 'tbI', terminal: `${M}/t5` }, { tab: 'tbA', terminal: `${M}/t1` }], M, [`${M}/t1`, `${M}/t5`]), null, 'nunca cierra una pestaña con un agente dentro');
  });

  it('runSpaceOf / strayInitSpaces: con dos espacios en la máquina (bond-init abierto pronto y el de gru), manda el de gru y el otro sobra', () => {
    const init = { id: 'spI', machine: M, active: true, tabs: [{ id: 'tbI', name: m.INIT_TAB }] };
    const hub = { id: 'spH', machine: M, active: false, tabs: [{ id: 'tbG', name: '1' }] };
    const other = { id: 'spO', machine: 'otra', active: false, tabs: [{ id: 'tbO', name: m.INIT_TAB }] };
    const panes = [{ tab: 'tbI', terminal: `${M}/t1` }, { tab: 'tbG', terminal: `${M}/t2` }];
    const agents = [`${M}/t2`];
    assert.strictEqual(m.runSpaceOf([init, hub, other], panes, M, agents), hub, 'el que enseña a gru');
    assert.strictEqual(m.runSpaceOf([init, hub], panes, M, []), init, 'sin agentes: el que se ve');
    assert.strictEqual(m.runSpaceOf([init], panes, M, agents), init, 'uno solo');
    assert.strictEqual(m.runSpaceOf([other], panes, M, agents), null);
    assert.deepStrictEqual(m.strayInitSpaces([init, hub, other], panes, M, hub, agents), ['spI']);
    assert.deepStrictEqual(m.strayInitSpaces([init, hub], [{ tab: 'tbI', terminal: `${M}/t1` }], M, hub, agents), [], 'gru aún sin panel: nada sobra');
    const busy = { ...init, tabs: [{ id: 'tbI', name: m.INIT_TAB }, { id: 'tbX', name: 'mía' }] };
    assert.deepStrictEqual(m.strayInitSpaces([busy, hub], panes, M, hub, agents), [], 'un espacio con otra pestaña no se cierra');
  });

  it('bond-board abre el espacio del run vivo (space.new con su máquina y bond-init), sin terminal.show encima de otra pestaña', () => {
    const board = fs.readFileSync(path.join(modsDir, 'bond-board', 'main.js'), 'utf8');
    assert.match(board, /run\("space\.new", \{ machine: card\.run\.hc_machine, name: card\.title \|\| card\.id, tab: "bond-init", argv: INIT_ARGV \}\)/);
    assert.match(fs.readFileSync(path.join(modsDir, 'bond-agents', 'model.js'), 'utf8'), /export const INIT_TAB = "bond-init"/);
  });

  it('bond-tabs: la × de una pestaña de run oculta (terminal.park) y nunca cierra (tab.close mataría al agente)', () => {
    const tabs = fs.readFileSync(path.join(modsDir, 'bond-tabs', 'main.js'), 'utf8');
    assert.match(tabs, /const HIDDEN_KEY = "bond\.agents\.hidden"/);
    assert.match(tabs, /\.when\(c\.active && isRun, \(el\) =>[\s\S]*?hideTab\(c\.id\)/);
    assert.match(tabs, /run\("terminal\.park", \{ terminal: a \}\)/);
    const agentsSrc = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
    assert.match(agentsSrc, /hideAgent\(row\)/, 'Ocultar en la fila');
    assert.match(agentsSrc, /this\.showRunSpace\(machineOf\(addr\)/, 'Sincronizar muestra el espacio del run antes del keep');
  });
});

describe('bond-pane: cabecera de panel como la de herdr-app, ocultar en vez de cerrar agentes de run', () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let pm: any;
  before(async () => {
    pm = await import(path.join(modsDir, 'bond-pane', 'model.js'));
  });
  it('isRunAgent: agentes en otra máquina y el orquestador; no shells ni terminales locales', () => {
    assert.strictEqual(pm.isRunAgent('bond-run-r1/t3', { agent: true }), true);
    assert.strictEqual(pm.isRunAgent('bond-run-r1/t1', null), true, 'el orquestador siempre');
    assert.strictEqual(pm.isRunAgent('bond-run-r1/t4', { shell: true }), false, 'shell del run: se cierra');
    assert.strictEqual(pm.isRunAgent('t3', { agent: true }), false, 'agente local: herdr-app normal');
  });
  it('paneTitle: «kevin · agy», «gru · pi»; sin repetir ni enseñar tN ni agent', () => {
    assert.strictEqual(pm.paneTitle('agy', 'kevin'), 'kevin · agy');
    assert.strictEqual(pm.paneTitle('pi', 'gru'), 'gru · pi');
    assert.strictEqual(pm.paneTitle('pi', 'agent'), 'pi');
    assert.strictEqual(pm.paneTitle('pi', 't4'), 'pi');
    assert.strictEqual(pm.paneTitle('', null), 'shell');
  });
  it('el layout bond pone bond-pane como cabecera de cada panel y el mod nunca hace pane.close de un agente de run', () => {
    const layout = JSON.parse(fs.readFileSync(path.join(repoRoot, 'defaults', 'layouts', 'bond.json'), 'utf8'));
    const find = (n: { id?: string; children?: unknown[] }, id: string): { content?: { pane?: { header?: { content?: { mod?: string } } } } } | null => {
      if (n.id === id) return n as never;
      for (const c of n.children ?? []) {
        const r = find(c as never, id);
        if (r) return r;
      }
      return null;
    };
    assert.strictEqual(find(layout, 'main')?.content?.pane?.header?.content?.mod, 'bond-pane');
    const src = fs.readFileSync(path.join(modsDir, 'bond-pane', 'main.js'), 'utf8');
    assert.match(src, /runAgent\s*\?\s*this\.button\(t, `bp-h-\$\{pane\}`, "hide"/);
    assert.match(src, /run\("terminal\.park", \{ terminal: addr \}\)/);
  });
  it('bond-agents rehace el espacio del run si desaparece', () => {
    const src = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
    assert.match(src, /if \(!space\) \{\s*\/\/[^\n]*\n\s*this\.showRunSpace\(machine, this\.runTitle\(targetRun\)\);/);
  });
});

describe('gru y minions en el panel Agentes (decisión 2026-11-23)', () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let m: any;
  before(async () => {
    m = await import(path.join(modsDir, 'bond-agents', 'model.js'));
  });
  it('terminalName: gru y los minions sí; agent, tN y el propio programa no', () => {
    assert.strictEqual(m.terminalName({ name: 'gru', agent: 'pi' }), 'gru');
    assert.strictEqual(m.terminalName({ name: 'kevin', agent: 'antigravity' }), 'kevin');
    assert.strictEqual(m.terminalName({ name: 'agent', agent: 'pi' }), null);
    assert.strictEqual(m.terminalName({ name: 't4', agent: 'agy' }), null);
    assert.strictEqual(m.terminalName({ name: 'agy', agent: 'agy' }), null);
  });
  it('gru es el orquestador (como agent en runs antiguos) y las filas llevan su nombre', () => {
    const run = { id: 'r1', ticket_id: 't1', state: 'running', hc_machine: 'bond-run-r1', hc_terminal: 'bond-run-r1/t1' };
    const terms = [
      { address: 'bond-run-r1/t1', name: 'gru', agent: 'pi', state: 'live', exit_code: null },
      { address: 'bond-run-r1/t2', name: 'kevin', agent: 'antigravity', state: 'live', exit_code: null, where: '/workspace/repo' },
    ];
    assert.strictEqual(m.isAgentTerminal({ address: 'x/t7', name: 'gru' }), true, 'gru es líder aunque no sea t1');
    const rows = m.buildAgentsSections([run], [{ id: 't1', title: 'T' }], 'r1', {}, null, { r1: terms })[0].rows;
    assert.deepStrictEqual(rows.map((r: { minion: string | null }) => r.minion), ['gru', 'kevin']);
  });
  // «el orquestador del run se arranca como gru» lives in bond-orchestrator (src/runner/hc-client.ts).
});

describe('panel Agentes: el icono de cada agente (2026-11-23)', () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let m: any;
  before(async () => {
    m = await import(path.join(modsDir, 'bond-agents', 'model.js'));
  });
  it('el programa que detecta herdr manda; si no, el icono del tipo (agy -> antigravity); si no, nada', () => {
    assert.deepStrictEqual(m.agentIcon({ icon: 'icons/claude.svg', tint: false }, 'pi'), { icon: 'icons/claude.svg', tint: false });
    assert.deepStrictEqual(m.agentIcon(null, 'agy'), { icon: 'icons/antigravity.svg', tint: false });
    assert.deepStrictEqual(m.agentIcon(null, 'pi'), { icon: 'icons/pi.svg', tint: true }, 'blanco: se tiñe');
    assert.deepStrictEqual(m.agentIcon(null, 'copilot'), { icon: 'icons/copilot.svg', tint: true });
    assert.strictEqual(m.agentIcon(null, 'npm'), null);
    assert.strictEqual(m.agentIcon(null, ''), null);
  });
  it('la fila pinta el icono (svg teñido o imagen) y deja las iniciales para cuando no hay', () => {
    const src = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
    assert.match(src, /const pic = agentIcon\(program, row\.agent\?\.kind \|\| row\.agentName\);/);
    assert.match(src, /pic\.tint \? svg\(pic\.icon\)/);
  });
});

describe('panel Agentes · lista compacta (2026-11-23)', () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let m: any;
  before(async () => {
    m = await import(path.join(modsDir, 'bond-agents', 'model.js'));
  });
  // The model's texts in English, as herdr's t gives them (defaults/i18n/en/bond-agents.json).
  const enCat = JSON.parse(fs.readFileSync(path.join(repoRoot, 'defaults', 'i18n', 'en', 'bond-agents.json'), 'utf8'));
  const en = (key: string, vars: Record<string, unknown> = {}) => {
    const k = key.replace(/^bond-agents\./, '');
    const n = vars.count;
    const text: string = (typeof n === 'number' && enCat[`${k}${n === 1 ? '_one' : '_other'}`]) || enCat[k] || key;
    return text.replace(/\{(\w+)\}/g, (x, name) => (vars[name] === undefined ? x : String(vars[name])));
  };
  const gru = { repo: 'orquestador', pane: 'bond-run-r1/t1', minion: 'gru', agentName: 'antigravity', ahead: 3, files: ['a', 'b'], style: { label: 'En espera', tone: 'blocked' }, agentStatus: 'en espera' };
  const kevin = { isDelegate: true, pane: 'bond-run-r1/t2', minion: 'kevin', agentName: 'pi', ahead: 0, files: [], style: { label: 'Trabajando', tone: 'working' }, agentStatus: 'working', question: null };

  it('nombre, rol corto y estadísticas solo con datos', () => {
    assert.strictEqual(m.rowName(gru), 'gru');
    assert.strictEqual(m.rowRole(gru, en), 'agy · orchestrator');
    assert.strictEqual(m.rowRole(kevin, en), 'pi · delegate');
    assert.strictEqual(m.rowRole({ agentName: 'claude', repoLabel: 'web' }), 'claude · web', 'un worker de hub enseña su repo');
    assert.strictEqual(m.rowStats(gru, en), '3 commits · 2 files');
    assert.strictEqual(m.rowStats(kevin), null, 'sin «- commits · - ficheros»');
    assert.strictEqual(m.rowStats({ ahead: 1, files: ['x'] }, en), '1 commit · 1 file');
  });

  it('un solo aviso: quién espera y su pregunta; la genérica «Esperando respuesta» no se repite', () => {
    assert.deepStrictEqual(m.attentionOf([kevin, gru], '¿Creo /users?'), { row: gru, name: 'gru', text: '¿Creo /users?' });
    assert.strictEqual(m.attentionOf([gru], 'Esperando respuesta: agy').text, null);
    assert.strictEqual(m.attentionOf([kevin]), null, 'nadie espera');
    assert.strictEqual(m.attentionOf([{ ...kevin, question: { text: '¿Sigo?' } }]).text, '¿Sigo?');
  });

  it('la vista: filas sin tarjetas anidadas, estado de ancho fijo, aviso único, ocultos aparte y conmutador segmentado', () => {
    const src = fs.readFileSync(path.join(modsDir, 'bond-agents', 'main.js'), 'utf8');
    assert.match(src, /\.child\(div\(\)\.max_w\(76\)\.truncate\(\)\.child\(stateLabel\)\)/, 'el estado no se sale');
    assert.match(src, /attentionOf\(shown, s\.state === "waiting" \? s\.run\?\.failure_reason : null, tr\)/);
    assert.match(src, /tr\("bond-agents\.section\.hidden", \{ count: hiddenRows\.length \}\)/);
    assert.match(src, /seg\("agents-mode-tabs", tr\("bond-agents\.mode\.tabs"\), !panels\)/);
    assert.ok(!src.includes('Git Worktree:'), 'sin la caja de worktree vacía');
    assert.ok(!src.includes('Esperando respuesta:"'), 'la pregunta ya no se repite dentro de la fila');
  });
});

describe('cabecera de sesión en una línea (2026-11-23)', () => {
  const src = fs.readFileSync(path.join(modsDir, 'bond-board', 'main.js'), 'utf8');
  const bar = src.slice(src.indexOf('  renderSessionBar(card) {'), src.indexOf('  // El orquestador nunca respondió'));
  it('a la vista solo volver, estado, título, rama, Shell, la acción principal y «⋯»', () => {
    assert.match(bar, /iconBtn\("btn-back-to-kanban", "←", tr\("bond-board\.session\.back"\)/);
    assert.match(bar, /\.when\(Boolean\(primary\), \(el\) => el\.child\(this\.button\(`session-\$\{primary\[0\]\}-\$\{card\.id\}`/);
    assert.match(bar, /props: \{ view: "card-menu", cardId: card\.id, card, session: true \}/);
    for (const gone of ['"danger"', 'session-delete-', 'session-cancel-', 'Terminado…', 'containerCommand)', '📋']) {
      assert.ok(!bar.includes(gone), `la cabecera ya no lleva ${gone} (va en el menú «⋯»)`);
    }
    assert.match(bar, /\.tooltip\(tip\)/, 'título completo, repo y rama en el tooltip');
  });
  it('acción principal por prioridad y el menú de sesión no la repite', () => {
    const prim = src.slice(src.indexOf('  primaryAction(card) {'), src.indexOf('  renderSessionBar(card) {'));
    const order = ['canNudge', 'canApprove', 'canLaunch'].map((k) => prim.indexOf(k));
    assert.deepStrictEqual([...order].sort((a, b) => a - b), order);
    assert.match(src, /\.when\(Boolean\(card\.canNudge\) && shown !== "nudge"/);
    assert.match(src, /\.when\(Boolean\(card\.canOpen\) && !inSession/);
  });
});

// Fitted dialogs (no `height`) stop at most of the window: each bond-* dialog's root can
// shrink (size_full + min_h 0) and its body scrolls, so long content (many loop plans) never
// pushes the buttons out of the window.
it('every bond-* dialog scrolls its body and keeps its buttons in view', () => {
  const read = (mod: string) => fs.readFileSync(path.join(modsDir, mod, 'main.js'), 'utf8');
  const board = read('bond-board');
  const agents = read('bond-agents');
  const settings = read('bond-settings');
  for (const [src, root, body] of [
    [board, 'v_flex().id("bond-dialog")', '.id("bond-dialog-body").flex_1().min_h(0)'],
    [agents, 'v_flex().id("bond-loop-dialog")', '.id("ld-body").flex_1().min_h(0)'],
    [agents, 'v_flex().id("bond-relaunch")', '.id("rl-body").flex_1().min_h(0)'],
    [agents, 'v_flex().id("bond-analysis")', '.id("an-body").w_full().flex_1().min_h(0)'],
    [settings, 'v_flex().id("bond-settings-dialog")', '.id("bond-settings-dialog-body").flex_1().min_h(0)'],
  ] as const) {
    const i = src.indexOf(root);
    assert.ok(i >= 0, root);
    const block = src.slice(i, i + 4000);
    assert.match(block.slice(0, 400), /\.size_full\(\)\.min_h\(0\)/, `${root}: root shrinks to the overlay`);
    assert.ok(block.includes(body) && block.includes('overflow_y_scrollbar()'), `${root}: body scrolls`);
  }
});

// The welcome's «Your Bond» and the title bar's «Tema» pick themes the same way: the welcome
// has copies of «Tema»'s pieces (a frame mod can't import from a mod), kept identical here.
it('a picked theme sets the appearance, the same in the welcome and in «Tema»', async () => {
  const barSrc = fs.readFileSync(path.join(modsDir, 'bond-titlebar', 'main.js'), 'utf8');
  const welcomeThemes = path.join(repoRoot, 'defaults', 'frame', 'welcome', 'themes.js');
  const copySrc = fs.readFileSync(welcomeThemes, 'utf8');
  const piece = (src: string, name: string) =>
    (new RegExp(`export function ${name}\\([^)]*\\) \\{[\\s\\S]*?\\n\\}`).exec(src) ?? new RegExp(`export const ${name} = [\\s\\S]*?;\\n`).exec(src))?.[0];
  for (const name of ['TERMINALCOLORS', 'THEME_PICKS', 'themeDownloadUrl', 'themeFromAlacritty', 'isLightTheme', 'activeTheme', 'appearanceFor']) {
    assert.ok(piece(barSrc, name), `${name} in bond-titlebar`);
    assert.strictEqual(piece(copySrc, name), piece(barSrc, name), `${name}: frame/welcome/themes.js is a copy of bond-titlebar's`);
  }
  const { appearanceFor } = await import(welcomeThemes);
  assert.strictEqual(appearanceFor({ both: true }), 'system', "Bond's pair follows the system");
  assert.strictEqual(appearanceFor({ light: true }), 'light', 'a light theme keeps Bond light');
  assert.strictEqual(appearanceFor({ light: false }), 'dark', 'a dark theme keeps Bond dark');
  // «Tema» writes the appearance with the theme, and «Cancelar» puts both back.
  assert.match(barSrc, /useTheme\(slug\);\n\s*await writeAppearance\(mode\);/, 'a downloaded theme sets its appearance');
  assert.match(barSrc, /useTheme\(p\.before \?\? "bond", cx, p\.beforeMode \?\? "system"\)/, '«Cancelar» restores theme and mode');
  assert.match(barSrc, /beforeMode: currentMode\(settings\(\)\)/);
  // The Agentes button shows the robot.
  const robot = fs.readFileSync(path.join(repoRoot, 'defaults', 'frame', 'welcome', 'bot.svg'), 'utf8');
  assert.strictEqual(fs.readFileSync(path.join(modsDir, 'bond-titlebar', 'agents.svg'), 'utf8'), robot);
});
