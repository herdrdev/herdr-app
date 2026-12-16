// node --import ./megamind/mods/mm-onboard/dev/shims.mjs --test megamind/mods/mm-projects/dev/team-spaces.test.mjs
import { beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { fakeMM, makeCx, team } from "../../mm-onboard/dev/harness.mjs";
import { host, theme } from "herdr";
import { find, textOf } from "gpui-kit";
import Projects from "../main.js";
import NewSpace from "../../mm-new-space/main.js";
import Chat from "../../mm-space/main.js";
import { openInbox, projectOf } from "../../mm-space/inbox.js";
import { SpaceList } from "../../../../defaults/mods/sheet-side/spaces.js";
import SheetSide from "../../../../defaults/mods/sheet-side/main.js";
import { spaceKey } from "../binding.js";

const room = (id, user) => ({ id, visibility: "shared", name: "Launch", branch: "main", project_id: "site",
  members: [{ id: user, role: "owner", handle: user, agents: [{ note: "not public sidebar data" }] }] });
// A teammate's space that `member` has joined.
const joinedRoom = (id, owner, member) => { const r = room(id, owner); r.members.push({ id: member, role: "member", handle: member }); return r; };
const press = { stop_propagation() {}, notify() {} };
let mm, calls, rooms, beforeDetail, deny, cx, catalog, sidebar;
const rows = () => {
  const team = sidebar.team();
  return team ? sidebar.teamRows(theme(), team, host.spaces).map(el => el.node) : [];
};
// Mine, not linked here: under "Not open here" in Spaces, never in Shared.
const loose = () => { const team = sidebar.team(); return team ? sidebar.looseRows(theme(), team).map(el => el.node) : []; };
const looseButton = (id, action, slug = "team") => loose().map(r => find(r, `loose-${slug}-${id}-${action}`)).find(Boolean);
function click(id) {
  const row = rows().find(row => row.id === "team-team-" + id);
  if (row) return row.click({}, cx);
  const open = looseButton(id, "open");
  assert.ok(open?.click, `no ${id}`);
  open.click({}, press);
}
async function preview(id) {
  click(id);
  const overlay = host.overlays.at(-1);
  assert.equal(overlay.mod, "mm-new-space");
  host.props = { overlay: "test", ...overlay.props };
  const view = new NewSpace();
  view.init({}, cx); await cx.settle();
  return view;
}
async function confirm(view) {
  const button = find(view.render(cx), "open-team-space");
  assert.ok(button, textOf(view.render(cx)));
  button.click({}, cx); button.click({}, cx);
  await cx.settle();
}
async function refresh() {
  catalog.refresh(cx); await cx.settle(); catalog.render(cx);
}
async function open(user) {
  mm.signIn(user + "@example.test");
  mm.status.account.id = "account-" + user;
  mm.companies = [team("team", { user, enrolled: true, role: "member" })];
  Object.assign(host, { spaces: [], runs: [], overlays: [], shared: {}, props: { desk: true }, home: "/local" });
  cx = makeCx();
  sidebar = Object.create(SpaceList.prototype);
  catalog = new Projects();
  catalog.init({ desk: true }, cx);
  await cx.settle(); catalog.render(cx);
}
beforeEach(() => {
  mm = fakeMM();
  calls = [];
  rooms = [room("one", "ana"), room("two", "ben")];
  beforeDetail = deny = null;
  mm.projects.team = [{ id: "site" }];
  host.exec = () => ({ code: 1, stdout: "" });
  const fetchMM = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    const path = new URL(url).pathname;
    if (!path.includes("/spaces") && !path.includes("/conversations")) return fetchMM(url, init);
    const user = mm.companies[0].user;
    assert.equal(init.headers["Megamind-Account"], mm.status.account.id);
    calls.push(init.method + " " + path);
    const found = rooms.find(s => path.includes("/spaces/" + s.id));
    if (path.endsWith("/spaces")) return Response.json({ items: rooms });
    if (init.method === "DELETE") {
      if (deny) return new Response(null, { status: 403 });
      rooms = rooms.filter(r => r !== found);
      return Response.json({ id: found?.id });
    }
    if (path.endsWith("/join")) {
      if (deny) return new Response(null, { status: 403 });
      found.members.push({ id: user, handle: user, role: "member" });
      return Response.json({ id: found.id });
    }
    beforeDetail?.();
    return Response.json(found);
  };
});

