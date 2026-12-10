// Issue #3 P2: the pure helpers of the «Relanzar con resumen» dialog (bond-agents/model.js).
import { describe, it } from 'node:test';
import assert from 'node:assert';
import path from 'node:path';
import fs from 'node:fs';

// The mod is plain JS without types: imported by path, as the other mod-model tests do.
const model: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
const { RELAUNCH_REASONS, relaunchPath, relaunchBody, relaunchNameOf, closedNotShown, closedAttentionName } = model;

// The model's texts in English, as herdr's t gives them (defaults/i18n/en/*.json).
const en = (() => {
  const dir = path.join(import.meta.dirname, '..', '..', 'defaults', 'i18n', 'en');
  const cat: Record<string, string> = {};
  for (const f of fs.readdirSync(dir)) {
    for (const [k, v] of Object.entries(JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8')))) cat[`${f.replace(/\.json$/, '')}.${k}`] = String(v);
  }
  return (key: string, vars: Record<string, unknown> = {}) => {
    const n = vars.count;
    const text = (typeof n === 'number' && cat[`${key}${n === 1 ? '_one' : '_other'}`]) || cat[key] || key;
    return text.replace(/\{(\w+)\}/g, (m, name) => (vars[name] === undefined || vars[name] === null ? m : String(vars[name])));
  };
})();

describe('relaunch dialog helpers (issue #3)', () => {
  it('builds the preview and POST paths, encoding name, agent and the reason text', () => {
    assert.strictEqual(relaunchPath('run-1', 'gru'), '/runs/run-1/agents/gru/relaunch');
    assert.strictEqual(
      relaunchPath('run-1', 'gru', 'claude', 'contexto'),
      '/runs/run-1/agents/gru/relaunch?agent=claude&reason=contexto%20lleno%20(la%20compactaci%C3%B3n%20fall%C3%B3)'
    );
    assert.strictEqual(relaunchPath('r', 'kevin', null, 'nope'), '/runs/r/agents/kevin/relaunch?reason=relanzado%20a%20mano');
  });

  it('sends the model only for pi and only when given, and the handoff as shown', () => {
    assert.deepStrictEqual(relaunchBody({ agent: 'pi', model: ' lan/m ', reason: 'presupuesto', handoff: '# T' }), {
      agent: 'pi', model: 'lan/m', reason: 'presupuesto agotado', handoff: '# T',
    });
    assert.deepStrictEqual(relaunchBody({ agent: 'claude', model: 'x', reason: 'rinde', handoff: '  ' }), { agent: 'claude', reason: 'el modelo no rinde' });
  });

  it('offers the reasons of the issue (context, budget, model, other)', () => {
    assert.deepStrictEqual(RELAUNCH_REASONS.map((r: { id: string }) => r.id), ['contexto', 'presupuesto', 'rinde', 'otro']);
  });

  it('finds the name of a dead agent shown as a row (NAV-4588: «pi» row, terminal gru finished)', () => {
    const row = { agentName: 'pi', pane: 'm/t1' };
    const terminals = [{ address: 'm/t2', name: 'kevin' }];
    const closed = [{ address: 'm/t1', name: 'gru' }];
    assert.strictEqual(relaunchNameOf(row, terminals, closed, null), 'gru');
    assert.strictEqual(relaunchNameOf(row, terminals, [], { hc_terminal: 'm/t1' }), 'gru', 'the run’s main terminal');
    assert.strictEqual(relaunchNameOf({ pane: 'm/t2' }, terminals, closed, null), 'kevin');
    assert.strictEqual(relaunchNameOf({ pane: 'm/t9', minion: 'Bad Name' }, terminals, closed, null), null);
    // Already a row: not listed again under «Cerrados».
    assert.deepStrictEqual(closedNotShown(closed, [row]), []);
    assert.deepStrictEqual(closedNotShown(closed, []).map((c: { name: string }) => c.name), ['gru']);
  });

  it('the attention notice over a closed terminal offers the relaunch, not the answer', () => {
    const terminals = [{ address: 'm/t2', name: 'kevin' }];
    const closed = [{ address: 'm/t1', name: 'gru' }];
    // The notice's row is a closed terminal (a restart took it down): relaunch that agent.
    assert.strictEqual(closedAttentionName({ pane: 'm/t1', agentName: 'pi' }, closed, terminals, null), 'gru');
    // A Dockerless run's row: the closed agent's own name (bond-<run>), relaunchable.
    const dead = [{ address: 't14', name: 'bond-run-20261209t142535-deca47' }];
    assert.strictEqual(closedAttentionName({ pane: 't14' }, dead, [], { id: 'run-x' }), 'bond-run-20261209t142535-deca47');
    // A live row keeps the answer; no row or unknown terminal: nothing to relaunch here.
    assert.strictEqual(closedAttentionName({ pane: 'm/t2' }, closed, terminals, null), null);
    assert.strictEqual(closedAttentionName({ pane: 'm/t9' }, closed, terminals, null), null);
    assert.strictEqual(closedAttentionName(null, closed, terminals, null), null);
    assert.strictEqual(closedAttentionName({ pane: 't14' }, [], [], null), null);
  });
});

describe('stuck agent in the run’s reason (issue #3 P3)', () => {
  it('names the agent and the dialog’s reason; anything else is not a stuck agent', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    assert.deepStrictEqual(m.stuckAgentOf('gru: contexto lleno (126K de 131K), la compactación…'), { name: 'gru', reason: 'contexto', resets: null, scheduled: false });
    assert.deepStrictEqual(m.stuckAgentOf('kevin: presupuesto agotado. Relánzalo…'), { name: 'kevin', reason: 'presupuesto', resets: null, scheduled: false });
    // P4: the reset time, and whether the resume is already set.
    assert.deepStrictEqual(m.stuckAgentOf('gru: presupuesto agotado (se restablece a las 3pm (Europe/Madrid)). Relánzalo…'), { name: 'gru', reason: 'presupuesto', resets: '3pm', scheduled: false });
    assert.strictEqual(m.stuckAgentOf('gru: presupuesto agotado (se restablece a las 3pm). Se reanudará a las 15:01.').scheduled, true);
    assert.strictEqual(m.stuckAgentOf('gru: presupuesto agotado (se restablece a las 2 hours). Relánzalo…').resets, '2 hours');
    assert.strictEqual(m.resumePath('run 1', 'gru'), '/runs/run%201/agents/gru/resume');
    assert.strictEqual(m.stuckAgentOf('Esperando respuesta: gru'), null);
    assert.strictEqual(m.stuckAgentOf(null), null);
  });
});

describe('the run’s loop strip (LOOP P3)', () => {
  it('label and actions per loop state; nothing without the ticket’s loop', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const t = (max: number | null) => ({ loop: { enabled: true, max_iterations: max } });
    const run = (o: Record<string, unknown>) => ({ id: 'r', state: 'running', loop_iteration: 0, ...o });
    assert.strictEqual(m.loopStripOf(run({}), { loop: { enabled: false } }), null);
    assert.deepStrictEqual(m.loopStripOf(run({}), t(10), en), { label: 'Loop · not started · max 10', tone: 'dim', actions: ['start'], max: 10 });
    assert.deepStrictEqual(m.loopStripOf(run({ loop_state: 'running', loop_iteration: 3 }), t(10), en), { label: 'Loop · iteration 3 of 10', tone: 'working', actions: ['message', 'pause', 'stop'], max: 10 });
    assert.deepStrictEqual(m.loopStripOf(run({ loop_state: 'paused', loop_iteration: 3 }), t(null)).actions, ['message', 'resume', 'stop']);
    assert.strictEqual(m.loopStripOf(run({ loop_state: 'paused', loop_iteration: 3 }), t(null), en).label, 'Loop · paused · iteration 3 (no limit)');
    assert.strictEqual(m.loopStripOf(run({ loop_state: 'paused', loop_iteration: 3 }), t(null)).label, 'bond-agents.loop.paused_unlimited', 'without tr: the key');
    assert.deepStrictEqual(m.loopStripOf(run({ loop_state: 'finished', loop_iteration: 1 }), t(10), en), { label: 'Loop · finished after 1 iteration', tone: 'dim', actions: ['start'], max: 10 }, 'a finished loop restarts while the run lives');
    assert.deepStrictEqual(m.loopStripOf(run({ loop_state: 'finished', loop_iteration: 1, state: 'failed' }), t(10)).actions, [], 'no start on a run that is over');
    assert.deepStrictEqual(m.loopStripOf(run({ state: 'failed' }), t(10)).actions, [], 'no start on a run that is over');
    assert.strictEqual(m.loopActionPath('run 1', 'start'), '/runs/run%201/loop/start');
    // The limit chosen at «Iniciar loop» wins over the ticket's.
    assert.strictEqual(m.loopStripOf(run({ loop_state: 'running', loop_iteration: 3, loop_config: { max_iterations: null } }), t(10), en).label, 'Loop · iteration 3 (no limit)');
    assert.strictEqual(m.loopStripOf(run({ loop_state: 'running', loop_iteration: 3, loop_config: { max_iterations: 4 } }), t(10), en).label, 'Loop · iteration 3 of 4');
  });

  it('«Iniciar loop» and «Mensaje a gru» dialogs: what they send, or why not', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const plan = 'docs/plans/2026-11-25-caso.md';
    assert.deepStrictEqual(m.loopStartBody({ plan, instructions: '  Solo P0.  ', maxText: '5', unlimited: false }), { body: { plan, instructions: 'Solo P0.', max_iterations: 5 } });
    assert.deepStrictEqual(m.loopStartBody({ plan, instructions: '', maxText: 'x', unlimited: true }), { body: { plan, instructions: '', max_iterations: null } });
    assert.deepStrictEqual(m.loopStartBody({ plan: null, instructions: '', maxText: '5' }), { body: { plan: '', instructions: '', max_iterations: 5 } }, 'no file: the story');
    assert.match(m.loopStartBody({ plan, instructions: '', maxText: '0' }, en).error, /from 1 to 1000/);
    assert.match(m.loopStartBody({ plan, instructions: 'x'.repeat(2001), maxText: '5' }, en).error, /over 2000/);
    assert.deepStrictEqual(m.loopMessageBody(' Prioriza A7 '), { body: { text: 'Prioriza A7' } });
    assert.match(m.loopMessageBody('  ', en).error, /Write/);
    assert.strictEqual(en(m.LOOP_ACTIONS.message), 'Message gru');
  });
});

