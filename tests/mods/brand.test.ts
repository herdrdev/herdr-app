/**
 * P6: bond's look in herdr-app, without a window.
 * - The themes: every color herdr-app names, AA contrast (4.5:1) of the text colors on every
 *   background they are drawn on in both modes (criterion 5), 3:1 for the state colors.
 * - app/brand/TOKENS.md's table says exactly what the theme files hold (criterion 1).
 * - The brand SVGs (light and dark) exist and parse; the layout preview carries the logo.
 * - brand.js (stateColor, isDark, logo) and the board's P6 model: counters, filters and the
 *   new-ticket validation (criterion 3); the status bar's summary (criterion 4).
 */
import { describe, it, before } from 'node:test';
import assert from 'node:assert';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { enT } from './i18n-en.ts';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const appDir = path.join(repoRoot, 'defaults');
const modsDir = path.join(appDir, 'mods');
// bond-app: the brand images (and TOKENS.md) ship inside bond-titlebar.
const brandDir = path.join(modsDir, 'bond-titlebar', 'brand');

type Theme = { background: string; foreground: string; selection: string; cursor?: string; ansi: string[]; colors: Record<string, string> };
const MODES = ['light', 'dark'] as const;
const loadTheme = (mode: string): Theme => JSON.parse(fs.readFileSync(path.join(appDir, 'themes', `bond-${mode}.json`), 'utf8'));
const all = (t: Theme): Record<string, string> => ({ background: t.background, foreground: t.foreground, selection: t.selection, ...t.colors });

function luminance(hex: string): number {
  const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255)
    .map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
}
function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

// Text colors and the backgrounds the mods draw them on.
const TEXT = ['foreground', 'muted', 'dim', 'accent', 'blocked', 'working', 'done'];
const BACKGROUNDS = ['canvas', 'chrome', 'surface', 'popover', 'raised', 'background'];
const STATES = ['ready', 'running', 'verifying', 'pr_ready', 'blocked', 'failed'];
// Every panel color herdr-app derives (herdr.d.ts theme()); the theme sets each one itself.
const HERDR_NAMES = ['canvas', 'chrome', 'surface', 'popover', 'raised', 'hover', 'selected', 'border', 'input', 'foreground',
  'muted', 'dim', 'accent', 'accent_foreground', 'solid', 'solid_foreground', 'working', 'blocked', 'done', 'idle', 'unknown'];

describe('bond themes (P6 criteria 1 and 5)', () => {
  it('both themes set every herdr color, the bond_* colors and 16 ANSI colors, all #rrggbb[aa]', () => {
    for (const mode of MODES) {
      const t = loadTheme(mode);
      assert.strictEqual(t.ansi.length, 16, mode);
      for (const name of [...HERDR_NAMES, ...STATES.map((s) => `bond_${s}`), 'bond_teal', 'bond_cyan', 'bond_indigo']) {
        assert.ok(t.colors[name], `${mode}: ${name}`);
      }
      for (const [k, v] of Object.entries({ ...all(t), ...Object.fromEntries(t.ansi.map((a, i) => [`ansi${i}`, a])) })) {
        assert.match(String(v), /^#[0-9a-f]{6}([0-9a-f]{2})?$/i, `${mode}: ${k}`);
      }
    }
    assert.ok(luminance(loadTheme('light').background) > 0.5 && luminance(loadTheme('dark').background) < 0.1, 'light is light, dark is dark');
  });

  it('text is AA (4.5:1) on every background in both modes; buttons too', () => {
    for (const mode of MODES) {
      const c = all(loadTheme(mode));
      for (const fg of TEXT) {
        for (const bg of BACKGROUNDS) {
          const r = contrast(c[fg], c[bg]);
          assert.ok(r >= 4.5, `${mode}: ${fg} ${c[fg]} on ${bg} ${c[bg]} is ${r.toFixed(2)}:1`);
        }
      }
      assert.ok(contrast(c.solid, c.solid_foreground) >= 4.5, `${mode}: primary button`);
      assert.ok(contrast(c.accent, c.accent_foreground) >= 4.5, `${mode}: accent`);
    }
  });

  it('state colors (dots, stripes, column bars) stand out at 3:1 from the board backgrounds', () => {
    for (const mode of MODES) {
      const c = all(loadTheme(mode));
      for (const s of STATES) {
        for (const bg of ['canvas', 'chrome', 'surface']) {
          const r = contrast(c[`bond_${s}`], c[bg]);
          assert.ok(r >= 3, `${mode}: bond_${s} on ${bg} is ${r.toFixed(2)}:1`);
        }
      }
    }
  });

  it('TOKENS.md maps every theme color and says the same values as the theme files', () => {
    const md = fs.readFileSync(path.join(brandDir, 'TOKENS.md'), 'utf8');
    const rows = [...md.matchAll(/^\| `([a-z_]+)` \| `(#[0-9a-f]+)` \| `(#[0-9a-f]+)` \|/gim)];
    const table = Object.fromEntries(rows.map((m) => [m[1], { light: m[2], dark: m[3] }]));
    const light = all(loadTheme('light'));
    const dark = all(loadTheme('dark'));
    for (const name of Object.keys(loadTheme('dark').colors).concat(['background'])) {
      assert.ok(table[name], `TOKENS.md has a row for ${name}`);
      assert.strictEqual(table[name].light.toLowerCase(), light[name].toLowerCase(), `${name} (light)`);
      assert.strictEqual(table[name].dark.toLowerCase(), dark[name].toLowerCase(), `${name} (dark)`);
    }
    for (const topic of ['#0369a1', '#8da0ba', 'bond-light', 'herdr-app.desktop']) assert.ok(md.includes(topic), `the differences mention ${topic}`);
  });
});

describe('bond brand assets (P6 criterion 2)', () => {
  it('isotype and wordmark exist in light and dark, plus the launcher icon, and parse as SVG', () => {
    const files = ['isotype-light', 'isotype-dark', 'wordmark-light', 'wordmark-dark', 'bond-app'];
    for (const f of files) {
      const src = fs.readFileSync(path.join(brandDir, `${f}.svg`), 'utf8');
      assert.match(src, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" viewBox=/, f);
      assert.ok(!/<image|href=|<script/i.test(src), `${f}: self-contained, no raster or scripts`);
    }
    assert.match(fs.readFileSync(path.join(brandDir, 'isotype-dark.svg'), 'utf8'), /linearGradient/);
    let rsvg = false;
    try {
      execFileSync('rsvg-convert', ['--version'], { stdio: 'pipe' });
      rsvg = true;
    } catch {
      // optional local check
    }
    if (rsvg) {
      for (const f of files) execFileSync('rsvg-convert', [path.join(brandDir, `${f}.svg`)], { stdio: 'pipe' });
      execFileSync('rsvg-convert', [path.join(appDir, 'layouts', 'bond.svg')], { stdio: 'pipe' });
    }
  });

  it('nothing the bond layout draws uses herdr\'s logo; the title bar and the preview carry bond\'s', () => {
    // bond-app: only the bond-* mods; upstream's shipped mods keep their own look.
    for (const m of fs.readdirSync(modsDir).filter((x) => x.startsWith('bond-'))) {
      for (const f of fs.readdirSync(path.join(modsDir, m)).filter((x) => x.endsWith('.js'))) {
        const src = fs.readFileSync(path.join(modsDir, m, f), 'utf8');
        assert.ok(!/herdr\.png|herdr\.svg|herdr-app\.svg|frame\/welcome/.test(src), `${m}/${f}`);
      }
    }
    const bar = fs.readFileSync(path.join(modsDir, 'bond-titlebar', 'main.js'), 'utf8');
    assert.match(bar, /image\(l\.isotype\)/);
    assert.match(bar, /image\(l\.wordmark\)/);
    const preview = fs.readFileSync(path.join(appDir, 'layouts', 'bond.svg'), 'utf8');
    const wordmark = /d="([^"]+)"/.exec(fs.readFileSync(path.join(brandDir, 'wordmark-dark.svg'), 'utf8'))![1];
    assert.ok(preview.includes(wordmark), 'the preview draws the wordmark');
    assert.ok(preview.includes('M5 0H87L227 152L87 304H5L131 152Z'), 'the preview draws the isotype');
  });
});