test("one row per hub ID in both directions; mine are in Spaces, not Shared; no agent notes or chat actions", async () => {
  rooms.push(rooms[0]);
  for (const [user, mine, theirs] of [["ana", "one", "two"], ["ben", "two", "one"]]) {
    await open(user);
    assert.deepEqual(rows().slice(1).map(r => r.id), ["team-team-" + theirs]);
    assert.match(textOf(rows().find(r => r.id === "team-team-" + theirs)), /Join/);
    assert.deepEqual(loose().slice(1).map(r => r.id), ["loose-team-" + mine]);
    assert.match(textOf(loose()[1]), /Not open here/);
    assert.doesNotMatch(textOf(loose()[1]), /Chat|Join/);
    assert.equal(host.shared["mm.teamSpaces"].rows[0].agentCount, 0); // no guesses on an older hub
    assert.doesNotMatch(JSON.stringify(host.shared["mm.teamSpaces"]), /not public/);
    assert.doesNotMatch(JSON.stringify(rows()), /hash.svg/);
  }
});

test("confirmed join opens one local space without a checkout, never a chat or a project agent in home", async () => {
  await open("ana");
  const view = await preview("two");
  assert.match(textOf(view.render(cx)), /home folder/);
  assert.deepEqual(host.runs, []);
  assert.ok(!calls.some(s => s.startsWith("POST")));
  await confirm(view);
  assert.deepEqual(calls.filter(s => s.startsWith("POST")), ["POST /v1/companies/team/spaces/two/join"]);
  assert.deepEqual(host.runs, [["space.new", { name: "Launch", folder: "/local", machine: "" }]]);
  assert.ok(!calls.some(s => s.includes("/conversations")));
  assert.equal(projectOf(host.spaces[0], "team"), undefined);
  await refresh();
  host.spaces[0].name = "My alias";
  catalog.render(cx); click("two");
  assert.deepEqual(host.runs.at(-1), ["space.select", { id: "added" }]);
  assert.equal(host.shared["space.people"].added.length, 2);
  assert.equal(rows().length, 2);
});

test("an older renamed space requires confirmation and never binds its sibling on the same repo and branch", async () => {
  rooms[1] = room("two", "ana");
  mm.projects.team[0].folder = "/work";
  await open("ana");
  host.spaces = [{ id: "mine", name: "Renamed", folder: "/work", active: true }];
  host.shared["mm.spaces"] = { "/work": { name: "Launch", company: "team", project: "site", hub: { id: "two", account: "account-ana" } } };
  catalog.render(cx);
  const view = await preview("two");
  assert.match(textOf(view.render(cx)), /Renamed/);
  assert.deepEqual(host.runs, []);
  await confirm(view);
  assert.deepEqual(host.runs, [["space.select", { id: "mine" }]]);
  assert.equal(host.shared["mm.spaces"][spaceKey("account-ana", "mine")].hub.id, "two");
  assert.ok(!calls.some(s => s.startsWith("POST")));
  catalog.render(cx);
  assert.deepEqual(loose().slice(1).map(r => r.id), ["loose-team-one"]);
  assert.equal(host.overlays.length, 1);
  const other = await preview("one");
  assert.doesNotMatch(textOf(other.render(cx)), /Renamed/);
});

test("only an existing checkout can supply a local path; never run a remote command or switch branches", async () => {
  mm.projects.team[0].folder = "/repo";
  await open("ben");
  const commands = [];
  host.exec = (cmd, args) => { commands.push([cmd, ...args]); return {code: 0, stdout: "worktree /linked folder\0HEAD abc\0branch refs/heads/main\0\0"}; };
  const view = await preview("one");
  assert.match(textOf(view.render(cx)), /linked folder/);
  await confirm(view);
  assert.equal(commands.length, 2);
  for (const cmd of commands) assert.deepEqual(cmd, ["git", "-C", "/repo", "worktree", "list", "--porcelain", "-z"]);
  assert.equal(host.runs[0][1].folder, "/linked folder");
  assert.equal(projectOf(host.spaces[0], "team"), "site");
});

