// The Projects sidebar against a fake mm (harness and host shims shared with mm-onboard/dev):
//   node --no-warnings --import ../mm-onboard/dev/shims.mjs --test dev/*.test.mjs   (from megamind/mods/mm-projects)
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { fakeMM, makeCx, team, clock } from "../../mm-onboard/dev/harness.mjs";
import { host } from "herdr";
import { textOf, find, ids } from "gpui-kit";
import Projects from "../main.js";

let mm;
beforeEach(() => {
  mm = fakeMM();
  Object.assign(host, { platform: "macos", active: true, home: "/home/ana", appHome: "/app", shared: {}, overlays: [], closed: [], execs: [], files: { "/app/data/mm-personal.json": "[]" } });
  host.exec = (program, args) => program === "/bin/sh" && args.includes("mm-installed") ? { code: 1, stdout: "" } : { code: 127, stdout: "" };
  localStorage.setItem("company", "");
  clock.t += 3_600_000;
});

async function open() {
  const cx = makeCx(), v = new Projects();
  v.init({}, cx);
  await cx.settle();
  const node = (id) => find(v.render(cx), id);
  const click = async (id) => { const n = node(id); assert.ok(n?.click, "no " + id + " in " + ids(v.render(cx)).join(",")); n.click({}, cx); await cx.settle(); };
  const tick = async (ms) => { clock.t += ms; await cx.tick(ms); };
  return { v, cx, text: () => textOf(v.render(cx)), node, click, tick };
}

const badge = (chip) => chip.children.length > 1 ? textOf(chip.children.at(-1)) : ""; // body, then the badge if any

test("teams that aren't connected keep their chip and their state; only connected ones are used", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true, directory_state: "ready" }), team("lume", { directory_state: "pending" }),
    team("sul", { directory_state: "link_required" }), team("norte", { sync_error: "403 not_a_member" })];
  mm.projects.aurora = [{ id: "site", title: "Site", folder: "/w/site" }];
  const d = await open();
  for (const slug of ["aurora", "lume", "sul", "norte"]) assert.ok(d.node("c-" + slug), "chip " + slug);
  assert.equal(badge(d.node("c-lume")), "…");
  assert.equal(badge(d.node("c-sul")), "!");
  assert.equal(badge(d.node("c-norte")), "!");
  assert.match(d.node("c-sul").tooltip, /needs review/);
  assert.equal(mm.count("GET /v1/companies/aurora/projects"), 1);
  assert.equal(mm.count("GET /v1/companies/lume/projects") + mm.count("GET /v1/companies/sul/projects"), 0);
  const cat = host.shared["mm.catalog"];
  assert.deepEqual(cat.companies.map((c) => c.slug), ["aurora"]); // what mm-space / mm-new-space call
  assert.deepEqual(cat.teams.map((c) => c.slug + ":" + c.state), ["aurora:ready", "lume:pending", "sul:link_required", "norte:error"]);
  assert.match(d.text(), /Site/);
});

test("a joining team says so and can be checked again (spaced); a blocked one opens its page and syncs on return", async () => {
  mm.signIn();
  mm.companies = [team("lume", { directory_state: "pending" }), team("sul", { directory_state: "link_required" })];
  const d = await open();
  await d.click("c-lume");
  assert.match(d.text(), /Lume Joining/);
  assert.match(d.text(), /Invite accepted/);
  assert.ok(!d.node("team-site"));
  const syncs = mm.count("POST /v1/sync");
  await d.click("team-check");
  assert.equal(mm.count("POST /v1/sync"), syncs + 1);
  await d.click("team-check"); // a second click right away only reads
  assert.equal(mm.count("POST /v1/sync"), syncs + 1);
  await d.click("c-sul");
  assert.match(d.text(), /Sul Needs review/);
  await d.click("team-site");
  assert.equal(d.cx.opened.at(-1), "https://site.test/companies/sul");
  host.active = false;
  await d.tick(2000);
  mm.companies = [team("lume", { directory_state: "pending" }), team("sul", { enrolled: true, directory_state: "ready" })];
  host.active = true;
  const before = mm.count("POST /v1/sync");
  await d.tick(2000);
  assert.equal(mm.count("POST /v1/sync"), before + 1, "back from the browser");
  assert.ok(!d.node("team-sul"));
  assert.equal(badge(d.node("c-sul")), "");
});

test("the 15 s refresh only reads mm's cache", async () => {
  mm.signIn();
  mm.companies = [team("lume", { directory_state: "pending" })];
  const d = await open();
  for (let i = 0; i < 8; i++) await d.tick(15000);
  assert.equal(mm.count("POST /v1/sync"), 0);
  assert.ok(mm.count("GET /v1/companies") >= 9);
});

test("signed in without a team: Personal, with a way to join a team", async () => {
  mm.signIn();
  const d = await open();
  assert.ok(d.node("mm-join"));
  assert.ok(d.node("mm-add"));
  await d.click("mm-join");
  assert.equal(host.overlays.at(-1).mod, "mm-onboard");
});

test("onboarding closed with 'Start with my projects' selects Personal", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true })];
  const d = await open();
  assert.ok(!d.node("mm-add"));
  host.shared["mm.onboard"] = { outcome: "personal", at: clock.t };
  await d.tick(15000);
  assert.ok(d.node("mm-add"));
});

test("callouts tell missing, stopped, API error and signed out apart", async () => {
  mm.file(false);
  let d = await open();
  assert.match(d.text(), /Install Megamind/);
  assert.equal(host.overlays.length, 1, "opens the onboarding once");
  await d.tick(15000);
  assert.equal(host.overlays.length, 1);

  host.overlays = [];
  mm.file(true); mm.up = false;
  host.exec = () => ({ code: 0, stdout: "" });
  d = await open();
  assert.match(d.text(), /Megamind isn't running/);
  assert.doesNotMatch(d.text(), /Install/);

  host.overlays = [];
  mm.up = true; mm.statusCode = 503;
  d = await open();
  assert.match(d.text(), /Megamind had a problem/);
  assert.equal(host.overlays.length, 0, "an API error doesn't pop the dialog by itself");

  mm.statusCode = 200;
  mm.status = { ...mm.status, signed_in: false, account: { id: "a", email: "ana@example.test" } };
  d = await open();
  assert.match(d.text(), /Sign in again as ana@example\.test/);
  await d.click("mm-signin");
  assert.equal(host.overlays.at(-1).mod, "mm-onboard");
});

test("signed out after being signed in: the teams go, the note asks to sign in again", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true })];
  const d = await open();
  assert.ok(d.node("c-aurora"));
  mm.status = { ...mm.status, signed_in: false };
  await d.tick(15000);
  assert.ok(!d.node("c-aurora"));
  assert.match(d.text(), /Sign in again as ana@example\.test/);
  // mm stopping keeps the last known teams under its note.
  mm.status = { ...mm.status, signed_in: true };
  await d.tick(15000);
  mm.up = false;
  host.exec = () => ({ code: 0, stdout: "" });
  await d.tick(15000);
  assert.ok(d.node("c-aurora"));
  assert.match(d.text(), /Megamind isn't running/);
});
