// Unit tests of entry.js: diagnosis, team states, sync spacing, follow-up schedule, scrubbing, URLs.
import { test } from "node:test";
import assert from "node:assert/strict";
import { siteUrl, scrub, teamState, diagnose, TeamSync, FollowUp, FOLLOW_UP, SYNC_GAP, MANUAL_GAP, syncNote, installCommand, PAGES, SITE } from "../entry.js";

test("site pages come from mm's site, only https (or http on this computer)", () => {
  assert.equal(siteUrl({ site: "https://other.test/some/path?x=1" }, PAGES.home), "https://other.test/app#convites");
  assert.equal(siteUrl({ site: "http://127.0.0.1:8080" }, PAGES.download), "http://127.0.0.1:8080/baixar");
  assert.equal(siteUrl({ site: "http://evil.test" }, "/"), SITE + "/");
  assert.equal(siteUrl({ site: "javascript:alert(1)" }, "/"), SITE + "/");
  assert.equal(siteUrl({ site: "https://user:pw@x.test" }, "/"), SITE + "/");
  assert.equal(siteUrl(null, PAGES.team("a b/c")), SITE + "/companies/a%20b%2Fc");
  assert.match(installCommand("windows", null), /^irm https:\/\/megamind\.ogtecnologia\.com\.br\/install\.ps1 \| iex$/);
  assert.match(installCommand("macos", { site: "https://s.test" }), /^curl -fsSL https:\/\/s\.test\/install\.sh \| sh$/);
});

test("scrub keeps the cause and drops secrets, long ids and URL paths", () => {
  const s = scrub("device exchange: POST https://hub.test/api/x?code=abc: 403 not_a_member; Bearer abcdef token=zzz " + "a".repeat(40));
  assert.match(s, /403 not_a_member/);
  assert.match(s, /hub\.test/);
  assert.doesNotMatch(s, /code=abc|abcdef|zzz|aaaaaaaaaa|\/api\/x/);
  assert.equal(scrub("x".repeat(500)).length <= 160, true);
  assert.equal(scrub(undefined), "");
});

test("team state: directory_state first when it blocks, enrolled and sync_error for older mm", () => {
  const st = (c) => teamState({ slug: "a", ...c }).state;
  // older mm: no directory_state
  assert.equal(st({ enrolled: true }), "ready");
  assert.equal(teamState({ enrolled: true }).label, "Registered");
  assert.equal(teamState({ enrolled: true, stream: "denied" }).usable, false);
  assert.equal(teamState({ enrolled: true, stream: "sse" }).label, "Connected");
  assert.equal(teamState({ enrolled: false, stream: "sse" }).live, false);
  assert.equal(st({ enrolled: false }), "connecting");
  assert.equal(st({ enrolled: false, sync_error: "exchange: 403 not_a_member" }), "error");
  // newer mm
  assert.equal(st({ enrolled: false, directory_state: "pending" }), "pending");
  assert.equal(st({ enrolled: false, directory_state: "link_required", sync_error: "409 link_required" }), "link_required");
  assert.equal(st({ enrolled: true, directory_state: "link_required" }), "link_required");
  assert.equal(st({ enrolled: false, directory_state: "failed" }), "failed");
  assert.equal(st({ enrolled: true, directory_state: "pending" }), "ready"); // a working device stays usable
  assert.equal(st({ enrolled: false, directory_state: "ready" }), "connecting"); // directory ready, device not yet
  assert.equal(st({ enrolled: false, directory_state: "ready", sync_error: "x" }), "error");
  assert.equal(st({ enrolled: true, directory_state: "something-new" }), "ready"); // unknown values are ignored
  const t = teamState({ slug: "a", name: "Aurora", enrolled: false, directory_state: "link_required", sync_error: "Bearer s3cr3t" });
  assert.equal(t.usable, false);
  assert.equal(t.tone, "blocked");
  assert.match(t.detail, /admin/);
  assert.doesNotMatch(t.error, /s3cr3t/);
  assert.equal(teamState({ slug: "a", enrolled: true, sync_error: "old" }).error, ""); // no stale error on a ready team
});

test("diagnosis separates missing, stopped, API errors and the sign-in", () => {
  const http = (status) => Object.assign(Error("mm could not finish /v1/status (" + status + ")."), { status });
  assert.equal(diagnose({ api: null, installed: false }).kind, "missing");
  assert.equal(diagnose({ api: null, installed: true }).kind, "stopped");
  assert.equal(diagnose({ api: null, installed: null }).kind, "checking"); // could not tell: no false "missing"
  assert.equal(diagnose({ api: null, installed: true, starting: true }).kind, "starting");
  assert.equal(diagnose({ api: {}, statusError: new TypeError("fetch failed"), installed: true }).kind, "stopped"); // stale api.json
  assert.equal(diagnose({ api: {}, statusError: new TypeError("fetch failed"), installed: false }).kind, "missing");
  assert.equal(diagnose({ api: {}, statusError: http(500) }).kind, "api_error");
  assert.equal(diagnose({ api: {}, statusError: http(401) }).kind, "api_error");
  assert.equal(diagnose({ apiError: Error("Invalid local mm address.") }).kind, "api_error");
  assert.equal(diagnose({ api: {}, status: { signed_in: false, login: { state: "idle" } } }).kind, "signed_out");
  assert.equal(diagnose({ api: {}, status: { signed_in: false, login: { state: "pending" } } }).kind, "login_pending");
  const failed = diagnose({ api: {}, status: { signed_in: false, login: { state: "failed", error: "denied token=abc" } } });
  assert.equal(failed.kind, "login_failed");
  assert.doesNotMatch(failed.detail, /abc/);
  const out = diagnose({ api: {}, status: { signed_in: false, account: { email: "ana@example.test" } } });
  assert.deepEqual([out.kind, out.email], ["signed_out", "ana@example.test"]);
  const ok = diagnose({ api: {}, status: { signed_in: true, account: { id: "acct", email: "ana@example.test" } } });
  assert.deepEqual([ok.kind, ok.account], ["signed_in", "acct"]);
});