test("unshared, guest, changed account and stale details cannot authorize a join", async () => {
  rooms.push({ ...room("private", "ben"), visibility: "private" });
  await open("ana");
  assert.equal(rows().length, 2);
  const view = await preview("two");
  beforeDetail = () => { host.shared["mm.sessionChanged"] = 1; };
  await confirm(view);
  assert.ok(!calls.some(s => s.startsWith("POST")));
  assert.deepEqual(rows(), []);
  await open("ana");
  mm.companies[0].role = "guest";
  await refresh(); assert.deepEqual(rows(), []);
  mm.status.signed_in = false;
  await refresh(); assert.equal(host.shared["mm.teamSpaces"], null);
});

test("no space opens after cancellation, failed join or a changed branch", async () => {
  await open("ana");
  const view = await preview("two");
  deny = true; await confirm(view);
  assert.match(textOf(view.render(cx)), /403/);
  deny = false; rooms[1].branch = "changed";
  await confirm(view); assert.match(textOf(view.render(cx)), /changed/);
  rooms[1].branch = "main"; beforeDetail = () => view.close();
  await confirm(view);
  assert.equal(calls.filter(s => s.startsWith("POST")).length, 1);
  assert.deepEqual(host.runs, []);
});

test("same ID in another company remains independent; disappearing spaces invalidate the dialog", async () => {
  await open("ana");
  mm.companies.push(team("second", { user: "ana", enrolled: true, role: "member" }));
  await refresh();
  assert.ok(rows().some(r => r.id === "team-team-two"));
  assert.ok(rows().some(r => r.id === "team-second-two"));
  assert.ok(looseButton("one", "open", "second"));
  const view = await preview("one");
  rooms = [];
  await cx.tick(15000); catalog.render(cx);
  assert.deepEqual(rows(), []);
  assert.equal(find(view.render(cx), "open-team-space"), null);
});

test("switching Shared and Spaces never stacks the two lists, including a linked space", async () => {
  rooms[0] = joinedRoom("one", "ben", "ana");
  await open("ana");
  const view = new SheetSide();
  host.spaces = [{ id: "existing", name: "Alias", folder: "/work", active: true }];
  mm.projects.team = [{ id: "site", folder: "/work" }];
  host.shared["mm.spaces"] = { [spaceKey("account-ana", "existing")]: { company: "team", folder: "/work", project: "site", account: "account-ana", hub: { id: "one", account: "account-ana" } } };
  catalog.fetched = 0; await refresh();
  view.init({}, cx); await cx.settle();
  const show = () => view.spaceList(theme(), false, false, 260);
  assert.ok(find(show(), "space-existing"));
  assert.equal(find(show(), "team-team-one"), null);
  find(show(), "sheet-shared-spaces").click({}, cx);
  assert.equal(find(show(), "space-existing"), null);
  find(show(), "team-team-one").click({}, cx);
  assert.deepEqual(host.runs, [["space.select", { id: "existing" }]]);
  find(show(), "sheet-spaces-spaces").click({}, cx);
  assert.ok(find(show(), "space-existing"));
  assert.equal(find(show(), "team-team-one"), null);
});

test("the normal Only me creation flow keeps its project and starts pi without joining a hub", async () => {
  mm.projects.team[0].folder = "/repo";
  await open("ana");
  host.props = { company: "team", project: "site", overlay: "test" };
  cx.focus_handle = () => ({});
  host.exec = (_, args) => ({ code: 0, stdout: args.includes("worktree") ? "worktree /repo\nbranch refs/heads/main" : "/repo", stderr: "" });
  const view = new NewSpace(); view.init({}, cx); await cx.settle();
  view.name.set_value("Mine"); view.shared = false;
  view.go(cx); await cx.settle();
  assert.deepEqual(host.runs, [["space.new", { name: "Mine", folder: "/repo", argv: ["pi"] }]]);
  assert.equal(host.shared["mm.spaces"][spaceKey("account-ana", "added")].shared, false);
  assert.equal(calls.some(s => s.startsWith("POST")), false);
});

const sessionsV1 = "space_sessions_v1";
const first = "abcdefghijklmno", second = "1234567890abcde";

