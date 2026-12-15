// A fake local mm (its HTTP API behind a replaced fetch, its api.json in a temporary MEGAMIND_HOME),
// a fake GPUI context and a test clock. Fictional data only; never the real ~/.config/megamind.
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

process.env.MEGAMIND_HOME = mkdtempSync(join(tmpdir(), "mm-onboard-test-"));
mkdirSync(join(process.env.MEGAMIND_HOME, "mm"), { recursive: true });
const API = join(process.env.MEGAMIND_HOME, "mm", "api.json");
export const TOKEN = "local-test-token";

export const clock = { t: 1_800_000_000_000 };
Date.now = () => clock.t;

const json = (status, body) => ({ ok: status >= 200 && status < 300, status, json: async () => body });

export function fakeMM() {
  const mm = {
    up: true, // false: api.json points at nothing (connection refused)
    statusCode: 200,
    status: { signed_in: false, site: "https://site.test", login: { state: "idle" }, account: null },
    companies: [],
    sync: null, // () => { code, body } when a POST /v1/sync should fail or change things
    projects: {},
    plan: { companies: [] },
    apply: { applied: [], failed: [] },
    calls: [],
    count: (prefix) => mm.calls.filter((c) => c.startsWith(prefix)).length,
    file(on = true) { if (on) writeFileSync(API, JSON.stringify({ url: "http://127.0.0.1:45999", token: TOKEN })); else rmSync(API, { force: true }); },
    signIn(email = "ana@example.test") { mm.status = { ...mm.status, signed_in: true, account: { id: "acct-1", email, name: "Ana" }, login: { state: "done" } }; },
  };
  mm.file(true);
  globalThis.fetch = async (url, init = {}) => {
    if (!mm.up) throw new TypeError("fetch failed");
    const u = new URL(url), method = init.method ?? "GET", path = u.pathname + u.search;
    mm.calls.push(method + " " + path);
    if (u.origin === "https://site.test" && method === "HEAD" && !init.headers) return json(mm.siteCode ?? 200, {});
    if (init.headers?.Authorization !== "Bearer " + TOKEN) return json(401, { error: "unauthorized" });
    if (path === "/v1/status") return mm.statusCode === 200 ? json(200, mm.status) : json(mm.statusCode, { error: "internal", message: "boom" });
    if (method === "GET" && path === "/v1/companies") return json(200, mm.companies);
    if (method === "POST" && path === "/v1/sync") {
      const r = mm.sync?.() ?? { code: 200 };
      return r.code === 200 ? json(200, mm.companies) : json(r.code, r.body ?? { error: "sync_failed", message: "a: failed" });
    }
    if (method === "POST" && path === "/v1/account/login") { mm.status.login = { state: "pending" }; return json(202, { authorize_url: "https://site.test/authorize?x" }); }
    if (path === "/v1/local/sessions") return json(200, { items: [] });
    let m = /^\/v1\/companies\/([^/]+)\/projects$/.exec(path);
    if (m) return json(200, mm.projects[m[1]] ?? []);
    if (/^\/v1\/companies\/[^/]+\/spaces$/.test(path)) return json(200, { items: [] });
    if (path === "/v1/onboard/plan?dry_run=true") return typeof mm.plan === "function" ? mm.plan() : json(200, mm.plan);
    if (path === "/v1/onboard/plan") return json(200, { ...mm.plan, plan_id: "plan-1" });
    if (path === "/v1/onboard/apply") { mm.applied = JSON.parse(init.body); return json(200, mm.apply); }
    return json(404, { error: "not_found" });
  };
  return mm;
}

export function makeCx() {
  const tasks = [], timers = [];
  const cx = {
    opened: [], clipboard: null,
    notify() {},
    spawn(f) { const p = Promise.resolve().then(() => f(cx)); tasks.push(p); return p; },
    timer: { after(_ms, f) { cx.spawn(f); }, every(ms, f) { timers.push([ms, f]); } },
    open_url(u) { cx.opened.push(u); },
    write_to_clipboard(t) { cx.clipboard = t; },
    async settle() {
      for (let i = 0; i < 100; i++) {
        const n = tasks.length;
        await Promise.allSettled(tasks);
        await new Promise((r) => setTimeout(r, 0));
        if (tasks.length === n) return;
      }
    },
    async tick(ms) { for (const [every, f] of timers) if (every === ms) f(cx); await cx.settle(); },
  };
  return cx;
}

// Team fixtures: what GET /v1/companies may send (directory_state only from a newer mm).
export const team = (slug, extra = {}) => ({ slug, name: slug[0].toUpperCase() + slug.slice(1), role: "creator", enrolled: false, projects: {}, ...extra });
