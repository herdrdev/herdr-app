// node --test megamind/mods/mm-projects/dev/recovery.test.mjs
// No disk access, browser, terminal, hub, or real accounts.
import { test } from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";

const shim = `
export const {home,appHome,window,exec,readTextFile,shared,setShared,openOverlay,closeOverlay,props,theme,checking,run,layout,spaces,agents,panes,pickFolder,writeTextFile,notify,View,div,svg,image,h_flex,v_flex,Input,InputState,ScrollHandle}=globalThis.mock;`;
registerHooks({ resolve(name, ctx, next) {
  if (["herdr", "gpui-base", "gpui-kit"].includes(name)) return { url: "data:text/javascript," + encodeURIComponent(shim), shortCircuit: true };
  return next(name, ctx);
} });
const actions = new Map(), state = {}, overlays = [], jobs = [], runs = [], requests = [];
const cx = { spawn: (fn) => jobs.push(fn), notify() {}, timer: { every() {}, after(_ms, fn) { jobs.push(fn); } } };
async function finish() { while (jobs.length) await jobs.shift()(cx); }
function el() {
  let id;
  return new Proxy({}, { get: (_, method) => function (arg, fn) {
    if (method === "id") id = arg;
    if (method === "on_click") actions.set(id, arg);
    if (method === "when" && arg) fn(this);
    return this;
  } });
}
function click(view, id) {
  actions.clear(); view.render(cx); assert.ok(actions.has(id), `missing action: ${id}`); actions.get(id)({}, cx);
}
let folder, remote, platform = "macos", active = "a", match = "/legacy/repo", roots = ["/existing"];
const projects = [{ id: "repo" }, { id: "other" }, { id: "mapped", folder: "/already" }];
globalThis.localStorage = { getItem: () => null, setItem() {} };
globalThis.mock = {
  View: class {}, InputState: { new: () => ({ on() {}, value() {return this.v;}, set_value(v) {this.v=v;} }) }, Input: { new: el },
  div: el, svg: el, image: el, v_flex: el, h_flex: el, props: () => ({ menu: "anthropic", overlay: "test" }),
  shared: (k) => state[k], setShared: (k, v) => {state[k] = v;}, openOverlay: (o) => overlays.push(o), closeOverlay() {},
  run: (k, v) => runs.push([k,v]), layout: () => ({}), checking: () => false, theme: () => ({}), agents: () => [], panes: () => [],
  spaces: () => [{ id: "space", active: true, machine: remote }], pickFolder: async () => folder, notify() {},
  home: () => "/home/test", appHome: () => "/app", window: () => ({ platform }),
  exec: async (cmd, args) => ({ code: 0, stdout: args[0] === "help" ? "mm usage login" : cmd === "powershell.exe" ? "C:/Local" : "", stderr: "" }),
  readTextFile: async (p) => p.endsWith("api.json") ? JSON.stringify({ url: "http://127.0.0.1:1", token: "fake" }) : null,
};
globalThis.fetch = async (url, { method, headers, body }) => {
  const path = url.slice("http://127.0.0.1:1".length);
  requests.push({ method, path, body });
  if (method !== "GET") assert.equal(headers["Megamind-Account"], active);
  if (path === "/v1/status") return Response.json({ signed_in: true, account: { id: active }, features: ["account_bound_company_writes_v1", "usage_v1"] });
  if (path === "/v1/companies") return Response.json([{slug: "team", enrolled: true}]);
  if (path === "/v1/companies/team/projects") return Response.json(projects);
  if (path === "/v1/onboard/plan?dry_run=true") return Response.json({ companies: [
    { slug: "foreign", matched: [{project_id: "repo", folder: "/wrong", by: "remote"}] },
    { slug: "team", matched: [{project_id: "repo", folder: match, by: "remote"}] },
  ] });
  if (path === "/v1/onboard/scan-roots") { if (body) roots = JSON.parse(body).roots; return Response.json({ roots }); }
  if (method === "PUT" && path.endsWith("/folder")) {
    const p = projects.find((p) => p.id === path.split("/").at(-2));
    p.folder = JSON.parse(body).folder;
    return Response.json({ folder: p.folder });
  }
  if (path === "/v1/usage") return Response.json({ providers: [{id: "anthropic", accounts: []}] });
  return Response.json({ items: [] });
};
const { default: Projects } = await import("../main.js");
const { default: Usage } = await import("../../mm-usage/main.js");