describe('the hub analysis as warnings (panel line + dialog)', () => {
  it('nothing when ready and clean; gaps block while the run waits on them, else they are notices', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const a = (o: Record<string, unknown>) => ({ status: 'gaps', gaps: [], warnings: [], agent_summary: 'resumen', checked_at: 'ayer', ...o });
    const gap = { id: 'g1', kind: 'missing_repo', repo: 'config-back', message: 'falta config-back', fix: null };
    assert.strictEqual(m.analysisWarnings({ state: 'running', hub_analysis: a({ status: 'ready' }) }, null), null);
    assert.strictEqual(m.analysisWarnings({ state: 'running' }, null), null);
    const blocked = m.analysisWarnings({ state: 'blocked', hub_analysis: a({ gaps: [gap] }) }, null, en);
    assert.strictEqual(blocked.blocking, true);
    assert.strictEqual(blocked.label, 'Hub analysis · 1 gap');
    const went = m.analysisWarnings({ state: 'running', hub_analysis: a({ gaps: [gap], warnings: ['w1', 'w2'] }) }, null, en);
    assert.strictEqual(went.blocking, false);
    assert.strictEqual(went.label, 'Hub analysis · 1 gap (continued without it) · 2 warnings');
    assert.deepStrictEqual(went.gaps, [{ id: 'g1', repo: 'config-back', message: 'falta config-back', fixable: false }]);
    assert.strictEqual(went.summary, 'resumen');
    assert.strictEqual(m.analysisWarnings({ state: 'running', hub_analysis: a({ status: 'ready', warnings: ['w'] }) }, null, en).label, 'Hub analysis · 1 warning');
  });
});

