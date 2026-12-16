// The Projects sidebar against a fake mm (harness and host shims shared with mm-onboard/dev):
//   node --no-warnings --import ../mm-onboard/dev/shims.mjs --test dev/*.test.mjs   (from megamind/mods/mm-projects)
import { test, beforeEach } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fakeMM, makeCx, team, clock } from "../../mm-onboard/dev/harness.mjs";
import { host } from "herdr";
import { textOf, find, ids } from "gpui-kit";
import Projects from "../main.js";

let mm;
beforeEach(() => {
  mm = fakeMM();
  Object.assign(host, { props: {}, layout: null, runs: [], platform: "macos", active: true, home: "/home/ana", appHome: "/app", shared: {}, overlays: [], closed: [], execs: [], files: { "/app/data/mm-personal.json": "[]" } });
  host.exec = (program, args) => program === "/bin/sh" && args.includes("mm-installed") ? { code: 1, stdout: "" } : { code: 127, stdout: "" };
  localStorage.setItem("company", "");
  clock.t += 3_600_000;
});

async function open(props = {}) {
  const cx = makeCx(), v = new Projects();
  cx.focus_handle = () => ({});
  cx.stop_propagation = () => {};
  host.props = props;
  v.init(props, cx);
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
  assert.match(d.text(), /Entre de novo como ana@example\.test/);
  await d.click("mm-signin");
  assert.equal(host.overlays.at(-1).mod, "mm-onboard");
});

test("losing the account is said once, with Entrar one click away, also after a restart", async () => {
  host.notes = [];
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true })];
  const d = await open();
  assert.equal(host.notes.length, 0);
  mm.status = { ...mm.status, signed_in: false };
  await d.tick(15000);
  await d.tick(15000);
  assert.equal(host.notes.length, 1, "once per loss, not on every refresh");
  assert.match(host.notes[0].title, /Conta Megamind desconectada/);
  assert.deepEqual(host.notes[0].action, { name: "mod.open", args: { name: "mm-integrations" } });
  // A restart while still signed out says nothing new; signing in and losing it again does.
  await open();
  assert.equal(host.notes.length, 1);
  mm.status = { ...mm.status, signed_in: true };
  await d.tick(15000);
  mm.status = { ...mm.status, signed_in: false };
  await d.tick(15000);
  assert.equal(host.notes.length, 2);
  // Lost while the app was closed: the next start says it.
  host.shared["mm.accountSeen"] = "connected";
  await open();
  assert.equal(host.notes.length, 3);
});

