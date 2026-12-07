// «Hay versión nueva» in the status bar and the commands Ajustes launches (update, diagnose).
import { describe, it } from 'node:test';
import assert from 'node:assert';
import fs from 'node:fs';
import path from 'node:path';

const mods = path.join(import.meta.dirname, '..', '..', 'defaults', 'mods');
// bond-status texts in English, from its catalog (the mod gets them from herdr's `t`).
const statusEn = JSON.parse(fs.readFileSync(path.join(import.meta.dirname, '..', '..', 'defaults', 'i18n', 'en', 'bond-status.json'), 'utf8'));
const tr = (key: string, vars: Record<string, string | number> = {}) =>
  String(statusEn[key] ?? key).replace(/\{(\w+)\}/g, (m, n) => (n in vars ? String(vars[n]) : m));

describe('update notice and bond-app commands from the app', () => {
  it('the status bar says what is newer, and nothing when all is up to date', async () => {
    const m: any = await import(path.join(mods, 'bond-status', 'model.js'));
    const pkg = (installed: string, latest: string, update: boolean) => ({ installed, latest, update });
    assert.strictEqual(m.updateNotice(null, tr), null);
    assert.strictEqual(m.updateNotice({ available: false, bond_app: pkg('0.3.0', '0.3.0', false), bond: pkg('1.17.0', '1.17.0', false) }, tr), null);
    assert.strictEqual(m.updateNotice({ available: true, bond_app: pkg('0.3.0', '0.3.1', true), bond: pkg('1.17.0', '1.17.0', false) }, tr).text, 'bond-app 0.3.1 available: update');
    assert.strictEqual(m.updateNotice({ available: true, bond_app: pkg('0.3.0', '0.3.1', true), bond: pkg('1.17.0', '1.18.0', true) }, tr).text, 'bond-app 0.3.1 and bond 1.18.0 available: update');
    assert.strictEqual(m.updateNotice({ available: true, bond_app: pkg('0.3.1', '0.3.1', false), bond: pkg('1.17.0', '1.18.0', true) }).text, 'update.bond', 'without a translator: the key');
  });

  it('update and diagnose run with the bond-app that starts the orchestrator, in a shell that stays open', async () => {
    // api.js imports herdr (only inside the app): load it with a stand-in for herdr and config.js.
    const src = fs.readFileSync(path.join(mods, 'bond-settings', 'api.js'), 'utf8')
      .replace(/^import \{[^}]*\} from "herdr";$/m, 'const readTextFile = () => ""; const home = () => "/h"; const hc = () => null; const language = () => "en"; const tr = (k) => k;')
      .replace(/^import \{ CONFIG \} from "\.\/config\.js";$/m, 'const CONFIG = { api: "http://127.0.0.1:3000/api/v1", start: ["/usr/bin/node", "/opt/bond-app/bin/bond-app.js", "start", "--port", "3000", "--data-dir", "/d"] };');
    const api: any = await import(`data:text/javascript;base64,${Buffer.from(src).toString('base64')}`);
    const start = api.startCommand();
    const i = start.indexOf('start');
    const prefix = i > 0 ? start.slice(0, i) : ['bond-app'];
    const up = api.updateCommand();
    assert.deepStrictEqual(up.slice(0, 2), ['sh', '-c']);
    assert.match(up[2], /^"\$@"; echo; echo ".*"; exec sh$/);
    assert.deepStrictEqual(up.slice(4), [...prefix, 'update']);
    const issue = api.diagnoseCommand(true);
    assert.deepStrictEqual(issue.slice(4, 4 + prefix.length + 1), [...prefix, 'diagnose']);
    assert.strictEqual(issue.at(-1), '--issue');
    assert.deepStrictEqual(issue.slice(-3, -1), ['--data-dir', '/d'], 'the orchestrator’s data dir');
    assert.ok(!api.diagnoseCommand(false).includes('--issue'));

    // On Windows (win().platform === "windows"), bondAppCommand uses PowerShell instead of sh -c.
    const winSrc = fs.readFileSync(path.join(mods, 'bond-settings', 'api.js'), 'utf8')
      .replace(/^import \{[^}]*\} from "herdr";$/m, 'const readTextFile = () => ""; const home = () => "C:\\\\Users\\\\a"; const hc = () => null; const win = () => ({ platform: "windows" }); const language = () => "en"; const tr = (k) => k;')
      .replace(/^import \{ CONFIG \} from "\.\/config\.js";$/m, 'const CONFIG = { api: "http://127.0.0.1:3000/api/v1", start: ["C:\\\\node.exe", "C:\\\\bond-app.js", "start"] };');
    const winApi: any = await import(`data:text/javascript;base64,${Buffer.from(winSrc).toString('base64')}`);
    const winUp = winApi.updateCommand();
    assert.deepStrictEqual(winUp.slice(0, 4), ['powershell', '-NoProfile', '-NoExit', '-Command']);
    assert.match(winUp[4], /'update'/);
  });
});
