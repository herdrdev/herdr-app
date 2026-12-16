// The onboarding dialog end to end against a fake mm: run with
//   node --no-warnings --import ./dev/shims.mjs --test dev/*.test.mjs   (from megamind/mods/mm-onboard)
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { fakeMM, makeCx, team, clock, TOKEN } from "./harness.mjs";
import { host } from "herdr";
import { textOf, find, ids } from "gpui-kit";
import Onboard from "../main.js";

const LABEL = "br.com.ogtecnologia.megamind.mm";
let mm;
beforeEach(() => {
  mm = fakeMM();
  Object.assign(host, { platform: "macos", active: true, home: "/home/ana", shared: {}, overlays: [], closed: [], execs: [], files: {} });
  host.exec = (program, args) => program === "/bin/sh" && args.includes("mm-installed") ? { code: 1, stdout: "" } : { code: 127, stdout: "" };
  clock.t += 3_600_000;
});

async function open() {
  const cx = makeCx(), v = new Onboard();
  v.init({}, cx);
  await cx.settle();
  const text = () => textOf(v.render());
  const click = async (id) => { const n = find(v.render(), id); assert.ok(n?.click, "no button " + id + " in: " + ids(v.render()).join(",")); n.click({}, cx); await cx.settle(); };
  const tick = async (ms = 2000) => { clock.t += ms; await cx.tick(2000); };
  return { v, cx, text, click, tick, has: (id) => Boolean(find(v.render(), id)) };
}

test("mm not installed: download page first, terminal command only on request", async () => {
  mm.file(false);
  const d = await open();
  assert.match(d.text(), /Install Megamind/);
  assert.doesNotMatch(d.text(), /curl|irm/);
  await d.click("mm-download");
  assert.deepEqual(d.cx.opened, ["https://megamind.ogtecnologia.com.br/baixar"]);
  await d.click("mm-terminal");
  assert.match(d.text(), /curl -fsSL https:\/\/megamind\.ogtecnologia\.com\.br\/install\.sh \| sh/);
  // Installed and started meanwhile: the screen continues on its own.
  mm.file(true);
  await d.tick();
  assert.match(d.text(), /Entrar no Megamind/);
});

test("could not tell whether mm is installed: no false 'not installed'", async () => {
  mm.file(false);
  host.exec = () => ({ code: 2, stdout: "" });
  const d = await open();
  assert.match(d.text(), /Looking for Megamind/);
  assert.doesNotMatch(d.text(), /Install Megamind/);
});

