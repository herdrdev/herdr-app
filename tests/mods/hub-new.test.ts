// «Nuevo hub» (title bar menu → Hubs): the dialog's form as the API body, and the job's view.
import { describe, it } from 'node:test';
import assert from 'node:assert';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const mods = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..', 'defaults', 'mods');
const model = await import(path.join(mods, 'bond-board', 'model.js'));
// parseHubCreateInput (the orchestrator's side of the same body) is tested in bond-orchestrator.

describe('Nuevo hub: the form', () => {
  it('builds the body the orchestrator accepts (create on GitHub, private, the hub name as repo)', () => {
    const { body, errors } = model.hubCreateBody({
      name: ' tienda ', base: '', source: 'create', host: 'github', owner: 'acme', private: true, repoName: '',
      repos: [{ url: 'https://github.com/acme/front', base: 'develop', description: ' la web\n en React ' }, { url: 'https://dev.azure.com/acme/Shop/_git/api', base: '', description: '' }],
    });
    assert.strictEqual(errors, undefined);
    assert.deepStrictEqual(body, {
      name: 'tienda', base: 'main', target: { kind: 'github', owner: 'acme', repo: 'tienda', private: true },
      repos: [{ url: 'https://github.com/acme/front', base: 'develop', description: 'la web en React' }, { url: 'https://dev.azure.com/acme/Shop/_git/api', base: 'main' }],
      align: true,
    });
  });

  it('Azure and «Usar uno vacío»', () => {
    assert.deepStrictEqual(model.hubCreateBody({ name: 'h', source: 'create', host: 'azure', project: 'My Shop', repoName: 'hub-x' }).body.target, { kind: 'azure', project: 'My Shop', repo: 'hub-x' });
    assert.deepStrictEqual(model.hubCreateBody({ name: 'h', source: 'existing', url: 'https://github.com/a/empty.git' }).body.target, { kind: 'existing', url: 'https://github.com/a/empty.git' });
  });

  it('says what to fix, by field', () => {
    assert.deepStrictEqual(Object.keys(model.hubCreateBody({ name: 'mi hub', base: 'a..b', source: 'create', host: 'github' }).errors).sort(), ['base', 'name', 'target']);
    assert.ok(model.hubCreateBody({ name: 'h', source: 'existing', url: 'https://gitlab.com/a/b' }).errors.target);
    assert.ok(model.hubCreateBody({ name: 'h', source: 'create', host: 'azure' }).errors.target);
    assert.ok(model.hubCreateBody({ name: 'h', source: 'create', host: 'github', owner: 'a', repos: [{ url: 'https://github.com/a/b', description: 'x'.repeat(201) }] }).errors.repos);
  });

  it('a pasted URL is a repo the hub can hold', () => {
    assert.ok(model.isHubRepoUrl('https://github.com/a/b.git'));
    assert.ok(model.isHubRepoUrl('https://dev.azure.com/o/My%20P/_git/r'));
    assert.ok(!model.isHubRepoUrl('https://gitlab.com/a/b'));
    assert.ok(!model.isHubRepoUrl('a/b'));
  });
});