describe('a run without agents yet says what bond-app is doing (container, hub analysis)', () => {
  it('queued and analyzing, with the time since the run last changed; nothing after', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const at = '2026-11-27T07:06:27.000Z';
    const now = Date.parse(at) + 65_000;
    assert.strictEqual(m.preparingNotice({ state: 'analyzing', updated_at: at }, now, en).title, 'Analyzing the hub · 1:05 · up to 5 min');
    assert.match(m.preparingNotice({ state: 'analyzing', updated_at: at }, now, en).detail, /read-only/);
    assert.strictEqual(m.preparingNotice({ state: 'queued', updated_at: at }, now, en).title, 'Preparing the container · 1:05');
    assert.strictEqual(m.preparingNotice({ state: 'running', updated_at: at }, now), null);
    assert.strictEqual(m.preparingNotice(null), null);
    // The bond-init tab explains itself instead of an empty shell, and both mods say the same.
    const board: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-board', 'model.js'));
    assert.deepStrictEqual(board.INIT_ARGV, m.INIT_ARGV);
    assert.match(m.INIT_ARGV[2], /preparando el run[\s\S]*exec sh$/);
  });
});

describe('the leader row', () => {
  it('a delegate at the hub’s root (gru’s kevin) is a delegate, not a second orchestrator', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const run = { id: 'r', state: 'running', hc_machine: 'bond-r', hc_terminal: 'bond-r/t2' };
    const sections = m.buildAgentsSections([run], [{ id: 't', mode: 'hub', hub_url: 'https://github.com/o/hub.git' }], 'r',
      { r: [{ repo: 'orquestador', path: '/workspace/hub', agent: { name: 'hub leader', pane: 'bond-r/t2' } }] }, null,
      { r: [{ address: 'bond-r/t2', name: 'gru', agent: 'pi', state: 'live' }, { address: 'bond-r/t3', name: 'kevin', agent: 'codex', state: 'live', where: '/workspace/hub', cwd: '/workspace/hub' }] });
    const rows = sections[0].rows.map((r: any) => [m.rowName(r, en), m.rowRole(r, en)]);
    assert.deepStrictEqual(rows.filter(([, role]: string[]) => role.endsWith('orchestrator')).length, 1, JSON.stringify(rows));
    assert.ok(rows.some(([name, role]: string[]) => name === 'kevin' && role === 'codex · delegate'), JSON.stringify(rows));
  });
});

describe('agent budget cooldown notice', () => {
  it('formats active cooldowns and ignores expired ones in both board and agents models', async () => {
    const agentsModel: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const boardModel: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-board', 'model.js'));
    const now = Date.parse('2026-12-01T07:30:00.000Z');
    const until = '2026-12-01T12:01:00.000Z';
    boardModel.setTranslator(en); // bond-board's texts in English
    const bNotice = boardModel.cooldownNotice('claude', { until }, now);
    const aNotice = agentsModel.cooldownNotice('claude', { until }, now, en);
    assert.ok(bNotice);
    assert.ok(aNotice);
    assert.match(bNotice.chip, /^frozen · \d\d:\d\d$/);
    assert.match(bNotice.message, /claude has its budget frozen/);
    assert.match(aNotice.message, /claude has its budget frozen/);
    assert.match(aNotice.chip, /^frozen · \d\d:\d\d$/);
    assert.strictEqual(boardModel.cooldownNotice('claude', { until: '2026-12-01T07:00:00.000Z' }, now), null);
    assert.strictEqual(agentsModel.cooldownNotice('claude', null, now), null);
  });
});
