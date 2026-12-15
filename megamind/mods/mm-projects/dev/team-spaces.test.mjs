// node --import ./megamind/mods/mm-onboard/dev/shims.mjs --test megamind/mods/mm-projects/dev/team-spaces.test.mjs
import { beforeEach, test } from "node:test";
import assert from "node:assert/strict";
import { fakeMM, makeCx, team, clock } from "../../mm-onboard/dev/harness.mjs";
import { host, theme } from "herdr";
import { find, textOf } from "gpui-kit";
import Projects from "../main.js";
import Chat from "../../mm-space/main.js";
import { SpaceList } from "../../../../defaults/mods/sheet-side/spaces.js";
import { spaceKey } from "../binding.js";

const room = (id, user) => ({ id, visibility: "shared", name: "Launch", branch: "main", project_id: "site",
  members: [{ id: user, role: "owner", handle: user, agents: [{ note: "not public sidebar data" }] }] });
let mm, calls, rooms, beforeDetail, deny, cx, catalog, chat;
const rows = () => SpaceList.prototype.teamRows(theme(), true).map(el => el.node);
const click = (id) => {
  const row = rows().find(row => row.id === id);
  assert.ok(row?.click, `no ${id}`);
  row.click({}, cx);
  return chat.render(cx);
};
async function refresh() {
  catalog.refresh(cx);
  await cx.settle();
  catalog.render(cx);
}
async function open(user) {
  mm.signIn(user + "@example.test");
  mm.status.account.id = "account-" + user;
  mm.companies = [team("team", { user, enrolled: true, role: "member" })];
  host.spaces = [];
  host.shared = {};
  host.runs = [];
  cx = makeCx();
  catalog = new Projects();
  catalog.init({ desk: true }, cx);
  await cx.settle();
  catalog.render(cx);
  chat = new Chat();
  chat.listen = () => {}; // no event stream in the fixture
  chat.init({}, cx);
  await cx.settle();
}
beforeEach(() => {
  host.props = { desk: true };
  mm = fakeMM();
  calls = [];
  rooms = [room("one", "ana"), room("two", "ben")];
  beforeDetail = deny = null;
  const fetchMM = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    const path = new URL(url).pathname;
    if (!path.includes("/spaces") && !path.includes("/conversations")) return fetchMM(url, init);
    const user = mm.companies[0].user;
    assert.equal(init.headers["Megamind-Account"], mm.status.account.id);
    calls.push(init.method + " " + path);
    const found = rooms.find(s => path.includes("/spaces/" + s.id));
    if (path.endsWith("/spaces")) return Response.json({ items: rooms });
    if (path.endsWith("/join")) {
      if (deny) return new Response(null, { status: 403 });
      found.members.push({ id: user, handle: user, role: "member" });
      return Response.json({ id: found.id });
    }
    if (path.endsWith("/messages")) return Response.json({ items: [{ id: "msg", body: "Hello team" }] });
    if (path.endsWith("/passes") || path.endsWith("/conversations")) return Response.json({ items: [] });
    beforeDetail?.();
    return Response.json(found);
  };
});

test("both partners see each other's shared spaces, even without checkouts; only exact local IDs deduplicate", async () => {
  for (const [user, mine, theirs] of [["ana", "one", "two"], ["ben", "two", "one"]]) {
    await open(user);
    assert.match(textOf(rows().find(r => r.id === "team-team-" + theirs)), /Join/);
    assert.match(textOf(rows().find(r => r.id === "team-team-" + mine)), /Chat/);
    assert.doesNotMatch(JSON.stringify(host.shared["mm.teamSpaces"]), /not public/);
    mm.projects.team = [{ id: "site", folder: "/work" }];
    catalog.fetched = 0;
    host.spaces = [{ id: "local", name: "Launch", folder: "/work" }];
    await refresh();
    assert.equal(rows().length, 3); // heading and both, despite same folder/name
    const account = mm.status.account.id;
    host.shared["mm.spaces"] = { [spaceKey(account, "local")]: { account, company: "team", project: "site", folder: "/work", hub: { account, id: mine } } };
    catalog.render(cx);
    assert.deepEqual(rows().slice(1).map(r => r.id), ["team-team-" + theirs]);
  }
});

