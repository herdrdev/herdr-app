import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

// Exercise the shipped view and its event handlers without a window or a core.
class Element {
  nodes: Element[] = [];
  calls: Record<string, any[]> = {};
  constructor() {
    const proxy: Element = new Proxy(this, {
      get: (target, key: string) => key in target ? (target as any)[key] : (...args: any[]) => {
        if (key === "child") target.nodes.push(args[0]);
        else if (key === "children") target.nodes.push(...args[0]);
        else if (key === "when") { if (args[0]) args[1](proxy); }
        else target.calls[key] = args;
        return proxy;
      },
    });
    return proxy;
  }
}
const source = await readFile(new URL("../defaults/mods/new-terminal/main.js", import.meta.url), "utf8");
const element = () => new Element();
const commands: unknown[][] = [];
let testSpaces: any[] = [];
let testPanes: any[] = [];
let closed = 0;
const values: Record<string, any> = {
  View: class {}, div: element, svg: element, v_flex: element, h_flex: element,
  Input: { new: element }, InputState: { new: () => ({ handlers: {} as Record<string, any>, on(name: string, handler: any) { this.handlers[name] = handler; }, focus() {}, value: () => "" }) },
  spaces: () => testSpaces, panes: () => testPanes, theme: () => ({ hover: "hover", accent: "accent", dim: "dim", muted: "muted", foreground: "fg" }),
  props: () => ({}), shared: () => ({}),
  hc() {}, window: () => null, setShared() {}, closeOverlay() { closed++; }, run(...args: unknown[]) { commands.push(args); },
};
const { NewTerminal, fuzzy } = new Function(
  ...Object.keys(values),
  source.replace(/^import .*;\n/gm, "").replace("export default class NewTerminal", "class NewTerminal") + "\nreturn { NewTerminal, fuzzy };",
)(...Object.values(values));
const cx = { notify() {}, stop_propagation() {}, timer: { after() {} }, focus_handle() {}, spawn() {} };

const space = (id: string, name: string, extra: Record<string, any> = {}) =>
  ({ id, name, folder: `/Users/me/src/${name}`, machine: null, branch: null, active: false, tabs: [{ id: `${id}-1` }], ...extra });