function syncer(over = {}) {
  const calls = [], state = { at: 0, now: 1_000_000 };
  const s = new TeamSync({
    call: async (method, path) => { calls.push(method + " " + path); if (over[method]) return over[method](); return [{ slug: "a" }]; },
    now: () => state.now, last: () => state.at, mark: (at) => { state.at = at; },
  });
  return { s, calls, state };
}

test("sync is spaced: automatic by SYNC_GAP, a click by MANUAL_GAP, reads in between", async () => {
  const { s, calls, state } = syncer();
  assert.equal((await s.refresh()).synced, true);
  state.now += 1000;
  assert.equal((await s.refresh()).synced, false); // within the gap: only the cached read
  assert.equal((await s.refresh({ manual: true })).synced, false);
  state.now += MANUAL_GAP;
  assert.equal((await s.refresh({ manual: true })).synced, true);
  state.now += SYNC_GAP - 1;
  assert.equal((await s.refresh()).synced, false);
  state.now += 1;
  assert.equal((await s.refresh()).synced, true);
  assert.deepEqual(calls, ["POST /v1/sync", "GET /v1/companies", "GET /v1/companies", "POST /v1/sync", "GET /v1/companies", "POST /v1/sync"]);
  state.at = state.now + 3_600_000; // a clock set back never blocks
  assert.equal((await s.refresh()).synced, true);
});

test("concurrent refreshes share one request", async () => {
  const { s, calls } = syncer();
  const [a, b] = await Promise.all([s.refresh(), s.refresh({ manual: true })]);
  assert.equal(a, b);
  assert.deepEqual(calls, ["POST /v1/sync"]);
});

test("a failed sync still reads every team; an older mm without /v1/sync only reads", async () => {
  const err = (status) => () => { throw Object.assign(Error("x"), { status }); };
  let { s, calls } = syncer({ POST: err(502) });
  let r = await s.refresh();
  assert.equal(r.synced, true);
  assert.equal(r.error.status, 502);
  assert.deepEqual(r.companies, [{ slug: "a" }]);
  assert.deepEqual(calls, ["POST /v1/sync", "GET /v1/companies"]);
  ({ s, calls } = syncer({ POST: err(404) }));
  r = await s.refresh();
  assert.equal(r.synced, false);
  assert.equal(r.error, undefined);
  ({ s } = syncer({ POST: err(401) }));
  await assert.rejects(s.refresh(), (e) => e.status === 401);
  ({ s } = syncer({ POST: () => { throw new TypeError("fetch failed"); }, GET: () => { throw new TypeError("fetch failed"); } }));
  await assert.rejects(s.refresh());
});

test("follow-up: back in the window syncs now, then a widening schedule that ends", () => {
  let now = 0;
  const f = new FollowUp(() => now);
  assert.equal(f.tick(true), null); // not started
  f.start();
  assert.equal(f.tick(true), null);
  assert.equal(f.tick(false), null); // in the browser
  assert.equal(f.tick(true), "manual"); // back
  assert.equal(f.tick(true), null);
  let autos = 0;
  for (now = 0; now < 30 * 60000; now += 1000) if (f.tick(true) === "auto") autos++;
  assert.equal(autos, FOLLOW_UP.length);
  assert.equal(f.active, false);
  f.start(); f.stop();
  assert.equal(f.tick(false), null);
});

test("sync note only when no team explains the failure", () => {
  const ready = teamState({ slug: "a", enrolled: true }), bad = teamState({ slug: "b", sync_error: "x" });
  assert.equal(syncNote(null, [ready]), "");
  assert.match(syncNote(Error("x"), [ready]), /Couldn't reach/);
  assert.match(syncNote(Error("x"), []), /Couldn't reach/);
  assert.equal(syncNote(Error("x"), [ready, bad]), "");
});

test("shared files stay byte-identical across the mods that copy them", async () => {
  const { readFile } = await import("node:fs/promises");
  const read = (mod, file) => readFile(new URL(`../../${mod}/${file}`, import.meta.url), "utf8");
  for (const file of ["entry.js", "local.js"]) assert.equal(await read("mm-projects", file), await read("mm-onboard", file), file);
  for (const mod of ["mm-projects", "mm-new-space"]) assert.equal(await read(mod, "mm.js"), await read("mm-onboard", "mm.js"), mod + "/mm.js");
});