test("Work is member-only, in memory, and clears immediately on loss of membership", async () => {
  rooms = [joinedRoom(first, "ben", "ana"), room(second, "ben")];
  rooms[0].sessions = [{ label: "agent", owner_name: "Ana", goal: "Ship safely", tasks: [{ title: "Verify packages", state: "working" }, { title: "Wait for review", state: "blocked" }, { title: "Old task", state: "done" }] }];
  await open("ana");
  assert.equal(find(rows()[1], "work-team-team-" + first), null);
  mm.companies[0].features = mm.status.features = [sessionsV1];
  await refresh(); await cx.settle();
  assert.equal(find(rows()[2], "work-team-team-" + second), null);
  find(rows()[1], "work-team-team-" + first).click({}, { stop_propagation() {} });
  host.props = host.overlays.at(-1).props;
  const dialog = new Chat(); dialog.init({}, cx); await cx.settle();
  assert.match(textOf(dialog.render(cx)), /Ship safely.*Open tasks · 2.*Working.*Verify packages.*Blocked.*Wait for review/);
  assert.doesNotMatch(textOf(dialog.render(cx)), /Old task/);
  assert.doesNotMatch(JSON.stringify(host.shared), /Ship safely|Verify packages/);
  rooms[0].members = []; await refresh();
  assert.doesNotMatch(textOf(dialog.render(cx)), /Ship safely|Verify packages/);
  assert.equal(dialog.work.sessions, null);
});


test("a project-only request never inherits a workspace or accepts an injected Space hint", async () => {
  mm.projects.team[0].folder = "/work";
  await open("ana");
  const account = "account-ana";
  host.spaces = [{ id: "a", name: "Work", active: true, folder: "/work" }];
  host.shared["mm.spaces"] = { [spaceKey(account, "a")]: { account, company:"team", project:"site", folder:"/work", hub:{ account, id:first } } };
  openInbox({ company: "team", cwd: "/work", target: "project:site", env: { MEGAMIND_SPACE: "team:" + first } });
  assert.equal(host.runs.at(-1)[0], "space.new");
  assert.doesNotMatch(JSON.stringify(host.runs), /MEGAMIND_SPACE/);
});

test("the Work poll drops stale snapshots on expiry, foreign company and account change in flight", async () => {
  rooms = [joinedRoom(first, "ben", "ana"), joinedRoom(second, "ben", "ana")];
  await open("ana");
  mm.status.features = [sessionsV1];
  await refresh(); assert.equal(find(rows()[1], "work-team-team-" + first), null);
  mm.companies[0].features = [sessionsV1];
  await refresh();
  rooms[0].sessions = [{ goal: "First" }];
  rooms[1].sessions = [{ goal: "Second" }];
  find(rows()[2], "work-team-team-" + second).click({}, { stop_propagation() {} });
  host.props = host.overlays.at(-1).props;
  const dialog = new Chat(); dialog.init({}, cx); await cx.settle();
  const text = () => textOf(dialog.render(cx));
  assert.match(text(), /Second/); assert.doesNotMatch(text(), /First/);
  rooms[1].sessions = []; await cx.tick(10000);
  assert.match(text(), /No active agents/);
  rooms[1].sessions = [{ goal: "Never show" }]; rooms[1].company = "other";
  await cx.tick(10000); assert.match(text(), /Could not verify/);
  rooms[1].company = "team"; beforeDetail = () => { mm.status.account.id = "account-ben"; };
  await cx.tick(10000); assert.doesNotMatch(text(), /Never show/);
  assert.equal(dialog.work.sessions, null);
  assert.doesNotMatch(JSON.stringify(host.shared), /Never show/);
});

import Confirm from "../../../../defaults/mods/confirm/main.js";
const day = 864e5;
const linkTo = (local, hub, account = "account-ana") => ({ [spaceKey(account, local)]: { account, company: "team", project: "site", folder: "/work", name: "Launch", branch: "main", shared: true, hub: { id: hub, account } } });

