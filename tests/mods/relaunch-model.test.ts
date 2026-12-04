// Issue #3 P2: the pure helpers of the «Relanzar con resumen» dialog (bond-agents/model.js).
import { describe, it } from 'node:test';
import assert from 'node:assert';
import path from 'node:path';

// The mod is plain JS without types: imported by path, as the other mod-model tests do.
const model: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
const { RELAUNCH_REASONS, relaunchPath, relaunchBody, relaunchNameOf, closedNotShown } = model;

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
    assert.deepStrictEqual(m.loopStripOf(run({}), t(10)), { label: 'Loop · sin iniciar · máx. 10', tone: 'dim', actions: ['start'], max: 10 });
    assert.deepStrictEqual(m.loopStripOf(run({ loop_state: 'running', loop_iteration: 3 }), t(10)), { label: 'Loop · iteración 3 de 10', tone: 'working', actions: ['message', 'pause', 'stop'], max: 10 });
    assert.deepStrictEqual(m.loopStripOf(run({ loop_state: 'paused', loop_iteration: 3 }), t(null)).actions, ['message', 'resume', 'stop']);
    assert.strictEqual(m.loopStripOf(run({ loop_state: 'paused', loop_iteration: 3 }), t(null)).label, 'Loop · en pausa · iteración 3 (sin límite)');
    assert.deepStrictEqual(m.loopStripOf(run({ loop_state: 'finished', loop_iteration: 1 }), t(10)), { label: 'Loop · terminado tras 1 vuelta', tone: 'dim', actions: [] });
    assert.deepStrictEqual(m.loopStripOf(run({ state: 'failed' }), t(10)).actions, [], 'no start on a run that is over');
    assert.strictEqual(m.loopActionPath('run 1', 'start'), '/runs/run%201/loop/start');
    // The limit chosen at «Iniciar loop» wins over the ticket's.
    assert.strictEqual(m.loopStripOf(run({ loop_state: 'running', loop_iteration: 3, loop_config: { max_iterations: null } }), t(10)).label, 'Loop · iteración 3 (sin límite)');
    assert.strictEqual(m.loopStripOf(run({ loop_state: 'running', loop_iteration: 3, loop_config: { max_iterations: 4 } }), t(10)).label, 'Loop · iteración 3 de 4');
  });

  it('«Iniciar loop» and «Mensaje a gru» dialogs: what they send, or why not', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const plan = 'docs/plans/2026-11-25-caso.md';
    assert.deepStrictEqual(m.loopStartBody({ plan, instructions: '  Solo P0.  ', maxText: '5', unlimited: false }), { body: { plan, instructions: 'Solo P0.', max_iterations: 5 } });
    assert.deepStrictEqual(m.loopStartBody({ plan, instructions: '', maxText: 'x', unlimited: true }), { body: { plan, instructions: '', max_iterations: null } });
    assert.deepStrictEqual(m.loopStartBody({ plan: null, instructions: '', maxText: '5' }), { body: { plan: '', instructions: '', max_iterations: 5 } }, 'no file: the story');
    assert.match(m.loopStartBody({ plan, instructions: '', maxText: '0' }).error, /de 1 a 1000/);
    assert.match(m.loopStartBody({ plan, instructions: 'x'.repeat(2001), maxText: '5' }).error, /pasan de 2000/);
    assert.deepStrictEqual(m.loopMessageBody(' Prioriza A7 '), { body: { text: 'Prioriza A7' } });
    assert.match(m.loopMessageBody('  ').error, /Escribe/);
    assert.strictEqual(m.LOOP_ACTIONS.message, 'Mensaje a gru');
  });
});

describe('the hub analysis as warnings (panel line + dialog)', () => {
  it('nothing when ready and clean; gaps block while the run waits on them, else they are notices', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const a = (o: Record<string, unknown>) => ({ status: 'gaps', gaps: [], warnings: [], agent_summary: 'resumen', checked_at: 'ayer', ...o });
    const gap = { id: 'g1', kind: 'missing_repo', repo: 'config-back', message: 'falta config-back', fix: null };
    assert.strictEqual(m.analysisWarnings({ state: 'running', hub_analysis: a({ status: 'ready' }) }, null), null);
    assert.strictEqual(m.analysisWarnings({ state: 'running' }, null), null);
    const blocked = m.analysisWarnings({ state: 'blocked', hub_analysis: a({ gaps: [gap] }) }, null);
    assert.strictEqual(blocked.blocking, true);
    assert.strictEqual(blocked.label, 'Análisis del hub · 1 hueco');
    const went = m.analysisWarnings({ state: 'running', hub_analysis: a({ gaps: [gap], warnings: ['w1', 'w2'] }) }, null);
    assert.strictEqual(went.blocking, false);
    assert.strictEqual(went.label, 'Análisis del hub · 1 hueco (seguido sin ellos) · 2 avisos');
    assert.deepStrictEqual(went.gaps, [{ id: 'g1', repo: 'config-back', message: 'falta config-back', fixable: false }]);
    assert.strictEqual(went.summary, 'resumen');
    assert.strictEqual(m.analysisWarnings({ state: 'running', hub_analysis: a({ status: 'ready', warnings: ['w'] }) }, null).label, 'Análisis del hub · 1 aviso');
  });
});

describe('a run without agents yet says what bond-app is doing (container, hub analysis)', () => {
  it('queued and analyzing, with the time since the run last changed; nothing after', async () => {
    const m: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const at = '2026-11-27T07:06:27.000Z';
    const now = Date.parse(at) + 65_000;
    assert.strictEqual(m.preparingNotice({ state: 'analyzing', updated_at: at }, now).title, 'Analizando el hub · 1:05 · hasta 5 min');
    assert.match(m.preparingNotice({ state: 'analyzing', updated_at: at }, now).detail, /solo lectura/);
    assert.strictEqual(m.preparingNotice({ state: 'queued', updated_at: at }, now).title, 'Preparando el contenedor · 1:05');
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
    const rows = sections[0].rows.map((r: any) => [m.rowName(r), m.rowRole(r)]);
    assert.deepStrictEqual(rows.filter(([, role]: string[]) => role.endsWith('orquestador')).length, 1, JSON.stringify(rows));
    assert.ok(rows.some(([name, role]: string[]) => name === 'kevin' && role === 'codex · delegado'), JSON.stringify(rows));
  });
});

describe('agent budget cooldown notice', () => {
  it('formats active cooldowns and ignores expired ones in both board and agents models', async () => {
    const agentsModel: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-agents', 'model.js'));
    const boardModel: any = await import(path.join(import.meta.dirname, '..', '..', 'defaults', 'mods', 'bond-board', 'model.js'));
    const now = Date.parse('2026-12-01T07:30:00.000Z');
    const until = '2026-12-01T12:01:00.000Z';
    const bNotice = boardModel.cooldownNotice('claude', { until }, now);
    const aNotice = agentsModel.cooldownNotice('claude', { until }, now);
    assert.ok(bNotice);
    assert.ok(aNotice);
    assert.match(bNotice.chip, /^congelado · \d\d:\d\d$/);
    assert.match(bNotice.message, /claude tiene el presupuesto congelado/);
    assert.match(aNotice.message, /claude tiene el presupuesto congelado/);
    assert.strictEqual(boardModel.cooldownNotice('claude', { until: '2026-12-01T07:00:00.000Z' }, now), null);
    assert.strictEqual(agentsModel.cooldownNotice('claude', null, now), null);
  });
});