test("explicit join opens the correct conversation without a guest pass, new space, or terminal", async () => {
  await open("ana");
  const preview = click("team-team-two");
  assert.match(textOf(preview), /site · main/);
  assert.deepEqual(host.runs, [["layout.select", { stack: "panel-body", child: "space-side" }], ["layout.show", { id: "panel" }]]);
  assert.ok(!calls.some(s => s.endsWith("/messages") || s.startsWith("POST")));
  const join = find(preview, "join-team-space");
  join.click({}, cx); join.click({}, cx);
  await cx.settle();
  chat.render(cx);
  await cx.settle();
  assert.match(textOf(chat.render(cx)), /Hello team/);
  assert.deepEqual(calls.filter(s => s.startsWith("POST")), ["POST /v1/companies/team/spaces/two/join"]);
  assert.ok(calls.some(s => s.endsWith("/conversations/space%3Atwo/messages")));
  catalog.render(cx); await cx.settle(); catalog.render(cx);
  assert.match(textOf(rows().at(-1)), /Chat/);
  assert.equal(host.runs.length, 2);
  await open("ben");
  assert.equal(host.shared["mm.teamSpaces"].rows.find(s => s.id === "two").faces.length, 2);
});

test("unshared, guest, expired selections, logout and stale results cannot authorize a join", async () => {
  rooms.push({ ...room("private", "ben"), visibility: "private" });
  await open("ana");
  assert.equal(rows().length, 3);
  const preview = click("team-team-two");
  beforeDetail = () => { host.shared["mm.sessionChanged"] = ++clock.t; };
  find(preview, "join-team-space").click({}, cx);
  await cx.settle();
  assert.ok(!calls.some(s => s.startsWith("POST")));
  assert.deepEqual(rows(), []);
  await open("ana");
  mm.companies[0].role = "guest";
  await refresh(); assert.deepEqual(rows(), []);
  mm.status.signed_in = false;
  await refresh(); assert.equal(host.shared["mm.teamSpaces"], null);
});

test("failed join never reads messages, can retry; existing members do not join again", async () => {
  await open("ana");
  deny = true;
  find(click("team-team-two"), "join-team-space").click({}, cx);
  await cx.settle();
  assert.match(textOf(chat.render(cx)), /403/);
  assert.ok(!calls.some(s => s.endsWith("/messages")));
  click("team-team-one"); await cx.settle();
  assert.equal(chat.hub.open.with, "space:one");
  assert.equal(calls.filter(s => s.startsWith("POST")).length, 1);
});

test("a same-ID space in another company is independent; an old click cannot open it", async () => {
  await open("ana");
  mm.companies.push(team("second", { user: "ana", enrolled: true, role: "member" }));
  await refresh();
  assert.ok(rows().some(r => r.id === "team-team-one"));
  assert.ok(rows().some(r => r.id === "team-second-one"));
  const classic = SpaceList.prototype.teamRows(theme(), false);
  classic.find(el => el.node.id === "team-second-one").node.click({}, cx);
  assert.deepEqual(host.runs, [["layout.show", { id: "space-side" }]]);
  clock.t += 16000;
  chat.render(cx);
  assert.equal(chat.hub.open, null);
  assert.equal(host.shared["mm.openSpace"], null);
  assert.ok(!calls.some(s => s.endsWith("/messages")));
});

test("a new space appears on the next poll; a changed branch prevents a stale join", async () => {
  rooms = [];
  await open("ana");
  assert.deepEqual(rows(), []);
  rooms.push(room("new", "ben"));
  await cx.tick(15000); catalog.render(cx);
  const preview = click("team-team-new");
  rooms[0].branch = "different";
  find(preview, "join-team-space").click({}, cx); await cx.settle();
  assert.ok(!calls.some(s => s.startsWith("POST")));
  assert.match(textOf(chat.render(cx)), /changed/);
  rooms = [];
  await cx.tick(15000); catalog.render(cx);
  assert.deepEqual(rows(), []);
  assert.equal(find(chat.render(cx), "join-team-space"), null);
});
