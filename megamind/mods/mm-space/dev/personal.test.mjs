// node --import ./megamind/mods/mm-space/dev/shims.mjs --test megamind/mods/mm-space/dev/personal.test.mjs
// personal_spaces (personal.js) against a fake app and a fake mm hub proxy.
import { test } from "node:test";
import assert from "node:assert/strict";
import { calls, state } from "herdr";
import { personalSpaces } from "../personal.js";
import { spaceKey } from "../binding.js";

const account = "acct-1";
const api = { url: "http://127.0.0.1:1", token: "t" };
const hubCalls = [];
let hubAnswer = () => ({ status: 200, body: { id: "hub1" } });
globalThis.fetch = async (url, init) => {
  hubCalls.push([init.method, url.replace(api.url, ""), init.body && JSON.parse(init.body), init.headers["Megamind-Account"]]);
  const { status, body } = hubAnswer(init.method, url);
  return { ok: status < 300, status, json: async () => body };
};
// The app applies queued commands between polls.
let next = 10;
const cx = { sleep: async () => {
  for (const [name, args] of calls.splice(0)) {
    if (name === "space.new") state.spaces.push({ id: "s" + next++, name: args.name, folder: args.folder, machine: null, tabs: [{}], status: null });
    if (name === "space.rename") state.spaces.find((s) => s.id === args.id).name = args.name;
    if (name === "space.close") state.spaces = state.spaces.filter((s) => s.id !== args.id);
  }
} };
const ev = (op, args = {}) => ({ id: "personal-x", op, account, args });

function reset() {
  calls.length = 0; hubCalls.length = 0;
  state.spaces = [
    { id: "s1", name: "Go Live", folder: "/Users/g/live", machine: null, active: true, tabs: [{}, {}], status: "idle", branch: "main" },
    { id: "m1", name: "Remote", folder: "/srv", machine: "box", tabs: [] },
  ];
  state.shared = { "mm.catalog": { account, companies: [{ slug: "arca", role: "member" }], projects: { arca: [{ id: "app", folder: "/Users/g/arca/app" }] } }, "mm.spaces": {} };
  hubAnswer = () => ({ status: 200, body: { id: "hub1" } });
}

test("list shows every space with who sees it", async () => {
  reset();
  const { spaces } = await personalSpaces(cx, api, ev("list"));
  assert.equal(spaces.length, 2);
  assert.deepEqual(spaces[0], { id: "s1", name: "Go Live", folder: "/Users/g/live", branch: "main", machine: "", active: true, status: "idle", tabs: 2, visibility: "only_me", company: "", project: "", hub_space_id: "" });
  assert.equal(spaces[1].machine, "box");
});

test("another account in the app refuses", async () => {
  reset();
  await assert.rejects(personalSpaces(cx, api, { ...ev("list"), account: "other" }), { code: "account_changed" });
});

test("create only me, then share with the company and back", async () => {
  reset();
  const { space } = await personalSpaces(cx, api, ev("create", { name: "Teste Duet", folder: "/tmp" }));
  assert.equal(space.name, "Teste Duet");
  assert.equal(space.visibility, "only_me");
  assert.equal(hubCalls.length, 0);

  const shared = await personalSpaces(cx, api, ev("visibility", { space: space.id, visibility: "company", company: "arca", project: "app" }));
  assert.equal(shared.space.visibility, "company");
  assert.equal(shared.space.hub_space_id, "hub1");
  assert.deepEqual(hubCalls[0], ["POST", "/v1/companies/arca/spaces", { project: "app", name: "Teste Duet", branch: "main" }, account]);
  await assert.rejects(personalSpaces(cx, api, ev("visibility", { space: space.id, visibility: "company", company: "arca", project: "app" })), { code: "already_shared" });

  // Rename reaches the shared Space too.
  await personalSpaces(cx, api, ev("rename", { space: space.id, name: "Teste 2" }));
  assert.deepEqual(hubCalls.at(-1), ["PATCH", "/v1/companies/arca/spaces/hub1", { name: "Teste 2" }, account]);
  assert.equal(state.shared["mm.spaces"][spaceKey(account, space.id)].name, "Teste 2");

  // Back to only me: the hub Space is deleted; someone else's stays.
  hubAnswer = (method) => method === "DELETE" ? { status: 403, body: { error: "forbidden" } } : { status: 200, body: {} };
  await assert.rejects(personalSpaces(cx, api, ev("visibility", { space: space.id, visibility: "only_me" })), { code: "not_owner" });
  hubAnswer = () => ({ status: 204, body: null });
  const back = await personalSpaces(cx, api, ev("visibility", { space: space.id, visibility: "only_me" }));
  assert.equal(back.space.visibility, "only_me");
  assert.deepEqual(hubCalls.at(-1).slice(0, 2), ["DELETE", "/v1/companies/arca/spaces/hub1"]);
  await assert.rejects(personalSpaces(cx, api, ev("visibility", { space: space.id, visibility: "only_me" })), { code: "not_shared" });

  const gone = await personalSpaces(cx, api, ev("delete", { space: space.id }));
  assert.deepEqual(gone, { deleted: true });
  assert.ok(!state.spaces.some((s) => s.id === space.id));
  assert.equal(state.shared["mm.spaces"][spaceKey(account, space.id)], undefined);
});

test("create shared in a project folder", async () => {
  reset();
  const { space } = await personalSpaces(cx, api, ev("create", { name: "Arca", visibility: "company", company: "arca", project: "app" }));
  assert.equal(space.folder, "/Users/g/arca/app");
  assert.equal(space.visibility, "company");
  assert.equal(space.project, "app");
  await assert.rejects(personalSpaces(cx, api, ev("create", { name: "X", visibility: "company", company: "arca", project: "nope" })), { code: "unknown_project" });
  hubAnswer = () => ({ status: 502, body: { error: "hub_unavailable" } });
  await assert.rejects(personalSpaces(cx, api, ev("create", { name: "Y", visibility: "company", company: "arca", project: "app" })), { code: "sharing_unavailable" });
  assert.ok(!state.spaces.some((s) => s.name === "Y"), "no local space without its shared Space");
});

test("unknown and remote spaces", async () => {
  reset();
  await assert.rejects(personalSpaces(cx, api, ev("rename", { space: "zz", name: "a" })), { code: "unknown_space" });
  await assert.rejects(personalSpaces(cx, api, ev("delete", { space: "m1" })), { code: "remote_space" });
});