test("a loose space of mine opens again or is deleted from the server only after asking", async () => {
  await open("ana");
  assert.match(textOf(loose()[0]), /Not open here/);
  find(loose()[1], "loose-team-one-delete").click({}, press);
  assert.deepEqual(host.shared["mm.spaceRemovals"] ?? [], []); // asking first
  assert.match(textOf(loose()[1]), /Delete it from the server for everyone/);
  find(loose()[1], "loose-team-one-no").click({}, press);
  assert.equal(find(loose()[1], "loose-team-one-yes"), null);
  find(loose()[1], "loose-team-one-delete").click({}, press);
  find(loose()[1], "loose-team-one-yes").click({}, press);
  assert.equal(host.shared["mm.spaceRemovals"].length, 1);
  assert.match(textOf(loose()[1]), /Deleting…/);
  catalog.render(cx); await cx.settle(); catalog.render(cx);
  assert.ok(calls.includes("DELETE /v1/companies/team/spaces/one"));
  assert.deepEqual(host.shared["mm.spaceRemovals"], []);
  assert.deepEqual(loose(), []);
  assert.ok(!calls.some(s => s.includes("/spaces/two") && s.startsWith("DELETE")));
});

test("a refused delete is reported and the space stays listed; another account's request is never sent", async () => {
  await open("ana");
  host.shared["mm.spaceRemovals"] = [{ account: "account-ben", slug: "team", id: "two", at: Date.now() }];
  catalog.render(cx); await cx.settle();
  assert.ok(!calls.some(s => s.startsWith("DELETE")));
  deny = true;
  host.shared["mm.spaceRemovals"] = [{ account: "account-ana", slug: "team", id: "one", name: "Launch", at: Date.now() }];
  catalog.render(cx); await cx.settle(); catalog.render(cx);
  assert.match(host.notes.at(-1).body, /only its owner/);
  assert.deepEqual(loose().slice(1).map(r => r.id), ["loose-team-one"]);
  host.shared["mm.spaceRemovals"] = [{ account: "account-ana", slug: "team", id: "one", at: Date.now() - 11 * 60 * 1000 }];
  deny = false; catalog.render(cx); await cx.settle();
  assert.equal(calls.filter(s => s.startsWith("DELETE")).length, 1); // a stale request is dropped, not sent
});

test("closing a shared space of mine asks: keep it for the team, or delete it on the server too", async () => {
  mm.projects.team[0].folder = "/work";
  await open("ana");
  host.spaces = [{ id: "mine", name: "Launch", folder: "/work", active: true }];
  host.shared["mm.spaces"] = linkTo("mine", "one");
  await refresh();
  assert.deepEqual(loose(), []);
  const dialog = (command) => {
    host.props = { overlay: "c1", title: "Close space?", detail: "Launch", command };
    const view = new Confirm(); view.init({}, { focus_handle: () => ({ focus() {} }) });
    return view;
  };
  const close = { name: "space.close", args: { id: "mine", confirmed: true } };
  // Not mine, or not a close: the plain dialog.
  assert.equal(find(dialog({ name: "tab.close", args: { id: "x" } }).render(cx), "delete"), null);
  let view = dialog(close);
  assert.match(textOf(view.render(cx)), /Keep for team/);
  find(view.render(cx), "yes").click({}, cx);
  assert.deepEqual(host.runs.at(-1), ["space.close", close.args]);
  assert.equal(host.shared["mm.spaceRemovals"] ?? null, null);
  view = dialog(close);
  find(view.render(cx), "delete").click({}, cx);
  assert.deepEqual(host.runs.at(-1), ["space.close", close.args]);
  assert.deepEqual(host.shared["mm.spaceRemovals"].map(r => [r.account, r.slug, r.id]), [["account-ana", "team", "one"]]);
  host.spaces = [];
  catalog.render(cx); await cx.settle();
  assert.ok(calls.includes("DELETE /v1/companies/team/spaces/one"));
  assert.deepEqual(host.shared["mm.spaces"], {}); // a closed space forgets the deleted link
});

test("a shared space of mine nobody used for days suggests archiving; it stays here as Only me", async () => {
  mm.projects.team[0].folder = "/work";
  rooms = [room("one", "ana")];
  rooms[0].members[0].agents = [];
  rooms[0].last_active_at = new Date(Date.now() - 5 * day).toISOString();
  await open("ana");
  host.spaces = [{ id: "mine", name: "Launch", folder: "/work", active: true }];
  host.shared["mm.spaces"] = linkTo("mine", "one");
  await refresh();
  const view = new SheetSide(); view.init({}, cx); await cx.settle();
  const show = () => view.spaceList(theme(), false, false, 260);
  assert.match(textOf(find(show(), "archive-mine")), /Unused 5d · Archive/);
  find(show(), "archive-mine").click({}, press);
  assert.match(textOf(show()), /Stop sharing\? Teammates lose it/);
  find(show(), "archive-mine-yes").click({}, press);
  catalog.render(cx); await cx.settle(); catalog.render(cx);
  assert.ok(calls.includes("DELETE /v1/companies/team/spaces/one"));
  const kept = host.shared["mm.spaces"][spaceKey("account-ana", "mine")];
  assert.equal(kept.shared, false);
  assert.equal(kept.hub, undefined);
  assert.equal(projectOf(host.spaces[0], "team"), "site");
  assert.equal(find(show(), "archive-mine"), null);
});