describe('brand.js and the P6 models', () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let brand: any, board: any, status: any, agents: any;
  before(async () => {
    brand = await import(path.join(modsDir, 'bond-titlebar', 'brand.js'));
    board = await import(path.join(modsDir, 'bond-board', 'model.js'));
    board.setTranslator(enT); // bond-board's texts in English
    status = await import(path.join(modsDir, 'bond-status', 'model.js'));
    agents = await import(path.join(modsDir, 'bond-agents', 'model.js'));
  });

  it('stateColor reads bond_* from the theme and falls back to herdr names on another theme', () => {
    const dark = all(loadTheme('dark'));
    assert.strictEqual(brand.stateColor(dark, 'running'), dark.bond_running);
    // 2026-11-23: running green, waiting yellow; without bond_* colors (a herdr theme, where
    // working is yellow and blocked red) the board still shows green and yellow, not red.
    const herdrDark = { chrome: '#1e1e1e', working: '#e5c07b', blocked: '#e06c75', done: '#61afef', accent: '#61afef' };
    const herdrLight = { chrome: '#fafafa', working: '#c18401', blocked: '#e45649', done: '#4078f2', accent: '#4078f2' };
    assert.strictEqual(brand.stateColor(herdrDark, 'running'), '#34d399');
    assert.strictEqual(brand.stateColor(herdrDark, 'waiting'), '#facc15');
    assert.strictEqual(brand.stateColor(herdrLight, 'running'), '#047857');
    assert.strictEqual(brand.stateColor(herdrLight, 'waiting'), '#a16207');
    assert.strictEqual(brand.stateColor(herdrDark, 'finished'), herdrDark.done);
    assert.strictEqual(brand.stateColor(herdrDark, 'error'), herdrDark.blocked);
    const graphite = { idle: '#696a6d', working: '#e5c07b', accent: '#96b2d7', done: '#76a8ff', blocked: '#f0705f', chrome: '#101114' };
    assert.strictEqual(brand.stateColor(graphite, 'ready'), graphite.idle);
    assert.strictEqual(brand.stateColor(graphite, 'running'), '#34d399', 'running: green, not herdr\'s yellow working');
    assert.strictEqual(brand.stateColor(graphite, 'failed'), graphite.blocked);
    assert.strictEqual(brand.stateColor(graphite, 'nope'), graphite.accent);
  });

  it('logo picks the light or dark version by the shown theme', () => {
    assert.match(brand.logo(all(loadTheme('dark'))).isotype, /isotype-dark\.svg$/);
    assert.match(brand.logo(all(loadTheme('light'))).wordmark, /wordmark-light\.svg$/);
    assert.match(brand.logo({ chrome: '#101114' }).isotype, /-dark\.svg$/, 'another dark theme');
    assert.match(brand.logo({ chrome: '#f5f5f4' }).isotype, /-light\.svg$/, 'another light theme');
    for (const mode of MODES) {
      for (const f of ['isotype', 'wordmark']) assert.ok(fs.existsSync(path.join(brandDir, `${f}-${mode}.svg`)));
    }
  });

  const cards = () => board.buildCards([
    { id: 'a', title: 'Fix login', repo_url: 'https://github.com/org/api', agent: 'pi', budget_usd: 1, status: 'ready' },
    { id: 'b', title: 'Docs', repo_url: 'https://github.com/org/web', agent: 'claude', budget_usd: 1, status: 'ready' },
    { id: 'c', title: 'Team', repos: [{ url: 'https://github.com/org/api' }, { url: 'https://github.com/org/web', agent: 'codex' }], agent: 'pi', budget_usd: 1, status: 'failed' },
    { id: 'd', title: 'Hub', hub_url: 'https://github.com/org/hub', agent: 'pi', budget_usd: 1, status: 'blocked' },
  ], [{ id: 'r', ticket_id: 'b', state: 'queued', created_at: 'z' }], {});

  it('counts tickets per column and gives each card its column', () => {
    const cs = cards();
    assert.deepStrictEqual(board.columnCounts(cs), { ready: 2, running: 0, waiting: 1, finished: 0, error: 1 });
    assert.deepStrictEqual(cs.map((c: { column: string }) => c.column), ['ready', 'ready', 'error', 'waiting']);
  });

  it('filters by repo (hub repos too), agent and text; offers the repos and agents in use', () => {
    const cs = cards();
    const ids = (f: object) => board.filterCards(cs, f).map((c: { id: string }) => c.id);
    assert.deepStrictEqual(ids({}), ['a', 'b', 'c', 'd']);
    assert.deepStrictEqual(ids({ repo: 'org/api' }), ['a', 'c'], 'a repo matches the tickets whose list includes it');
    assert.deepStrictEqual(ids({ repo: 'org/hub' }), ['d'], 'an existing hub is a repo too');
    assert.deepStrictEqual(ids({ repo: 'api' }), [], 'only org/name keys, no bare names');
    assert.deepStrictEqual(ids({ agent: 'claude' }), ['b']);
    assert.deepStrictEqual(ids({ agent: 'codex' }), ['c'], 'a per-repo agent counts');
    assert.deepStrictEqual(ids({ text: 'LOGIN' }), ['a']);
    assert.deepStrictEqual(ids({ agent: 'pi', text: 'team' }), ['c']);
    assert.deepStrictEqual(ids({ agent: 'crush' }), []);
    const opts = board.filterOptions(cs);
    assert.deepStrictEqual(opts.agents, ['claude', 'codex', 'pi']);
    assert.deepStrictEqual(opts.repos, ['org/api', 'org/hub', 'org/web'], 'one format, no duplicates');
  });

  it('text filter in shared filter state filters cards like repo and agent (P4 criterion 2)', () => {
    const cs = cards();
    const filter = { repo: null, agent: null, text: 'login' };
    const shown = board.filterCards(cs, filter);
    assert.deepStrictEqual(shown.map((c: { id: string }) => c.id), ['a']);
    // persisting text alongside repo and agent
    const combined = { repo: 'org/api', agent: 'pi', text: 'team' };
    const shownCombined = board.filterCards(cs, combined);
    assert.deepStrictEqual(shownCombined.map((c: { id: string }) => c.id), ['c']);
  });

  it('cleanRepoChips strips common prefix without shortening down to bare numbers (P4 criterion 1)', () => {
    assert.deepStrictEqual(
      board.cleanRepoChips(['bond-app-sandbox-2', 'bond-app-sandbox-3'], 'jmanuelcorral/bond-app-sandbox-hub'),
      ['sandbox-2', 'sandbox-3'],
      'does not strip down to bare numbers "2", "3"'
    );
    assert.deepStrictEqual(
      board.cleanRepoChips(['repo-1', 'repo-2'], 'repo-hub'),
      ['repo-1', 'repo-2'],
      'leaves repo-1, repo-2 when prefix would leave bare numbers'
    );
    assert.deepStrictEqual(
      board.cleanRepoChips(['my-app-worker-1', 'my-app-worker-2'], 'my-app-hub'),
      ['worker-1', 'worker-2']
    );
    assert.deepStrictEqual(
      board.cleanRepoChips([{ name: 'front' }, { name: 'back' }], 'hub'),
      ['front', 'back']
    );
  });

  it('validates a new ticket for each mode and builds the API body', () => {
    const base = { title: 'Arreglar login', agent: 'pi', budget: '2', timeout: '30' };
    let r = board.validateNewTicket({ ...base, mode: 'repo', repo: 'https://github.com/org/api', base: 'main', verify: 'npm test\n\n npm run lint ' });
    assert.strictEqual(r.ok, true, JSON.stringify(r.errors));
    assert.deepStrictEqual(r.body, { title: 'Arreglar login', agent: 'pi', bondify: true, docker: true, repo_url: 'https://github.com/org/api', base_branch: 'main', budget_usd: 2, timeout_minutes: 30, verify_commands: ['npm test', 'npm run lint'] });

    // P4 (D-U): bondify default true, explicit false
    const rBondifyFalse = board.validateNewTicket({ ...base, mode: 'repo', repo: 'https://github.com/org/api', bondify: false });
    assert.strictEqual(rBondifyFalse.ok, true);
    assert.strictEqual(rBondifyFalse.body.bondify, false);
    const rBondifyTrue = board.validateNewTicket({ ...base, mode: 'repo', repo: 'https://github.com/org/api', bondify: true });
    assert.strictEqual(rBondifyTrue.ok, true);
    assert.strictEqual(rBondifyTrue.body.bondify, true);

    r = board.validateNewTicket({ ...base, mode: 'list', repos: 'https://github.com/org/api claude\nhttps://github.com/org/web', budget: '1,5', prompt: ' hazlo ' });
    assert.strictEqual(r.ok, true, JSON.stringify(r.errors));
    assert.deepStrictEqual(r.body.repos, [{ url: 'https://github.com/org/api', agent: 'claude' }, { url: 'https://github.com/org/web' }]);
    assert.strictEqual(r.body.budget_usd, 1.5);
    assert.strictEqual(r.body.prompt, 'hazlo');

    r = board.validateNewTicket({ ...base, mode: 'hub', hub: 'https://github.com/org/hub.git', base: 'develop' });
    assert.strictEqual(r.ok, true);
    assert.strictEqual(r.body.hub_url, 'https://github.com/org/hub.git');
    assert.strictEqual(r.body.hub_base, 'develop');

    const withModel = board.validateNewTicket({ ...base, mode: 'repo', repo: 'https://github.com/org/api', model: 'llamaswap/flash-halogen' });
    assert.strictEqual(withModel.ok, true);
    assert.strictEqual(withModel.body.model, 'llamaswap/flash-halogen');

    const nonPiModel = board.validateNewTicket({ ...base, agent: 'claude', mode: 'repo', repo: 'https://github.com/org/api', model: 'llamaswap/flash-halogen' });
    assert.strictEqual(nonPiModel.ok, true);
    assert.strictEqual(nonPiModel.body.model, undefined, 'no model for non-pi agent');

    assert.deepStrictEqual(board.TEAM_ENGINES, [
      { id: 'hc', label: 'Native panes (hc)' },
      { id: 'herdr', label: 'Classic TUI (herdr)' },
    ]);
    const rHc = board.validateNewTicket({ ...base, mode: 'hub', hub: 'https://github.com/org/hub.git', team_engine: 'hc' });
    assert.strictEqual(rHc.body.team_engine, 'hc');
    const rHerdr = board.validateNewTicket({ ...base, mode: 'hub', hub: 'https://github.com/org/hub.git', team_engine: 'herdr' });
    assert.strictEqual(rHerdr.body.team_engine, 'herdr');
  });

  it('rejects a bad ticket with a message per field (negative)', () => {
    const r = board.validateNewTicket({ title: ' ', mode: 'repo', repo: 'git@github.com:org/api.git', agent: 'gpt', budget: '0', timeout: '2.5', base: '-x', verify: Array(21).fill('x').join('\n') });
    assert.strictEqual(r.ok, false);
    assert.deepStrictEqual(Object.keys(r.errors).sort(), ['agent', 'base', 'budget', 'repo', 'timeout', 'title', 'verify']);
    // Timeout: vacío o 0 es sin timeout (el defecto); negativo o decimal, error.
    for (const [v, want] of [['', 0], ['0', 0], ['45', 45]] as Array<[string, number]>) {
      assert.strictEqual(board.validateNewTicket({ title: 't', repo: 'https://github.com/org/api', agent: 'pi', budget: '1', timeout: v }).body.timeout_minutes, want, `timeout '${v}'`);
    }
    assert.ok(board.validateNewTicket({ title: 't', repo: 'https://github.com/org/api', agent: 'pi', budget: '1', timeout: '-1' }).errors.timeout);
    const one = board.validateNewTicket({ title: 't', mode: 'list', repos: 'https://github.com/org/api', budget: '1', timeout: '5' });
    assert.match(one.errors.repos, /at least two/);
    const dup = board.validateNewTicket({ title: 't', mode: 'list', repos: 'https://github.com/org/api\nhttps://github.com/org/api.git', budget: '1', timeout: '5' });
    assert.match(dup.errors.repos, /Repeated/);
    // Like the server: two repos with the same name clash in the hub even from two orgs.
    const sameName = board.validateNewTicket({ title: 't', mode: 'list', repos: 'https://github.com/o1/api\nhttps://github.com/o2/API', budget: '1', timeout: '5' });
    assert.match(sameName.errors.repos, /Repeated/);
    const nine = Array.from({ length: 9 }, (_, i) => `https://github.com/org/r${i}`).join('\n');
    assert.match(board.validateNewTicket({ title: 't', mode: 'list', repos: nine, budget: '1', timeout: '5' }).errors.repos, /8 repos at most/);
    // The same cap as the orchestrator's MAX_TICKET_REPOS (src/db/ticket-repo.ts in bond-orchestrator).
    const badAgent = board.validateNewTicket({ title: 't', mode: 'list', repos: 'https://github.com/org/api foo\nhttps://github.com/org/web', budget: '1', timeout: '5' });
    assert.match(badAgent.errors.repos, /Unknown agent/);
    assert.match(board.validateNewTicket({ title: 't', mode: 'hub', hub: 'http://github.com/o/h', budget: '1', timeout: '5' }).errors.hub, /URL/);
  });

  it('P3: validates a ticket from PR (source_pr_url), formats launchSummary and maps source_* errors', async () => {
    const base = { title: 'Arreglar PR', agent: 'pi', budget: '2', timeout: '0' };
    const okPr = board.validateNewTicket({
      ...base,
      kind: 'pr',
      source_pr_url: 'https://github.com/org/api/pull/42',
      story: 'Historia editada',
    });
    assert.strictEqual(okPr.ok, true, JSON.stringify(okPr.errors));
    assert.deepStrictEqual(okPr.body, {
      title: 'Arreglar PR',
      agent: 'pi',
      bondify: true,
      docker: true,
      source_pr_url: 'https://github.com/org/api/pull/42',
      budget_usd: 2,
      timeout_minutes: 0,
      verify_commands: [],
      story: 'Historia editada',
    });
    assert.strictEqual(okPr.body.repo_url, undefined);
    assert.strictEqual(okPr.body.base_branch, undefined);

    // Hub PR carries team_engine when is_hub is set
    const okHubPr = board.validateNewTicket({
      ...base,
      kind: 'pr',
      source_pr_url: 'https://github.com/org/hub/pull/7',
      is_hub: true,
      team_engine: 'herdr',
    });
    assert.strictEqual(okHubPr.ok, true);
    assert.strictEqual(okHubPr.body.team_engine, 'herdr');
    const okRepoWithHubPr = board.validateNewTicket({
      ...base,
      kind: 'pr',
      source_pr_url: 'https://dev.azure.com/veltechai/NAVIS/_git/api/pullrequest/17',
      hub_url: 'https://dev.azure.com/veltechai/NAVIS/_git/ismHUB',
      team_engine: 'hc',
    });
    assert.strictEqual(okRepoWithHubPr.ok, true);
    assert.strictEqual(okRepoWithHubPr.body.hub_url, 'https://dev.azure.com/veltechai/NAVIS/_git/ismHUB');
    assert.strictEqual(okRepoWithHubPr.body.team_engine, 'hc');

    // Missing or invalid source_pr_url when kind === 'pr'
    const missingPr = board.validateNewTicket({ ...base, kind: 'pr', source_pr_url: '' });
    assert.strictEqual(missingPr.ok, false);
    assert.ok(missingPr.errors.source_pr_url);
    const badUrlPr = board.validateNewTicket({ ...base, kind: 'pr', source_pr_url: 'not-a-url' });
    assert.strictEqual(badUrlPr.ok, false);
    assert.ok(badUrlPr.errors.source_pr_url);

    // launchSummary includes branch for PR tickets and stays unchanged for scratch tickets
    assert.strictEqual(
      board.launchSummary({ budget_usd: 2, timeout_minutes: 0, agent: 'pi' }),
      "Estimated cost: up to $2.00 USD (the run's cap) · no timeout · agent pi"
    );
    assert.strictEqual(
      board.launchSummary({
        budget_usd: 2,
        timeout_minutes: 0,
        agent: 'pi',
        source_pr_url: 'https://github.com/org/api/pull/42',
        target_branch: 'feat/x',
        base_branch: 'main',
      }),
      "Estimated cost: up to $2.00 USD (the run's cap) · no timeout · agent pi · branch feat/x → main"
    );

    // parsePrSearchInput splits owner/repo and filter words
    assert.deepStrictEqual(board.parsePrSearchInput('org/api'), { repo: 'org/api', q: '' });
    assert.deepStrictEqual(board.parsePrSearchInput('org/api login fix'), { repo: 'org/api', q: 'login fix' });
    assert.deepStrictEqual(board.parsePrSearchInput('login fix'), { repo: '', q: 'login fix' });

    // formatSourceError maps source_* / github_* / azure_* to a text
    assert.match(board.formatSourceError('source_fork'), /fork/);
    assert.match(board.formatSourceError('source_closed'), /closed or merged/);
    assert.match(board.formatSourceError('source_not_found'), /wasn't found/);
    assert.match(board.formatSourceError('github_not_configured'), /Settings/);
    assert.match(board.formatSourceError('azure_not_configured'), /Settings/);
    assert.match(board.formatSourceError(new Error('source_azure_hub')), /Azure DevOps/);

    // searchPullRequests and resolvePullRequest hit the P1 endpoints
    const calls: string[] = [];
    const fakeApi = async (p: string) => { calls.push(p); return {}; };
    await board.searchPullRequests(fakeApi, { q: 'auth', repo: 'org/api' });
    await board.resolvePullRequest(fakeApi, 'https://github.com/org/api/pull/42');
    await board.searchPullRequests(fakeApi, { q: '', host: 'azure', mine: 'assigned' });
    await board.searchPullRequests(fakeApi, { host: 'gitlab', mine: 'todas' });
    assert.deepStrictEqual(calls, [
      '/prs/search?q=auth&repo=org%2Fapi',
      '/prs/resolve?url=https%3A%2F%2Fgithub.com%2Forg%2Fapi%2Fpull%2F42',
      '/prs/search?host=azure&mine=assigned',
      '/prs/search',
    ]);
  });

  it('creating a ticket is one POST /tickets and nothing else (it lands in Ready, D4)', async () => {
    const calls: Array<{ path: string; method?: string }> = [];
    await board.createTicket(async (p: string, o: { method?: string }) => {
      calls.push({ path: p, method: o?.method });
      return { id: 'x' };
    }, { title: 't' });
    assert.deepStrictEqual(calls, [{ path: '/tickets', method: 'POST' }]);
  });

  it('D23: live run cards offer «Shell del contenedor» and display copyable docker command', () => {
    const liveRuns = [
      { id: 'r-run', ticket_id: 't-run', state: 'running', container_name: 'bond-app-r-run', hc_machine: 'bond-r-run' },
      { id: 'r-wait', ticket_id: 't-wait', state: 'waiting', container_name: 'bond-app-r-wait', hc_machine: 'bond-r-wait' },
      { id: 'r-fin', ticket_id: 't-fin', state: 'finished', container_name: 'bond-app-r-fin', hc_machine: 'bond-r-fin' },
      { id: 'r-fail', ticket_id: 't-fail', state: 'failed', container_name: 'bond-app-r-fail' },
    ];
    const liveTickets = [
      { id: 't-run', title: 'Running ticket', repo_url: 'https://github.com/o/r' },
      { id: 't-wait', title: 'Waiting ticket', repo_url: 'https://github.com/o/r' },
      { id: 't-fin', title: 'Finished ticket', repo_url: 'https://github.com/o/r' },
      { id: 't-fail', title: 'Failed ticket', repo_url: 'https://github.com/o/r' },
      { id: 't-ready', title: 'Ready ticket', repo_url: 'https://github.com/o/r' },
    ];
    const cs = board.buildCards(liveTickets, liveRuns);
    const byId = (id: string) => cs.find((c: any) => c.id === id);

    // Live runs in running, waiting, finished all offer canShell and containerCommand
    assert.strictEqual(byId('t-run').canShell, true);
    assert.strictEqual(byId('t-run').containerCommand, 'docker exec -it -u runner bond-app-r-run bash');

    assert.strictEqual(byId('t-wait').canShell, true);
    assert.strictEqual(byId('t-wait').containerCommand, 'docker exec -it -u runner bond-app-r-wait bash');

    assert.strictEqual(byId('t-fin').canShell, true);
    assert.strictEqual(byId('t-fin').containerCommand, 'docker exec -it -u runner bond-app-r-fin bash');

    // Inactive runs or tickets without runs do not offer canShell
    assert.strictEqual(byId('t-fail').canShell, false);
    assert.strictEqual(byId('t-fail').containerCommand, null);

    assert.strictEqual(byId('t-ready').canShell, false);
    assert.strictEqual(byId('t-ready').containerCommand, null);
  });

  it('the status bar says API, GitHub, versions and active runs', () => {
    // The texts in English from bond-status's catalog (the mod passes herdr's `t`).
    const en = JSON.parse(fs.readFileSync(path.join(appDir, 'i18n', 'en', 'bond-status.json'), 'utf8'));
    const tr = (key: string, vars: Record<string, string | number> = {}) => {
      const plural = typeof vars.count === 'number' ? en[`${key}_${vars.count === 1 ? 'one' : 'other'}`] : undefined;
      return String(plural ?? en[key] ?? key).replace(/\{(\w+)\}/g, (m, n) => (n in vars ? String(vars[n]) : m));
    };
    let s = status.statusSummary({ api: null, github: null, runs: null }, { app: '0.1.15', core: '0.1.20' }, tr);
    assert.strictEqual(s.api.tone, 'unknown');
    s = status.statusSummary({ api: { ok: true }, github: { configured: true, login: 'octo' }, runs: [{ state: 'running' }, { state: 'blocked' }, { state: 'failed' }] }, { app: '0.1.15', core: '0.1.20' }, tr);
    assert.deepStrictEqual([s.api.tone, s.github.text, s.runs.text], ['ok', 'GitHub: octo', '2 active runs']);
    assert.deepStrictEqual(s.versions, { app: '0.1.15', core: '0.1.20', appNewer: null, appRestart: false });
    // Counts waiting and finished-alive runs too (P7 criterion 10)
    s = status.statusSummary({
      api: { ok: true },
      github: { configured: true, login: 'octo' },
      runs: [
        { state: 'running' },
        { state: 'waiting' },
        { state: 'finished', container_name: 'c1' },
        { state: 'finished', container_name: null },
        { state: 'failed' },
      ],
    }, {}, tr);
    assert.strictEqual(s.runs.text, '3 active runs');
    s = status.statusSummary({ api: { ok: true }, github: { configured: false }, runs: [] }, {}, tr);
    assert.deepStrictEqual([s.github.tone, s.runs.text], ['warn', '0 active runs']);
    s = status.statusSummary({ api: { ok: false, error: 'x' }, github: null, runs: null }, {}, tr);
    assert.deepStrictEqual([s.api.text, s.github.tone], ['API down', 'unknown']);
    // Azure DevOps and Jira: an item only when configured.
    assert.deepStrictEqual([s.azure, s.jira], [null, null]);
    s = status.statusSummary({ api: { ok: true }, github: { configured: true, login: 'octo' }, runs: [],
      azure: { configured: true, org_url: 'https://dev.azure.com/veltechai' }, jira: { configured: true, site: 'https://corp.atlassian.net' } }, {}, tr);
    assert.deepStrictEqual([s.azure.text, s.jira.text], ['Azure: veltechai', 'Jira: corp']);
    s = status.statusSummary({ api: { ok: true }, github: null, runs: [], azure: { configured: false }, jira: { configured: false } }, {}, tr);
    assert.deepStrictEqual([s.azure, s.jira], [null, null]);
    // A newer herdr-app: downloaded (a click restarts into it) or installed on disk (restart by hand).
    s = status.statusSummary({ api: null, github: null, runs: null }, { app: '0.1.16', appReady: '0.1.18' }, tr);
    assert.deepStrictEqual([s.versions.appNewer, s.versions.appRestart], ['0.1.18', true]);
    s = status.statusSummary({ api: null, github: null, runs: null }, { app: '0.1.16', appInstalled: '0.1.18' }, tr);
    assert.deepStrictEqual([s.versions.appNewer, s.versions.appRestart], ['0.1.18', false]);
    s = status.statusSummary({ api: null, github: null, runs: null }, { app: '0.1.18', appInstalled: '0.1.18' }, tr);
    assert.strictEqual(s.versions.appNewer, null);
    // /health answers but the token is missing or rotated: not «down», and it says why.
    s = status.statusSummary({ api: { ok: true }, github: null, runs: null, error: 'HTTP 401' }, {}, tr);
    assert.deepStrictEqual([s.api.tone, s.api.text], ['bad', 'API: HTTP 401']);
    assert.strictEqual(status.statusSummary({ api: { ok: true }, github: null, runs: [{ state: 'running' }] }, {}).runs.text, 'runs.active', 'without a translator: the key');
    assert.strictEqual(status.statusSummary({ api: { ok: true }, github: null, runs: [{ state: 'running' }] }, {}, tr).runs.text, '1 active run');
    const statusMain = fs.readFileSync(path.join(modsDir, 'bond-status', 'main.js'), 'utf8');
    assert.match(statusMain, /await health\(\);/);
    const apiSrc = fs.readFileSync(path.join(modsDir, 'bond-status', 'api.js'), 'utf8');
    assert.match(apiSrc, /fetch\(`\$\{await apiBase\(\)\}\/health`\)/, '/health without the token');
    assert.strictEqual(status.compareVersions('0.1.9', status.MIN_HERDR_APP), -1);
    // The orchestrator keeps the same minimums (src/runner/hc-client.ts in bond-orchestrator).
  });

  it('the agents model formats commits, files, state and sections (criterion 8)', () => {
    assert.strictEqual(agents.formatAhead(3), '+3');
    assert.strictEqual(agents.formatAhead(0), '-');
    assert.strictEqual(agents.formatFiles(['a', 'b']), '2');
    assert.strictEqual(agents.formatFiles([]), '-');

    const info = agents.stateInfo('trabajando');
    assert.strictEqual(info.icon, '🔄');
    assert.strictEqual(info.label, 'bond-agents.state.working', 'without tr: the key');
    assert.strictEqual(info.tone, 'working');

    const blocked = agents.stateInfo('bloqueado');
    assert.strictEqual(blocked.icon, '⛔');
    assert.strictEqual(blocked.tone, 'blocked');

    const runs = [
      { id: 'run-1', ticket_id: 't-1', state: 'running' },
      { id: 'run-2', ticket_id: 't-2', state: 'waiting' },
    ];
    const tickets = [
      { id: 't-1', title: 'Task 1' },
      { id: 't-2', title: 'Task 2' },
    ];
    const teamStatus = {
      'run-1': [
        {
          branch: 'feat/t-1',
          repo: 'frontend',
          state: 'trabajando',
          ahead: 1,
          files: ['x.ts'],
          agent: { name: 'kevin', pane: 'w1:p2' },
        },
      ],
      'run-2': [
        {
          branch: 'feat/t-2',
          repo: 'backend',
          state: 'bloqueado',
          ahead: 0,
          files: [],
          agent: { name: 'stuart', pane: 'w1:p3', question: 'Deploy now?' },
        },
      ],
    };

    // With selected run: shows only that run
    const selectedSections = agents.buildAgentsSections(runs, tickets, 'run-1', teamStatus);
    assert.strictEqual(selectedSections.length, 1);
    assert.strictEqual(selectedSections[0].title, 'Task 1');
    assert.strictEqual(selectedSections[0].isSelected, true);
    assert.strictEqual(selectedSections[0].rows.length, 1);
    assert.strictEqual(selectedSections[0].rows[0].agentName, 'kevin');
    assert.strictEqual(selectedSections[0].rows[0].aheadLabel, '+1');
    assert.strictEqual(selectedSections[0].rows[0].filesLabel, '1');

    // With another selected run: shows only that run
    const run2Sections = agents.buildAgentsSections(runs, tickets, 'run-2', teamStatus);
    assert.strictEqual(run2Sections.length, 1);
    assert.strictEqual(run2Sections[0].title, 'Task 2');
    assert.strictEqual(run2Sections[0].rows[0].question, 'Deploy now?');
    assert.strictEqual(run2Sections[0].rows[0].style.icon, '⛔');

    // With selected ticket: shows that ticket's run
    const ticketSections = agents.buildAgentsSections(runs, tickets, null, teamStatus, 't-2');
    assert.strictEqual(ticketSections.length, 1);
    assert.strictEqual(ticketSections[0].title, 'Task 2');

    // Without selected run or ticket: empty (panel prompts user to select a card)
    const allSections = agents.buildAgentsSections(runs, tickets, null, teamStatus);
    assert.strictEqual(allSections.length, 0);

    // Null and missing fields are safely handled
    const nullRows = [
      {
        branch: null,
        repo: null,
        state: null,
        ahead: null,
        files: null,
        agent: null,
      },
      {
        branch: 'feat/nulls',
        repo: '.',
        state: 'sin commits',
        ahead: 0,
        files: [],
        agent: { name: null, kind: null, status: null, question: null, pane: null },
      },
    ];
    const nullSections = agents.buildAgentsSections(
      [{ id: 'run-null', ticket_id: 't-null', state: 'waiting' }],
      [],
      'run-null',
      { 'run-null': nullRows }
    );
    assert.strictEqual(nullSections.length, 1);
    assert.strictEqual(nullSections[0].rows.length, 2);
    assert.strictEqual(nullSections[0].rows[0].agentName, 'bond-agents.agent.fallback');
    assert.strictEqual(nullSections[0].rows[0].aheadLabel, '-');
    assert.strictEqual(nullSections[0].rows[0].filesLabel, '-');
    assert.strictEqual(nullSections[0].rows[0].repoLabel, '-');
    assert.strictEqual(nullSections[0].rows[1].agentName, 'bond-agents.agent.fallback');
    assert.strictEqual(nullSections[0].rows[1].question, null);

    // Hub leader agent formatting:
    const hubLeaderRows = [
      {
        branch: 'plan/hub-test',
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
          question: '¿Proceder con la refactorización?',
          pane: 'w1:p1',
        },
      },
      {
        branch: 'plan/hub-test',
        path: '/workspace/hub/repos/frontend',
        repo: 'frontend',
        state: 'trabajando',
        ahead: 1,
        files: ['app.ts'],
        dirty: 0,
        integrated: false,
        agent: {
          name: 'pi',
          kind: 'pi',
          status: 'working',
          pane: 'w1:p2',
        },
      },
    ];
    const hubLeaderSections = agents.buildAgentsSections(
      [{ id: 'run-hub', ticket_id: 't-hub', state: 'waiting' }],
      [{ id: 't-hub', title: 'Hub task', mode: 'hub' }],
      'run-hub',
      { 'run-hub': hubLeaderRows }
    );
    assert.strictEqual(hubLeaderSections.length, 1);
    assert.strictEqual(hubLeaderSections[0].rows[0].agentName, 'hub leader');
    assert.strictEqual(hubLeaderSections[0].rows[0].repoLabel, 'orquestador');
    assert.strictEqual(hubLeaderSections[0].rows[0].agentStatus, 'en espera');
    assert.strictEqual(hubLeaderSections[0].rows[0].question, '¿Proceder con la refactorización?');
    assert.strictEqual(hubLeaderSections[0].rows[0].style.icon, '⏳');
    assert.strictEqual(hubLeaderSections[0].rows[0].style.label, 'bond-agents.state.waiting');
    assert.strictEqual(hubLeaderSections[0].rows[1].agentName, 'pi');
    assert.strictEqual(hubLeaderSections[0].rows[1].repoLabel, 'frontend');
    assert.strictEqual(hubLeaderSections[0].rows[1].style.icon, '🔄');

    // P2: STATE_STYLES contains arrancando, sin estado, live, and idle
    assert.strictEqual(agents.stateInfo('arrancando').label, 'bond-agents.state.starting');
    assert.strictEqual(agents.stateInfo('arrancando').icon, '🚀');
    assert.strictEqual(agents.stateInfo('sin estado').label, 'bond-agents.state.none');
    assert.strictEqual(agents.stateInfo('sin estado').icon, '•');
    assert.strictEqual(agents.stateInfo('live').label, 'bond-agents.state.live');
    assert.strictEqual(agents.stateInfo('live').icon, '⚡');
    assert.strictEqual(agents.stateInfo('idle').label, 'bond-agents.state.idle');
    assert.strictEqual(agents.stateInfo('idle').icon, '💤');

    // P2: Solo run with in-flight empty teamStatus synthesizes fallback orchestrator row
    const soloFallbackSections = agents.buildAgentsSections(
      [{ id: 'run-solo', ticket_id: 't-solo', state: 'waiting', failure_reason: 'Esperando respuesta: pi', hc_terminal: 'term/1' }],
      [{ id: 't-solo', title: 'Solo Task', agent: 'pi' }],
      'run-solo',
      {}
    );
    assert.strictEqual(soloFallbackSections.length, 1);
    assert.strictEqual(soloFallbackSections[0].rows.length, 1);
    assert.strictEqual(soloFallbackSections[0].rows[0].agentName, 'pi');
    assert.strictEqual(soloFallbackSections[0].rows[0].repoLabel, 'orquestador');
    assert.strictEqual(soloFallbackSections[0].rows[0].agentStatus, 'en espera');
    assert.strictEqual(soloFallbackSections[0].rows[0].question, 'Esperando respuesta: pi');
    assert.strictEqual(soloFallbackSections[0].rows[0].pane, 'term/1');

    // P2: Unlaunched ticket returns 0 rows (Sin equipo de agentes activo only without run)
    const unlaunchedSections = agents.buildAgentsSections(
      [],
      [{ id: 't-unlaunched', title: 'Unlaunched', status: 'ready' }],
      null,
      {},
      't-unlaunched'
    );
    assert.strictEqual(unlaunchedSections.length, 1);
    assert.strictEqual(unlaunchedSections[0].run, null);
    assert.strictEqual(unlaunchedSections[0].rows.length, 0);

    // P4: Delegate terminals reported by GET /runs/:id/terminals appear as rows in the panel
    const runWithDelegates = [{ id: 'run-del', ticket_id: 't-del', state: 'running', hc_machine: 'bond-run-del', hc_terminal: 'bond-run-del/t1' }];
    const ticketDel = [{ id: 't-del', title: 'Delegate Task', agent: 'pi' }];
    const leaderTeamStatus = {
      'run-del': [
        {
          branch: 'feat/delegate',
          path: '/workspace/repo',
          repo: 'orquestador',
          state: 'trabajando',
          ahead: 0,
          files: [],
          agent: { name: 'pi', kind: 'pi', status: 'working', pane: 'bond-run-del/t1' },
        },
      ],
    };

    // Case 1: Without delegates (terminalsByRun has only leader or is empty) -> panel is unchanged
    const sectionsNoDelegates = agents.buildAgentsSections(
      runWithDelegates,
      ticketDel,
      'run-del',
      leaderTeamStatus,
      null,
      { 'run-del': [{ address: 'bond-run-del/t1', name: 'agent', agent: 'pi', state: 'live', where: '/workspace/repo' }] }
    );
    assert.strictEqual(sectionsNoDelegates.length, 1);
    assert.strictEqual(sectionsNoDelegates[0].rows.length, 1, 'Without delegates, only orchestrator row is shown');
    assert.strictEqual(sectionsNoDelegates[0].rows[0].agentName, 'pi');
    assert.strictEqual(sectionsNoDelegates[0].rows[0].isDelegate, undefined);

    // Case 2: With delegate terminal (t2 with agy) + an exited dead terminal (t3)
    const sectionsWithDelegates = agents.buildAgentsSections(
      runWithDelegates,
      ticketDel,
      'run-del',
      leaderTeamStatus,
      null,
      {
        'run-del': [
          { address: 'bond-run-del/t1', name: 'agent', agent: 'pi', state: 'live', where: '/workspace/repo' },
          { address: 'bond-run-del/t2', name: 'agy', agent: 'agy', state: 'live', status: 'working', where: '/workspace/repo' },
          { address: 'bond-run-del/t3', name: 'old-agy', agent: 'agy', state: 'exited', exit_code: 0, where: '/workspace/repo' },
        ],
      }
    );
    assert.strictEqual(sectionsWithDelegates.length, 1);
    assert.strictEqual(sectionsWithDelegates[0].rows.length, 2, 'Must include leader and live delegate, excluding dead terminal');

    const [rowLeader, rowDelegate] = sectionsWithDelegates[0].rows;
    assert.strictEqual(rowLeader.agentName, 'pi');
    assert.strictEqual(rowLeader.pane, 'bond-run-del/t1');

    assert.strictEqual(rowDelegate.agentName, 'agy');
    assert.strictEqual(rowDelegate.isDelegate, true);
    assert.strictEqual(rowDelegate.pane, 'bond-run-del/t2');
    assert.strictEqual(rowDelegate.where, '/workspace/repo');
    assert.strictEqual(rowDelegate.repoLabel, '/workspace/repo');
    assert.strictEqual(rowDelegate.style.label, 'bond-agents.state.working');
  });
});