test("signed out after being signed in: the teams go, the note asks to sign in again", async () => {
  mm.signIn();
  mm.companies = [team("aurora", { enrolled: true })];
  const d = await open();
  assert.ok(d.node("c-aurora"));
  mm.status = { ...mm.status, signed_in: false };
  await d.tick(15000);
  assert.ok(!d.node("c-aurora"));
  assert.match(d.text(), /Entre de novo como ana@example\.test/);
  // mm stopping keeps the last known teams under its note.
  mm.status = { ...mm.status, signed_in: true };
  await d.tick(15000);
  mm.up = false;
  host.exec = () => ({ code: 0, stdout: "" });
  await d.tick(15000);
  assert.ok(d.node("c-aurora"));
  assert.match(d.text(), /Megamind isn't running/);
});

test("classic sidebar folds, expands and opens projects in New space", async () => {
  host.layout = JSON.parse(readFileSync(new URL("../../../../defaults/layouts/main.json", import.meta.url), "utf8"));
  const lists = host.layout.children.find(n => n.id === "sidebar").children.find(n => n.id === "sidebar-lists");
  const projects = lists.children.find(n => n.content.mod === "mm-projects");
  mm.signIn();
  mm.companies = [team("arca", { enrolled: true }), team("omni", { enrolled: true })];
  mm.projects.arca = [{ id: "site", title: "ARCA site", folder: "/w/arca" }];
  mm.projects.omni = [{ id: "site", title: "Omni site", folder: "/w/omni" }];
  host.files["/app/data/mm-personal.json"] = JSON.stringify([{ id: "local", title: "Personal", personal: true, folder: "/w/local" }]);
  const d = await open();
  await d.click("mm-fold");
  assert.deepEqual(host.runs.at(-1), ["layout.resize", { id: projects.id, px: 38 }]);
  projects.size = { px: 38 };
  assert.equal(d.v.collapsed, true);
  await d.click("c-arca");
  assert.deepEqual(host.runs.at(-1), ["layout.resize", { id: projects.id, weight: 1.2 }]);
  projects.size = { weight: 1.2 };
  for (const company of ["arca", "omni"]) {
    await d.click("c-" + company);
    await d.click("p-site");
    assert.equal(host.overlays.at(-1).mod, "mm-new-space");
    assert.deepEqual(host.overlays.at(-1).props, { company, project: "site" });
  }
  await d.click("c-pessoal");
  await d.click("p-local");
  assert.equal(host.overlays.at(-1).mod, "mm-new-space");
  assert.deepEqual(host.overlays.at(-1).props, { folder: "/w/local" });
});

const directory = { ...JSON.parse(readFileSync(new URL("../mod.json", import.meta.url))).overlay.props, overlay: "projects" };

async function desk() {
  host.layout = JSON.parse(readFileSync(new URL("../../../../defaults/layouts/megamind.json", import.meta.url)));
  const block = host.layout.children.find(n => n.id === "topbar").children.find(n => n.content.mod === "mm-projects");
  mm.signIn();
  mm.companies = [team("arca", { enrolled: true }), team("omni", { enrolled: true }), team("sul", { directory_state: "link_required" })];
  mm.projects.arca = [{ id: "site", title: "Site", folder: "/w/arca" }, { id: "app", title: "App", folder: "/w/mobile" }];
  mm.projects.omni = [{ id: "site", title: "Site", folder: "/w/omni" }, { id: "cloud", title: "Cloud" }];
  host.files["/app/data/mm-personal.json"] = JSON.stringify([{ id: "local", title: "Notes", folder: "/w/notes", personal: true }]);
  const owner = await open(block.content.props);
  assert.ok(owner.node("mm-catalog"));
  assert.equal(mm.count("GET /v1/onboard/plan"), 0);
  return owner;
}

test("the directory filters inside one location and keeps the live catalog and usage intact", async () => {
  await desk();
  const catalog = host.shared["mm.catalog"];
  host.shared["mm.usage"] = { account: "acct-1" };
  const d = await open(directory);
  assert.ok(d.node("project-search"));
  assert.ok(!d.node("mm-fold"));
  const reads = mm.calls.length;
  await d.click("c-arca");
  const input = d.v.directory.input;
  input.set_value("MOBILE"); input.change({}, d.cx);
  assert.ok(d.node("p-app")); assert.ok(!d.node("p-site"));
  input.set_value("none"); input.change({}, d.cx);
  assert.match(d.text(), /No matching projects/);
  input.submit(); assert.equal(host.overlays.length, 0);
  await d.click("c-sul"); assert.ok(d.node("team-check"));
  await d.click("c-omni"); assert.ok(d.node("find-cloud"));
  assert.equal(input.value(), "");
  await d.click("c-pessoal"); assert.ok(d.node("mm-add"));
  await d.tick(15000);
  assert.equal(mm.calls.length, reads, "no second poller or scan while browsing");
  assert.equal(host.shared["mm.catalog"], catalog);
  assert.equal(host.shared["mm.usage"].account, "acct-1");
  await d.click("p-local");
  assert.deepEqual(host.overlays.at(-1).props, { folder: "/w/notes" });
  assert.deepEqual(host.closed, ["projects"]);
});

test("directory keyboard and pointer open the selected company's own project even with identical ids", async () => {
  await desk();
  for (const company of ["arca", "omni"]) {
    const d = await open(directory);
    await d.click("c-" + company);
    if (company === "arca") {
      d.node("project-directory").key({ key: "down" }, d.cx);
      d.text();
      d.v.directory.input.submit();
    } else await d.click("p-site");
    assert.equal(host.overlays.at(-1).mod, "mm-new-space");
    assert.deepEqual(host.overlays.at(-1).props, { company, project: "site" });
  }
  const d = await open(directory);
  const old = d.node("p-site");
  host.shared["mm.catalog"] = { account: "another" };
  old.click({}, d.cx);
  assert.equal(host.overlays.length, 2);
  assert.equal(d.text(), "");
  assert.equal(host.closed.length, 3);
});

test("a newly verified checkout reaches New space and invalidates the host's cached project list", async () => {
  const owner = await desk();
  mm.projects.omni = [{ id: "cloud", title: "Cloud", folder: "/w/cloud" }];
  const d = await open(directory);
  await d.click("c-omni"); await d.click("p-cloud");
  assert.equal(host.shared["mm.catalog"].projects.omni[0].folder, "/w/cloud");
  assert.deepEqual(host.overlays.at(-1).props, { company: "omni", project: "cloud" });
  await owner.tick(15000);
  assert.equal(owner.v.projects.omni[0].folder, "/w/cloud");
  assert.ok(!host.shared["mm.catalog"].relinked);
});