describe('Nuevo hub: the base branch of each repo', () => {
  it('a gitflow hub proposes develop where the repo has it; otherwise its default branch', () => {
    const gitflow = { branches: ['main', 'develop', 'feature/x'], default_branch: 'main' };
    const trunk = { branches: ['main', 'release/1'], default_branch: 'main' };
    assert.deepStrictEqual(model.pickRepoBase(gitflow, 'develop'), { base: 'develop', noDevelop: false });
    assert.deepStrictEqual(model.pickRepoBase(trunk, 'develop'), { base: 'main', noDevelop: true }, 'said on its row');
    assert.deepStrictEqual(model.pickRepoBase(gitflow, 'main'), { base: 'main', noDevelop: false }, 'a main hub keeps the default');
    assert.deepStrictEqual(model.pickRepoBase({ branches: ['develop', 'master'], default_branch: 'develop' }, 'main'), { base: 'develop', noDevelop: false }, 'a repo whose default is develop');
    assert.deepStrictEqual(model.pickRepoBase(null, 'main'), { base: 'main', noDevelop: false }, 'unknown branches: main');
  });

  it('the body carries the hub’s base and whether to open the config PRs', () => {
    const { body } = model.hubCreateBody({ name: 'h', base: 'develop', source: 'existing', url: 'https://github.com/a/e', align: false, repos: [{ url: 'https://github.com/a/front', base: 'develop' }] });
    assert.strictEqual(body.base, 'develop');
    assert.strictEqual(body.align, false);
    assert.ok(model.hubCreateBody({ name: 'h', source: 'existing', url: 'https://github.com/a/e', repos: [{ url: 'https://github.com/a/front', base: 'a..b' }] }).errors.repos);
  });

});

describe('Nuevo hub: following the job', () => {
  it('running, done (in the favorites) and failed', () => {
    assert.strictEqual(model.hubJobView(null), null);
    const running = model.hubJobView({ state: 'running', step: 'Creando el hub con 2 repos', log: Array.from({ length: 12 }, (_, i) => `l${i}`) });
    assert.strictEqual(running.title, 'Creando el hub con 2 repos…');
    assert.deepStrictEqual(running.log, ['l4', 'l5', 'l6', 'l7', 'l8', 'l9', 'l10', 'l11']);
    const done = model.hubJobView({ state: 'done', name: 'tienda', hub_url: 'https://github.com/acme/tienda.git' });
    assert.match(done.detail, /favoritos/);
    const withPrs = model.hubJobView({ state: 'done', name: 't', hub_url: 'u', prs: [{ repo: 'a/front', url: 'https://github.com/a/front/pull/3' }], pr_problems: ['a/back: no encaja'] });
    assert.deepStrictEqual([withPrs.prs.length, withPrs.prProblems], [1, ['a/back: no encaja']]);
    const failed = model.hubJobView({ state: 'failed', error: 'push: denied' });
    assert.ok(failed.failed && failed.detail === 'push: denied');
  });

  it('the menu opens it as a dialog of bond-board', () => {
    const titlebar = fs.readFileSync(path.join(mods, 'bond-titlebar', 'main.js'), 'utf8');
    assert.match(titlebar, /item\("menu-hubs", "hubs", "Nuevo hub…", true, \(\) => \{ close\(\); openOverlay\(hubNewOverlay\(\)\); \}\)/);
    const board = fs.readFileSync(path.join(mods, 'bond-board', 'main.js'), 'utf8');
    assert.match(board, /this\.view === "hub-new" \|\| this\.view === "catalog-new"\) return this\.renderHubNew\(\)/);
    assert.match(board, /Object\.assign\(BondBoard\.prototype, hubNewMethods\)/);
  });
});