test("signed-in user: discover once, revalidate, link only the chosen folder, publish before New space", async () => {
  const view = new Projects(); view.init({},cx); await finish();
  view.refresh(cx); await finish();
  assert.equal(requests.filter((r) => r.path.includes("plan")).length, 1);
  assert.equal(state["mm.catalog"].projects.team[0].folder, undefined);
  click(view, "find-repo");
  assert.equal(view.discovery.choice.folder, "/legacy/repo");
  match = "/changed";
  click(view, "link-confirm"); await finish();
  assert.match(view.discovery.error, /changed/);
  assert.equal(requests.some((r) => r.method !== "GET"),false);
  click(view, "find-again"); await finish(); click(view, "find-repo");
  click(view, "link-confirm"); await finish();
  assert.equal(state["mm.catalog"].projects.team[0].folder, match);
  assert.equal(overlays.at(-1).mod, "mm-new-space");
  assert.deepEqual(overlays.at(-1).props, {company: "team", project: "repo"});
  assert.equal(requests.filter((r) => r.method !== "GET").length,1);
  click(view, "find-all"); assert.equal(overlays.at(-1).mod, "mm-onboard");
  folder = "/legacy"; click(view, "find-root"); await finish(); assert.deepEqual(roots,["/existing",folder]);
  folder = "/manual"; click(view, "find-other"); await finish();
  active = "different"; click(view, "link-confirm"); await finish();
  assert.equal(projects[1].folder, undefined);
  active = "a"; click(view, "link-confirm"); await finish();
  assert.equal(projects[1].folder, folder);
  assert.equal(overlays.at(-1).props.project, "other");
});

test("Claude is reachable with zero accounts; duplicate labels and remote logins are not launched", async () => {
  const view = new Projects(); view.init({},cx); await finish();
  click(view, "agent-accounts");
  assert.equal(overlays.at(-1).props.menu, "anthropic");
  const usage = new Usage(); usage.init({},cx); await finish();
  const meta = {id: "anthropic",name: "Claude"};
  usage.form.input.set_value("used"); usage.form.start(cx,meta,{accounts:[{name:"used"}]}); await finish();
  assert.match(usage.form.error,/different/);
  usage.form.input.set_value("bad;exit"); click(usage,"account-add"); await finish();
  assert.equal(runs.length,0);
  usage.form.input.set_value("work"); click(usage,"account-add"); await finish();
  assert.equal(runs[0][0],"tab.new");
  assert.deepEqual(runs[0][1].argv,["/home/test/.local/bin/mm","usage","login","anthropic","work"]);
  remote = "some-host"; platform = "windows";
  usage.form.input.set_value("another"); click(usage,"account-add"); await finish();
  assert.equal(runs[1][0],"space.new"); assert.equal(runs[1][1].machine, "");
  assert.match(runs[1][1].argv[0],/mm.exe$/);
});

test("partial catalog, same-company account change, offline recovery and logout", async () => {
  const before = globalThis.fetch;
  let signedIn = true, offline = true;
  globalThis.fetch = async (url, options) => {
    if (url.endsWith('/v1/status')) return Response.json({ signed_in: signedIn, account: { id: active, email: active + '@example.invalid' } });
    if (url.endsWith('/projects')) {
      if (offline) throw Error('offline');
      return Response.json([{ id: active, folder: '/' + active }]);
    }
    return before(url, options);
  };
  try {
    const view = new Projects();
    view.init({}, cx); await finish();
    assert.doesNotThrow(() => view.render(cx));
    assert.deepEqual(state['mm.catalog'].projects.team, []);
    assert.match(view.error, /refresh/);
    offline = false;
    view.refresh(cx); await finish();
    assert.equal(state['mm.catalog'].projects.team[0].id, 'a');
    active = 'b';
    view.refresh(cx); await finish();
    assert.equal(state['mm.catalog'].account, 'b');
    assert.equal(state['mm.catalog'].projects.team[0].id, 'b');
    signedIn = false;
    view.refresh(cx); await finish();
    assert.equal(state['mm.catalog'], null);
    assert.deepEqual(state['space.people'], {});
    assert.deepEqual(view.projects, {});
  } finally { globalThis.fetch = before; active = 'a'; }
});