test("installed but stopped (stale api.json): start it, without a reinstall", async () => {
  mm.up = false;
  host.exec = (program, args) => {
    if (program === "/bin/sh") return { code: 0, stdout: "" };
    if (program === "/usr/bin/id") return { code: 0, stdout: "501\n" };
    if (program === "/bin/launchctl") return { code: 0, stdout: "" };
    return { code: 127, stdout: "" };
  };
  host.files["/home/ana/Library/LaunchAgents/" + LABEL + ".plist"] = "<plist/>";
  const d = await open();
  assert.match(d.text(), /Megamind isn't running/);
  assert.doesNotMatch(d.text(), /Install Megamind/);
  assert.ok(d.has("mm-start"));
  await d.click("mm-start");
  assert.deepEqual(host.execs.filter(([p]) => p === "/bin/launchctl"), [["/bin/launchctl", "kickstart", "gui/501/" + LABEL]]); // no -k: a running one is left alone
  assert.match(d.text(), /Starting Megamind/);
  mm.up = true;
  await d.tick();
  assert.match(d.text(), /Entrar no Megamind/);
});

test("start fails or no service registered: says so and offers the download", async () => {
  mm.file(false);
  host.exec = (program) => program === "/bin/sh" ? { code: 0, stdout: "" } : { code: 127, stdout: "" };
  const d = await open();
  await d.click("mm-start"); // no LaunchAgent plist
  assert.match(d.text(), /isn't registered/);
  assert.ok(!d.has("mm-start"));
  await d.click("mm-download");
  assert.equal(d.cx.opened.at(-1), "https://megamind.ogtecnologia.com.br/baixar");
  // Still not answering after the wait: not a success either.
  host.files["/home/ana/Library/LaunchAgents/" + LABEL + ".plist"] = "<plist/>";
  host.exec = (program, args) => program === "/bin/sh" ? { code: 0, stdout: "" } : program === "/usr/bin/id" ? { code: 0, stdout: "501" } : { code: 0, stdout: "" };
  const e = await open();
  await e.click("mm-start");
  assert.match(e.text(), /Starting Megamind/);
  await e.tick(31000);
  assert.match(e.text(), /didn't start/);
});

test("Windows: start uses the installer's task, never the terminal", async () => {
  host.platform = "windows";
  mm.up = false;
  const scripts = [];
  host.exec = (program, args) => { if (program === "powershell.exe") scripts.push(args.at(-1)); return { code: 0, stdout: "" }; };
  const d = await open();
  assert.match(d.text(), /isn't running/);
  await d.click("mm-start");
  assert.match(scripts.at(-1), /Start-ScheduledTask -TaskName 'Megamind mm'/);
  assert.match(scripts.at(-1), /daemon\.vbs/);
});

test("mm answers with an error: an API problem, not a missing install or a sign-in", async () => {
  mm.statusCode = 500;
  const d = await open();
  assert.match(d.text(), /Megamind had a problem/);
  assert.doesNotMatch(d.text(), /Install|Entrar/);
  mm.statusCode = 200;
  await d.click("mm-retry");
  assert.match(d.text(), /Entrar no Megamind/);
});

test("sign-in: browser, waiting, failure; a site sign-out names the account", async () => {
  const d = await open();
  await d.click("mm-login");
  assert.equal(mm.count("POST /v1/account/login"), 1);
  assert.match(d.text(), /Termine a entrada no navegador/);
  mm.status.login = { state: "failed", error: "access denied (token=abc123)" };
  await d.tick();
  assert.match(d.text(), /access denied/);
  assert.doesNotMatch(d.text(), /abc123/);
  mm.status = { ...mm.status, login: { state: "idle" }, account: { id: "acct-1", email: "ana@example.test" } };
  await d.tick();
  assert.match(d.text(), /Conta Megamind desconectada \(ana@example\.test\)/);
});

test("signed in without a team: personal use, invites in the browser, team shows up after the invite", async () => {
  mm.signIn();
  const d = await open();
  assert.match(d.text(), /You're signed in/);
  assert.match(d.text(), /ana@example\.test isn't on a team yet/);
  assert.equal(mm.count("POST /v1/sync"), 1); // first look asks mm to sync
  assert.equal(mm.count("GET /v1/onboard"), 0); // no project scan without a team
  await d.click("mm-invites");
  assert.deepEqual(d.cx.opened, ["https://site.test/app#convites"]);
  assert.ok(d.cx.opened.every((u) => !u.includes("ana@") && !u.includes(TOKEN)));
  // In the browser: the invite is accepted; mm's cache does not know it yet.
  host.active = false;
  await d.tick();
  mm.companies = [team("aurora", { directory_state: "pending" })];
  host.active = true;
  const before = mm.count("POST /v1/sync");
  await d.tick();
  assert.equal(mm.count("POST /v1/sync"), before + 1, "back from the browser syncs");
  assert.match(d.text(), /Aurora/);
  assert.match(d.text(), /Joining/);
  assert.match(d.text(), /Invite accepted/);
  assert.ok(!d.has("mm-continue"), "no success while the team is joining");
  // Connected later (mm's own loop): read from the cache on the next tick.
  mm.companies = [team("aurora", { directory_state: "ready", enrolled: true })];
  await d.tick();
  assert.match(d.text(), /Registered/);
  assert.ok(d.has("mm-continue"));
});

test("'Start with my projects' closes as personal", async () => {
  mm.signIn();
  const d = await open();
  await d.click("mm-personal");
  assert.equal(host.shared["mm.onboard"].outcome, "personal");
  assert.deepEqual(host.closed, ["o1"]);
});

test("several teams: each its own state; blocked ones link to their page; ready ones continue", async () => {
  mm.signIn();
  mm.companies = [
    team("aurora", { enrolled: true }),
    team("lume", { directory_state: "link_required", sync_error: "exchange: 409 link_required Bearer zz-secret" }),
    team("norte", { sync_error: "device exchange: 403 not_a_member" }), // older mm, no directory_state
    team("sul", { directory_state: "failed" }),
  ];
  const d = await open();
  const text = d.text();
  assert.match(text, /Registered with 1 of 4 teams/);
  assert.match(text, /Aurora Registered/);
  assert.match(text, /Lume Needs review/);
  assert.match(text, /Norte Not connected/);
  assert.match(text, /403 not_a_member/);
  assert.match(text, /Sul Not connected/);
  assert.doesNotMatch(text, /zz-secret/);
  assert.ok(!d.has("site-aurora"));
  await d.click("site-lume");
  assert.equal(d.cx.opened.at(-1), "https://site.test/companies/lume");
  assert.ok(d.has("mm-continue"));
  // Continue scans only the connected team's projects.
  mm.plan = { companies: [
    { slug: "aurora", name: "Aurora", matched: [{ project_id: "site", title: "Site", folder: "/w/site", by: "repo" }] },
    { slug: "lume", name: "Lume", matched: [{ project_id: "x", title: "X", folder: "/w/x", by: "repo" }] },
  ] };
  await d.click("mm-continue");
  assert.match(d.text(), /Site/);
  assert.doesNotMatch(d.text(), /\bX\b/);
});

test("no team connected yet: no Continue, Check again is the main action and is spaced", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { directory_state: "pending" })];
  const d = await open();
  assert.match(d.text(), /aren't connected yet/);
  assert.ok(!d.has("mm-continue"));
  const syncs = mm.count("POST /v1/sync");
  await d.click("mm-check"); // right after the first sync: within the click gap, only a read
  assert.equal(mm.count("POST /v1/sync"), syncs);
  clock.t += 5000;
  await d.click("mm-check");
  assert.equal(mm.count("POST /v1/sync"), syncs + 1);
  // Plain ticks read mm's cache; they never sync by themselves.
  for (let i = 0; i < 10; i++) await d.tick();
  assert.equal(mm.count("POST /v1/sync"), syncs + 1);
  assert.ok(mm.count("GET /v1/companies") >= 10);
});

test("a sync that fails for one team keeps the others and shows the cause", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true }), team("lume", { sync_error: "exchange assertion: 403 not_a_member" })];
  mm.sync = () => ({ code: 502 });
  const d = await open();
  assert.match(d.text(), /Aurora Registered/);
  assert.match(d.text(), /Lume Not connected/);
  assert.doesNotMatch(d.text(), /Couldn't reach/);
});

test("site unreachable: last known state, said plainly", async () => {
  mm.signIn();
  mm.sync = () => ({ code: 502, body: { error: "sync_failed", message: "dial tcp: timeout" } });
  const d = await open();
  assert.match(d.text(), /Couldn't reach the Megamind site/);
});

test("every team connected at the first look: straight to the projects, as before", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true, directory_state: "ready" })];
  mm.plan = { companies: [{ slug: "aurora", name: "Aurora", matched: [{ project_id: "site", title: "Site", folder: "/w/site", by: "repo" }],
    missing: [{ project_id: "api", title: "API", target: "/w/api", clone_url: "https://git.test/api.git" }] }] };
  const d = await open();
  assert.match(d.text(), /Projects on this computer/);
  assert.equal(mm.count("GET /v1/onboard/plan?dry_run=true"), 1);
  assert.equal(mm.count("POST /v1/onboard/apply"), 0, "nothing is registered before the person confirms");
});