function view(spaces: any[]) {
  testSpaces = spaces;
  testPanes = [];
  closed = 0;
  commands.length = 0;
  const v = new NewTerminal();
  v.init({}, cx);
  return v;
}
function type(v: any, text: string) {
  v.input.value = () => text;
  v.input.handlers.change({}, cx);
}
function find(root: Element, id: string): Element {
  if (root?.calls?.id?.[0] === id) return root;
  for (const child of root?.nodes ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return undefined as any;
}
const ids = (v: any) => v.rows().map((r: any) => r.s.id);

test("fuzzy matches characters in order and prefers word starts and runs", () => {
  expect(fuzzy("hap", "herdr-app")).not.toBeNull();
  expect(fuzzy("pah", "herdr-app")).toBeNull();
  expect(fuzzy("HA", "herdr-app")).not.toBeNull();
  expect(fuzzy("app", "herdr-app")!.score).toBeGreaterThan(fuzzy("app", "a-p-p-x")!.score);
  expect(fuzzy("ha", "herdr-app")!.hits).toEqual([0, 6]);
  expect(fuzzy("api", "rapid-api")!.hits).toEqual([6, 7, 8]);
});

test("opens on the shown space and Enter adds a tab there", () => {
  const v = view([space("a", "alpha"), space("b", "beta", { active: true }), space("c", "gamma")]);
  let tree = v.render();
  expect(find(tree, "nt-b").calls.bg).toEqual(["hover"]);
  tree.calls.on_key_down[0]({ key: "down", modifiers: {} }, cx);
  tree = v.render();
  expect(find(tree, "nt-c").calls.bg).toEqual(["hover"]);
  v.input.handlers.submit({}, cx);
  expect(commands).toEqual([["tab.new", { space: "c" }]]);
  expect(closed).toBe(1);
});

test("typing ranks spaces by fuzzy score and selects the best", () => {
  const v = view([space("a", "notes"), space("b", "herdr-app", { active: true }), space("c", "happy")]);
  v.render();
  type(v, "hap");
  expect(ids(v)).toEqual(["c", "b"]);
  const tree = v.render();
  expect(find(tree, "nt-c").calls.bg).toEqual(["hover"]);
  v.input.handlers.submit({}, cx);
  expect(commands).toEqual([["tab.new", { space: "c" }]]);
});

test("each word may match the name, machine, branch or folder", () => {
  const v = view([
    space("l", "api"),
    space("r", "prod/api", { name: "api", machine: "prod-box", folder: "/srv/api" }),
    space("w", "web", { branch: "feature/login" }),
  ]);
  type(v, "api prod");
  expect(ids(v)).toEqual(["r"]);
  type(v, "login");
  expect(ids(v)).toEqual(["w"]);
  type(v, "src web");
  expect(ids(v)).toEqual(["w"]);
  type(v, "this computer");
  expect(ids(v).sort()).toEqual(["home:", "l", "w"]);
});

test("no match shows a note and Enter does nothing", () => {
  const v = view([space("a", "alpha")]);
  type(v, "zzz");
  const tree = v.render();
  expect(find(tree, "nt-none")).toBeDefined();
  v.input.handlers.submit({}, cx);
  expect(commands).toEqual([]);
  expect(closed).toBe(0);
});

test("arrows and ctrl+n/p wrap, Escape closes", () => {
  const v = view([space("a", "alpha"), space("b", "beta")]);
  let tree = v.render();
  // a, b, then the new-space row for this computer.
  tree.calls.on_key_down[0]({ key: "up", modifiers: {} }, cx);
  expect(v.at).toBe(2);
  tree.calls.on_key_down[0]({ key: "n", modifiers: { control: true } }, cx);
  expect(v.at).toBe(0);
  tree.calls.on_key_down[0]({ key: "p", modifiers: { control: true } }, cx);
  expect(v.at).toBe(2);
  tree.calls.on_key_down[0]({ key: "escape", modifiers: {} }, cx);
  expect(closed).toBe(1);
});

test("long lists show a window that follows the selection and the wheel", () => {
  const v = view(Array.from({ length: 20 }, (_, i) => space(`s${i}`, `space-${i}`)));
  let tree = v.render();
  expect(find(tree, "nt-s0")).toBeDefined();
  expect(find(tree, "nt-s8")).toBeUndefined();
  tree.calls.on_key_down[0]({ key: "up", modifiers: {} }, cx);
  tree.calls.on_key_down[0]({ key: "up", modifiers: {} }, cx);
  tree = v.render();
  expect(find(tree, "nt-s19").calls.bg).toEqual(["hover"]);
  expect(find(tree, "nt-s0")).toBeUndefined();
  const list = find(tree, "nt-list");
  // Small touchpad deltas add up to whole rows.
  v.top = 0;
  v.at = 0;
  for (let i = 0; i < 5; i++) list.calls.on_scroll_wheel[0]({ delta: { y: -16 } }, cx);
  tree = v.render();
  expect(v.top).toBe(2);
  expect(find(tree, "nt-s2")).toBeDefined();
  expect(v.at).toBe(2);
});

test("matched characters are marked in the row", () => {
  const v = view([space("a", "herdr-app")]);
  type(v, "app");
  const tree = v.render();
  const marked: string[] = [];
  const walk = (e: Element) => {
    if (e?.calls?.text_color?.[0] === "accent") marked.push(e.nodes[0] as any);
    (e?.nodes ?? []).forEach(walk);
  };
  walk(find(tree, "nt-a"));
  expect(marked).toEqual(["app"]);
});

test("Cmd+Enter opens a new space in the picked space's folder and machine", () => {
  const v = view([space("a", "alpha"), space("r", "api", { machine: "prod-box", folder: "/srv/api", active: true })]);
  v.render();
  v.input.handlers.submit({ secondary: true }, cx);
  expect(commands).toEqual([["space.new", { machine: "prod-box", folder: "/srv/api" }]]);
  expect(closed).toBe(1);
});

test("the last rows start a new space at each machine's home", () => {
  const v = view([space("a", "alpha")]);
  v.machines = ["prod-box"];
  expect(ids(v)).toEqual(["a", "home:", "home:prod-box"]);
  type(v, "home prod");
  expect(ids(v)).toEqual(["home:prod-box"]);
  v.render();
  v.input.handlers.submit({}, cx);
  expect(commands).toEqual([["space.new", { machine: "prod-box" }]]);
  commands.length = 0;
  v.go(v.rows().find((r: any) => r.kind === "home"), true);
  expect(commands).toEqual([["space.new", { machine: "prod-box" }]]);
  commands.length = 0;
  type(v, "home");
  v.go(v.rows().find((r: any) => r.s.id === "home:"));
  expect(commands).toEqual([["space.new", { machine: "" }]]);
});

test("typing also finds existing tabs by their label, and Enter goes to one", () => {
  const v = view([
    space("a", "api", { tabs: [{ id: "a-1", name: "1", named: false }, { id: "a-2", name: "db migration", named: true }] }),
    space("w", "web", { tabs: [{ id: "w-1", name: "1", named: false }] }),
  ]);
  testPanes = [
    { tab: "a-1", terminal: "t1", title: "zsh", program: { name: "zsh", key: "zsh" } },
    { tab: "w-1", terminal: "t2", title: "✳ Fix login redirect", program: { name: "Claude", key: "claude", agent: true } },
  ];
  // No tab rows without a query.
  expect(v.rows().some((r: any) => r.kind === "tab")).toBe(false);
  type(v, "migration");
  expect(v.rows().map((r: any) => r.kind === "tab" ? r.tab.id : r.s.id)).toEqual(["a-2"]);
  // An unnamed agent tab matches its live title, as the tab bar shows it.
  type(v, "login redirect");
  const rows = v.rows();
  expect(rows[0].kind).toBe("tab");
  expect(rows[0].label).toBe("Fix login redirect");
  const tree = v.render();
  expect(find(tree, "nt-tab-w-1").calls.bg).toEqual(["hover"]);
  v.input.handlers.submit({}, cx);
  expect(commands).toEqual([["tab.select", { id: "w-1" }]]);
});

test("a tab row needs a word matching the tab itself, not only its space", () => {
  const v = view([space("a", "api", { tabs: [{ id: "a-1", name: "logs", named: true }] })]);
  type(v, "api");
  expect(v.rows().map((r: any) => r.kind)).toEqual(["space"]);
  type(v, "api logs");
  expect(v.rows().map((r: any) => r.kind)).toEqual(["tab"]);
});
