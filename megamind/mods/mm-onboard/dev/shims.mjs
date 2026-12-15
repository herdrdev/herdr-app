// Node stand-ins for the Herdr host modules (herdr, gpui-kit, gpui-base), so the mod tests run the
// mods' own code: node --import ./dev/shims.mjs --test dev/*.test.mjs. Nothing real is read or run.
import { register } from "node:module";
register("data:text/javascript," + encodeURIComponent(`
const shim = { herdr: "herdr-shim.mjs", "gpui-kit": "gpui-shim.mjs", "gpui-base": "gpui-shim.mjs" };
export async function resolve(spec, ctx, next) {
  if (shim[spec]) return { url: new URL(shim[spec], ${JSON.stringify(import.meta.url)}).href, shortCircuit: true };
  return next(spec, ctx);
}`));
const store = new Map();
globalThis.localStorage = { getItem: (k) => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)) };