describe('Nuevo ticket: the options by kind (decision 2026-11-27)', () => {
  it('a hub comes with login, Docker, browser and loop; a repo only with Bondificar', () => {
    assert.deepStrictEqual(model.kindDefaults(true, true), { bondify: true, docker: true, host_browser: true, azure_login: true, loop: true, compress_context: true });
    assert.deepStrictEqual(model.kindDefaults(true, false), { bondify: true, docker: true, host_browser: true, azure_login: false, loop: true, compress_context: true }, 'no usable Azure session: no login');
    assert.deepStrictEqual(model.kindDefaults(false, true), { bondify: true, docker: false, host_browser: false, azure_login: false, loop: false, compress_context: false });
  });

  it('the form applies them on each kind change, keeping what the person touched', () => {
    const board = fs.readFileSync(path.join(mods, 'bond-board', 'main.js'), 'utf8');
    assert.match(board, /renderCreate\(p\) \{\n    const t = theme\(\);\n    this\.applyKindDefaults\(\);/);
    for (const f of ['dockerTouched', 'hostBrowserTouched', 'azureTouched', 'loopTouched', 'compressTouched']) assert.match(board, new RegExp(`if \\(!this\\.${f}\\)`), f);
    assert.doesNotMatch(board, /res\?\.devcontainer && !this\.dockerTouched/, 'a devcontainer no longer ticks Docker on a repo');
  });
});

describe('Nuevo hub: the dialog in three blocks and a summary', () => {
  const targets = { github: { login: 'jose', orgs: ['agenticsquad', 'Velorum-Labs'] }, azure: { org_url: 'https://dev.azure.com/veltechai', projects: ['NAVIS'] } };

  it('the owner is a search: you, your organizations, the Azure projects; an organization typed by hand comes last', () => {
    assert.deepStrictEqual(model.ownerOptions(targets).map((o: { label: string; kind: string }) => `${o.kind}:${o.label}`), ['user:jose', 'org:agenticsquad', 'org:Velorum-Labs', 'project:NAVIS']);
    assert.deepStrictEqual(model.ownerOptions(targets, 'velo').map((o: { label: string }) => o.label), ['Velorum-Labs', 'velo'], 'a match, and the typed name to check');
    assert.deepStrictEqual(model.ownerOptions(targets, 'agenticsquad').map((o: { kind: string }) => o.kind), ['org'], 'an exact name is not offered twice');
    assert.deepStrictEqual(model.ownerOptions({ github: null, azure: targets.azure }, 'otra').map((o: { kind: string }) => o.kind), [], 'without GitHub, no typed organization');
  });

  it('the hub is named after its repo', () => {
    assert.strictEqual(model.hubNameFromRepo('agenticsquad/demohub'), 'demohub');
    assert.strictEqual(model.hubNameFromRepo('https://dev.azure.com/o/P/_git/Mi%20Hub'), 'Mi-Hub');
  });

  const owner = { key: 'gh:agenticsquad', host: 'github', kind: 'org', owner: 'agenticsquad', label: 'agenticsquad' };
  const repo = (over = {}) => ({ label: 'agenticsquad/front', base: 'develop', branches: ['main', 'develop'], noDevelop: false, otherHubs: [], branchError: null, ...over });

  it('«Qué va a pasar»: every consequence in a sentence', () => {
    const plan = model.hubPlan({ pick: { kind: 'create', owner, private: true }, name: 'tienda', hubBase: 'develop', align: true,
      repos: [repo(), repo({ label: 'agenticsquad/back', base: 'main', branches: ['main'], noDevelop: true, otherHubs: [{ hub: 'demohub', base: 'develop' }] })] });
    assert.deepStrictEqual(plan.blockers, []);
    assert.deepStrictEqual(plan.lines, [
      'Se crea el repo agenticsquad/tienda en GitHub (privado).',
      'El hub trabaja en develop: su primer commit va a main y se suben main y develop.',
      'Repos y su rama base: front → develop, back → main.',
      'A los repos que aún no tienen bond se les abre una PR con su config hacia su base (si otro hub ya la abrió, se reutiliza).',
    ]);
    assert.deepStrictEqual(plan.warnings, ['back: no tiene develop; entra en main.', 'back: en el hub demohub usa develop; las PR de cada hub irán a su base.']);
    const azure = model.hubPlan({ pick: { kind: 'create', owner: { host: 'azure', kind: 'project', project: 'NAVIS', label: 'NAVIS' } }, name: 'h', hubBase: 'main', repos: [] });
    assert.match(azure.lines[0], /en el proyecto NAVIS de Azure DevOps/);
    assert.match(azure.lines.at(-1), /Sin repos por ahora/);
  });

  it('what blocks «Crear hub» is said there', () => {
    const b = (s: Record<string, unknown>) => model.hubPlan({ hubBase: 'main', repos: [], name: 'h', ...s }).blockers;
    assert.deepStrictEqual(b({ pick: null }), ['Elige el repo del hub, o crea uno nuevo.']);
    assert.match(b({ pick: { kind: 'existing', label: 'a/b', empty: false } })[0], /a\/b tiene commits/);
    assert.match(b({ pick: { kind: 'existing', label: 'a/b' } })[0], /Comprobando si a\/b está vacío/);
    assert.match(b({ pick: { kind: 'create', owner: null } })[0], /Elige dónde crear/);
    assert.match(b({ pick: { kind: 'create', owner: { ...owner, kind: 'typed' }, ownerCheck: { state: 'bad', error: 'No eres miembro de «x»' } } })[0], /No eres miembro/);
    assert.match(b({ pick: { kind: 'create', owner }, name: 'mi hub' })[0], /sin espacios/);
    assert.match(model.hubPlan({ pick: { kind: 'create', owner }, name: 'h', hubBase: 'main', repos: [repo({ branches: null })] }).blockers[0], /Leyendo las ramas de front/);
    const unknown = model.hubPlan({ pick: { kind: 'existing', label: 'a/b', empty: null, error: 'HTTP 403' }, name: 'b', hubBase: 'main', repos: [] });
    assert.deepStrictEqual(unknown.blockers, [], 'unknown emptiness does not block: the creation checks it');
    assert.match(unknown.warnings[0], /No sé si a\/b está vacío \(HTTP 403\)/);
    assert.match(model.hubPlan({ pick: { kind: 'create', owner }, name: 'h', hubBase: 'main', align: false, repos: [repo()] }).lines.at(-1), /Sin PR de config de bond/);
  });

  it('the job as a list of steps', () => {
    const run = model.hubJobSteps({ state: 'running', created_repo: true, step: 'Creando el hub con 2 repos', log: ['Creando el repo a/h en GitHub', 'Preparando un contenedor', 'Creando el hub con 2 repos'], prs: [] });
    assert.deepStrictEqual(run.map((x: { key: string; state: string }) => `${x.key}:${x.state}`), ['repo:done', 'box:done', 'hub:doing', 'push:todo']);
    const failed = model.hubJobSteps({ state: 'failed', step: 'Error', log: ['Preparando un contenedor', 'Creando el hub con 1 repo'], prs: [] });
    assert.deepStrictEqual(failed.map((x: { key: string; state: string }) => `${x.key}:${x.state}`), ['box:done', 'hub:failed', 'push:todo'], 'no repo step when it did not create one');
    const done = model.hubJobSteps({ state: 'done', log: ['Preparando', 'Abriendo la PR de config de bond en a/f'], prs: [{ repo: 'a/f', url: 'u' }] });
    assert.ok(done.every((x: { state: string }) => x.state === 'done') && done.some((x: { key: string }) => x.key === 'prs'));
  });

  it('the dialog: one search for the hub’s repo with «Crear nuevo» first, the owner search, the flow, the repos and the summary', () => {
    const dialog = fs.readFileSync(path.join(mods, 'bond-board', 'hub-new.js'), 'utf8');
    for (const id of ['hub-create-new', 'hub-owner', 'hub-private', 'hub-base-main', 'hub-base-develop', 'hub-base-${slug(r.url)}', 'hub-warn-', 'hub-plan', 'hub-align', 'hub-step-', 'hub-pr-']) assert.ok(dialog.includes(id), id);
    for (const api of ['/hubs/targets', '/hubs/owner?name=', '/hubs/empty?url=', '/repos/branches?url=', '/repos/hubs?url=', '/repos/suggest?q=']) assert.ok(dialog.includes(api), api);
    assert.match(dialog, /when\(blocked, \(el\) => el\.opacity/, '«Crear hub» off while something blocks');
  });
});

describe('Nuevo catálogo (menu Catálogos)', () => {
  it('the same repo block; the summary says what a catalog is and how to use it', () => {
    const owner = { key: 'gh:acme', host: 'github', kind: 'org', owner: 'acme', label: 'acme' };
    const plan = model.catalogPlan({ pick: { kind: 'create', owner, private: true }, name: 'skills' });
    assert.deepStrictEqual(plan.blockers, []);
    assert.strictEqual(plan.lines[0], 'Se crea el repo acme/skills en GitHub (privado).');
    assert.ok(plan.lines.some((l: string) => /catalog\.toml y las carpetas skills\/, commands\/ y mcps\//.test(l)));
    assert.ok(plan.lines.some((l: string) => /bond catalog add/.test(l)));
    assert.ok(!plan.lines.some((l: string) => /trabaja en|Repos y su rama/.test(l)), 'nothing of the hub’s flow or repos');
    assert.deepStrictEqual(model.catalogPlan({ pick: null, name: '' }).blockers, ['Elige el repo del catálogo, o crea uno nuevo.']);
    assert.deepStrictEqual(model.catalogCreateBody({ name: 'skills', source: 'create', host: 'github', owner: 'acme', repoName: 'skills', private: false }).body,
      { name: 'skills', target: { kind: 'github', owner: 'acme', repo: 'skills', private: false } });
  });

  it('its job reads as a catalog', () => {
    const done = model.hubJobView({ kind: 'catalog', state: 'done', name: 'skills', hub_url: 'https://github.com/acme/skills.git' });
    assert.strictEqual(done.title, 'Catálogo skills creado');
    assert.match(done.detail, /bond catalog add https:\/\/github\.com\/acme\/skills\.git/);
    const steps = model.hubJobSteps({ kind: 'catalog', state: 'running', step: 'Creando el catálogo', log: ['Preparando un contenedor', 'Creando el catálogo'] });
    assert.deepStrictEqual(steps.map((x: { label: string; state: string }) => `${x.label}:${x.state}`), ['Preparar:done', 'Montar el catálogo:doing', 'Subir:todo']);
  });

  it('the menu opens it, and the board draws it with the hub dialog', () => {
    const titlebar = fs.readFileSync(path.join(mods, 'bond-titlebar', 'main.js'), 'utf8');
    assert.match(titlebar, /item\("menu-catalogs", "catalogs", "Nuevo catálogo…", true, \(\) => \{ close\(\); openOverlay\(catalogNewOverlay\(\)\); \}\)/);
    const board = fs.readFileSync(path.join(mods, 'bond-board', 'main.js'), 'utf8');
    assert.match(board, /this\.view === "catalog-new"\) \{\n      this\.initHubNew\(cx, "catalog"\);/);
    assert.match(board, /this\.view === "hub-new" \|\| this\.view === "catalog-new"\) return this\.renderHubNew\(\)/);
  });
});

describe('Nuevo ticket: «Comprimir contexto (headroom)» says when it does not apply', () => {
  it('only pi with providers of its own; otherwise off, with the reason', () => {
    const ok = { configured: true, providers: ['llamaswap'] };
    assert.deepStrictEqual(model.compressApplies('pi', ok), { applies: true, why: null });
    assert.match(model.compressApplies('claude', ok).why, /login de suscripción: tiene el MCP de headroom y rtk, nunca el proxy/);
    assert.match(model.compressApplies('pi', null).why, /Comprobando/);
    assert.match(model.compressApplies('pi', { configured: false, providers: [] }).why, /pi no está configurado/);
    assert.match(model.compressApplies('pi', { configured: true, providers: [] }).why, /no tiene proveedores propios/);
  });

  it('the form never sends it when it does not apply, and draws it off', () => {
    const board = fs.readFileSync(path.join(mods, 'bond-board', 'main.js'), 'utf8');
    assert.strictEqual((board.match(/compress_context: this\.compressContext && compressApplies\(this\.agent, this\.headroomPi\)\.applies/g) ?? []).length, 2);
    assert.match(board, /id\("ticket-compress-off"\)/);
    assert.match(board, /api\("\/settings\/headroom"\)/);
  });
});