test("no archive hint for a recent space, one with agents or guests, someone else's, or an older hub", async () => {
  mm.projects.team[0].folder = "/work";
  const old = new Date(Date.now() - 9 * day).toISOString();
  const alone = () => Object.assign(room("one", "ana"), { members: [{ id: "ana", role: "owner", agents: [] }] });
  const cases = [
    [alone(), new Date(Date.now() - day).toISOString()], // used yesterday
    [room("one", "ana"), old], // an agent in it
    [Object.assign(alone(), { members: [{ id: "ana", role: "owner", agents: [] }, { id: "guest:x", role: "guest", agents: [] }] }), old],
    [Object.assign(room("one", "ben"), { members: [{ id: "ben", role: "owner", agents: [] }, { id: "ana", role: "member", agents: [] }] }), old],
    [alone(), undefined], // a hub without last_active_at
  ];
  for (const [r, at] of cases) {
    rooms = [{ ...r, last_active_at: at }];
    await open("ana");
    host.spaces = [{ id: "mine", name: "Launch", folder: "/work", active: true }];
    host.shared["mm.spaces"] = linkTo("mine", "one");
    await refresh();
    assert.equal(sidebar.idle("mine"), undefined, JSON.stringify(rooms[0]));
  }
  rooms = [{ ...alone(), last_active_at: old }];
  await open("ana");
  host.spaces = [{ id: "mine", name: "Launch", folder: "/work", active: true }];
  host.shared["mm.spaces"] = linkTo("mine", "one");
  await refresh();
  assert.equal(sidebar.idle("mine").s.idleDays, 9); // the control case
});

test("an old link by folder moves to the space's ID before a rename can lose it", async () => {
  mm.projects.team[0].folder = "/work";
  await open("ana");
  host.spaces = [{ id: "mine", name: "Launch", folder: "/work", active: true }];
  host.shared["mm.spaces"] = { "/work": { name: "Launch", company: "team", project: "site", hub: { id: "one", account: "account-ana" } } };
  await refresh();
  const record = host.shared["mm.spaces"][spaceKey("account-ana", "mine")];
  assert.equal(record.hub.id, "one");
  assert.equal(record.folder, "/work");
  assert.equal(host.shared["mm.spaces"]["/work"], undefined);
  host.spaces[0].name = "Launch (renamed)";
  await refresh();
  assert.deepEqual(loose(), []); // still linked after the rename
  // A second space later opened in the same folder never inherits it.
  host.spaces.push({ id: "other", name: "Launch", folder: "/work" });
  await refresh();
  assert.equal(host.shared["mm.spaces"][spaceKey("account-ana", "other")], undefined);
});

test("a lost link is recovered from the hub: Open offers the same-named space in the checkout", async () => {
  mm.projects.team[0].folder = "/repo";
  await open("ana");
  host.exec = () => ({ code: 0, stdout: "worktree /repo\0HEAD abc\0branch refs/heads/main\0\0" });
  host.spaces = [{ id: "kept", name: "Launch", folder: "/repo", active: true }, { id: "else", name: "Other", folder: "/repo" }];
  await refresh();
  const view = await preview("one");
  assert.match(textOf(view.render(cx)), /Link to “Launch”/);
  await confirm(view);
  assert.deepEqual(host.runs.at(-1), ["space.select", { id: "kept" }]);
  assert.equal(host.shared["mm.spaces"][spaceKey("account-ana", "kept")].hub.id, "one");
  await refresh();
  assert.deepEqual(loose(), []);
  // Someone else's space is never attached by name.
  const theirs = await preview("two");
  assert.doesNotMatch(textOf(theirs.render(cx)), /Link to/);
});
