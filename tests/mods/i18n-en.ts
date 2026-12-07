// Bond's English texts for Node tests of pure models (they cannot import herdr's `t`): the
// same lookup as src/i18n.rs (`<namespace>.<key>`, `{name}` variables, `_one`/`_other` by
// a numeric `count`; a missing text is its key).
import fs from 'node:fs';
import path from 'node:path';

const dir = path.join(import.meta.dirname, '..', '..', 'defaults', 'i18n', 'en');
const texts: Record<string, string> = {};
for (const file of fs.readdirSync(dir).filter((f) => f.endsWith('.json'))) {
  const ns = file.replace(/\.json$/, '');
  for (const [k, v] of Object.entries(JSON.parse(fs.readFileSync(path.join(dir, file), 'utf8')))) texts[`${ns}.${k}`] = String(v);
}

export function enT(key: string, vars: Record<string, unknown> = {}): string {
  const count = typeof vars?.count === 'number' ? vars.count : null;
  const text = (count !== null ? texts[`${key}_${count === 1 ? 'one' : 'other'}`] : undefined) ?? texts[key] ?? key;
  return text.replace(/\{(\w+)\}/g, (m, n) => (vars && n in vars && vars[n] !== null && vars[n] !== undefined ? String(vars[n]) : m));
}