test("project setup reports failures instead of 'set up'", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true })];
  mm.plan = { companies: [{ slug: "aurora", name: "Aurora", matched: [
    { project_id: "site", title: "Site", folder: "/w/site", by: "repo" }, { project_id: "docs", title: "Docs", folder: "/w/docs", by: "repo" }] }] };
  mm.apply = { applied: ["aurora/site"], failed: [{ project_id: "aurora/docs", error: "folder is not a git repository" }] };
  const d = await open();
  await d.click("setup-go");
  assert.deepEqual(mm.applied.accept.sort(), ["aurora/docs", "aurora/site"]);
  assert.match(d.text(), /Some projects weren't set up/);
  assert.match(d.text(), /1 of 2 ready/);
  assert.match(d.text(), /not a git repository/);
  assert.doesNotMatch(d.text(), /Projects set up/);
  mm.apply = { applied: [], failed: [] }; // mm confirmed nothing
  const e = await open();
  await e.click("setup-go");
  assert.match(e.text(), /Projects weren't set up/);
  assert.match(e.text(), /did not confirm/);
});

test("a plan that fails while a team joins explains it and goes back to the teams", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true }), team("lume", { directory_state: "pending" })];
  mm.plan = () => ({ ok: false, status: 502, json: async () => ({ error: "catalog_failed" }) });
  const d = await open();
  await d.click("mm-continue");
  assert.match(d.text(), /once all your teams are connected/);
  await d.click("setup-back");
  assert.match(d.text(), /Your teams/);
});

test("nothing secret reaches the screen", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { sync_error: "POST https://hub.test/api/enroll?token=" + TOKEN + " failed" })];
  const d = await open();
  assert.doesNotMatch(d.text(), new RegExp(TOKEN));
  assert.match(d.text(), /hub\.test/);
});

test("right after the browser sign-in, the teams are synced before 'no team' is said", async () => {
  const d = await open();
  await d.click("mm-login");
  host.shared["mm.sync"] = { at: clock.t }; // another mod synced a moment ago
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: false })];
  clock.t += 4000;
  await d.tick();
  assert.ok(mm.count("POST /v1/sync") >= 1);
  assert.match(d.text(), /Aurora/);
});


for (const status of [401, 403, 404, 405, 503]) test(`site /app unavailable (${status}): keep invitation links and Check again usable`, async () => {
  mm.signIn(); mm.siteCode = status;
  const d = await open();
  await d.click("mm-invites");
  assert.equal(d.cx.opened.length, 0);
  assert.match(d.text(), /invitation link in your email/);
  assert.ok(d.has("mm-check") && d.has("mm-personal"));
});

test("the permissions guide is optional, macOS only and does not block sign-in", async () => {
  const d = await open();
  await d.click("mm-mac-access");
  assert.match(d.text(), /Couldn’t open the guide/);
  assert.ok(d.has("mm-login"));
  host.platform = "windows";
  assert.ok(!d.has("mm-mac-access"));
  host.platform = "linux";
  assert.ok(!d.has("mm-mac-access"));
});

test("two quick clicks start only one browser login", async () => {
  const d = await open();
  const button = find(d.v.render(), "mm-login");
  button.click({}, d.cx); button.click({}, d.cx);
  await d.cx.settle();
  assert.equal(mm.count("POST /v1/account/login"), 1);
});
