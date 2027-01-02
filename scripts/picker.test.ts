import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

// Exercise the shipped view and its event handlers without a window or a core.
// Size callbacks use physical pixels, while element dimensions use zoomed units.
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
const source = await readFile(new URL("../defaults/mods/picker/main.js", import.meta.url), "utf8");
const element = () => new Element();
const commands: unknown[][] = [];
let testSpaces: any[] = [];
let testPanes: any[] = [];
let testAgents: any[] = [];
let testTerms: any[] = [];
let closed = 0;
const values: Record<string, any> = {
  View: class {}, div: element, svg: element, v_flex: element, h_flex: element,
  Input: { new: element }, InputState: { new: () => ({ handlers: {} as Record<string, any>, on(name: string, handler: any) { this.handlers[name] = handler; }, focus() {} }) },
  agents: () => testAgents, panes: () => testPanes, spaces: () => testSpaces, terminals: () => testTerms, theme: () => ({ hover: "hover" }),
  settings: () => ({ zoom: 1.2 }), props: () => ({}), shared: () => ({}),
  setShared() {}, closeOverlay() { closed++; }, openOverlay() {}, run(...args: unknown[]) { commands.push(args); }, hc() {},
};
const Picker = new Function(...Object.keys(values), source.replace(/^import .*;\n/gm, "").replace("export default class Picker", "return class Picker"))(...Object.values(values));
const cx = { notify() {}, stop_propagation() {}, timer: { after() {} }, focus_handle() {}, spawn() {} };
function picker(machines = 12) {
  testSpaces = [];
  testPanes = [];
  testAgents = [];
  testTerms = [];
  closed = 0;
  const view = new Picker();
  view.init({}, cx);
  view.machines = Array.from({ length: machines }, (_, i) => `machine-${i}`);
  return view;
}
function find(root: Element, id: string): Element {
  if (root?.calls?.id?.[0] === id) return root;
  for (const child of root?.nodes ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return undefined as any;
}
function measure(view: any, height: number) {
  const list = find(view.render(), "pk-list");
  expect(list).toBeDefined();
  list.calls.on_size_change[0]({ width: 500, height: height * 1.2 }, cx);
}

test("picker reveals keyboard selection in its measured, constrained list", () => {
  for (const [machines, height] of [[12, 144], [0, 48]]) {
    const view = picker(machines);
    measure(view, height);
    let tree = view.render();
    tree.calls.on_key_down[0]({ key: "up" }, cx);
    tree = view.render();
    const selected = find(tree, machines ? `pk-space-machine-${machines - 1}` : "pk-space-here");
    expect(selected.calls.top[0]).toBe(height - 32);
    expect(selected.calls.bottom[0]).toBe(0);
    const list = find(tree, "pk-list");
    expect(list.calls.h[0]).toBeLessThanOrEqual(320);
    list.calls.on_scroll_wheel[0]({ delta: { y: -1000 } }, cx);
    expect(find(view.render(), selected.calls.id[0])).toBeDefined();
    tree.calls.on_key_down[0]({ key: "down" }, cx);
    const first = find(view.render(), "pk-new");
    expect(first.calls.top[0]).toBeGreaterThanOrEqual(0);
    expect(first.calls.bottom[0]).toBeGreaterThanOrEqual(0);
  }
});

test("picker opens a tab with agents on its focused agent, else the one that needs you most", () => {
  const view = picker();
  commands.length = 0;
  const ctx = { id: "t1" };
  const agent = (address: string, status: string, focused = false) => ({ address, status, focused });
  view.go({ kind: "ctx", ctx, mine: [] });
  view.go({ kind: "ctx", ctx, mine: [agent("a", "idle")] });
  view.go({ kind: "ctx", ctx, mine: [agent("a", "idle"), agent("b", "blocked"), agent("c", "working")] });
  view.go({ kind: "ctx", ctx, mine: [agent("a", "idle", true), agent("b", "blocked")] });
  expect(commands).toEqual([
    ["tab.select", { id: "t1" }],
    ["agent.focus", { terminal: "a" }],
    ["agent.focus", { terminal: "b" }],
    ["agent.focus", { terminal: "a" }],
  ]);
});

test("picker space choices explicitly target this computer or the selected machine", () => {
  const view = picker();
  commands.length = 0;
  view.go({ kind: "space", machine: null });
  view.go({ kind: "space", machine: "cloud" });
  expect(commands).toEqual([
    ["space.new", { machine: "" }],
    ["space.new", { machine: "cloud" }],
  ]);
});

test("picker arrows reach earlier and Enter unfolds without closing or losing selection", () => {
  const view = picker(0);
  testSpaces = [
    { id: "busy", name: "busy", status: "working", tabs: [{ id: "busy-tab", name: "busy tab", active: true }], active: true },
    { id: "quiet", name: "quiet", tabs: [{ id: "quiet-tab", name: "quiet tab" }] },
  ];
  commands.length = 0;
  let tree = view.render();
  expect(view.at).toBe(0);
  tree.calls.on_key_down[0]({ key: "down" }, cx);
  tree = view.render();
  expect(find(tree, "pk-earlier").calls.bg).toEqual(["hover"]);
  view.input.handlers.submit({}, cx);
  tree = view.render();
  expect(view.showEarlier).toBe(true);
  expect(closed).toBe(0);
  expect(commands).toEqual([]);
  expect(find(tree, "pk-earlier").calls.bg).toEqual(["hover"]);
  tree.calls.on_key_down[0]({ key: "down" }, cx);
  tree = view.render();
  expect(find(tree, "pk-quiet-tab").calls.bg).toEqual(["hover"]);
  tree.calls.on_key_down[0]({ key: "up" }, cx);
  view.render();
  view.input.handlers.submit({}, cx);
  tree = view.render();
  expect(view.showEarlier).toBe(false);
  expect(find(tree, "pk-earlier").calls.bg).toEqual(["hover"]);
  tree.calls.on_key_down[0]({ key: "down" }, cx);
  view.render();
  view.input.handlers.submit({}, cx);
  expect(commands).toEqual([["tab.new"]]);
  expect(closed).toBe(1);
});

test("picker clicking earlier keeps selection on the toggle when rows shift", () => {
  const view = picker(0);
  testSpaces = [{ id: "quiet", name: "quiet", tabs: [{ id: "quiet-tab", name: "quiet tab" }] }];
  view.render();
  view.at = 2;
  find(view.render(), "pk-earlier").calls.on_click[0]({}, cx);
  let tree = view.render();
  expect(view.showEarlier).toBe(true);
  expect(find(tree, "pk-earlier").calls.bg).toEqual(["hover"]);
  expect(closed).toBe(0);
  tree.calls.on_key_down[0]({ key: "down" }, cx);
  tree = view.render();
  expect(find(tree, "pk-quiet-tab").calls.bg).toEqual(["hover"]);
});

test("picker search selects the first matching tab", () => {
  for (const busyMatches of [false, true]) {
    const view = picker(0);
    testSpaces = [
      { id: "busy", name: "busy", status: "working", tabs: [{ id: "busy-tab", name: busyMatches ? "match busy" : "busy tab" }] },
      { id: "quiet", name: "quiet", tabs: [{ id: "quiet-tab", name: "match quiet" }] },
    ];
    commands.length = 0;
    view.render();
    view.input.value = () => "match";
    view.input.handlers.change({}, cx);
    const tree = view.render();
    const id = busyMatches ? "busy-tab" : "quiet-tab";
    expect(find(tree, `pk-${id}`).calls.bg).toEqual(["hover"]);
    view.input.handlers.submit({}, cx);
    expect(commands).toEqual([["tab.select", { id }]]);
    expect(closed).toBe(1);
  }
});

test("picker hides earlier during search and restores it on whitespace", () => {
  const view = picker(0);
  testSpaces = [{ id: "quiet", name: "quiet", tabs: [{ id: "quiet-tab", name: "quiet tab" }] }];
  let tree = search(view, "quiet tab");
  expect(find(tree, "pk-earlier")).toBeUndefined();
  expect(find(tree, "pk-quiet-tab").calls.bg).toEqual(["hover"]);
  tree = search(view, "   ");
  expect(find(tree, "pk-earlier").calls.bg).toEqual(["hover"]);
  expect(find(tree, "pk-quiet-tab")).toBeUndefined();
});

test("picker preserves small pixel touchpad deltas", () => {
  const view = picker();
  const list = find(view.render(), "pk-list");
  for (const delta of [-1, -3.9, -4]) {
    view.scroll = 0;
    list.calls.on_scroll_wheel[0]({ delta: { y: delta } }, cx);
    expect(view.scroll).toBe(-delta);
  }
});

test("picker heads use the complete emoji in the colored avatar and keep the space label", () => {
  const view = picker(0);
  testSpaces = [
    { id: "gear", name: "⚙️ ops", status: "working", tabs: [{ id: "gear-tab", name: "notes" }] },
    { id: "peace", name: "✌🏻 peace", status: "working", tabs: [{ id: "peace-tab", name: "notes" }] },
    { id: "plain", name: "plain", status: "working", tabs: [{ id: "plain-tab", name: "build" }] },
  ];
  const tree = view.render();
  const head = (text: string, root: Element = tree): Element | undefined => {
    if (root?.nodes?.includes(text as any)) return root;
    for (const child of root?.nodes ?? []) {
      const found = head(text, child);
      if (found) return found;
    }
  };
  const gear = head("⚙️ ops")!;
  expect(gear).toBeDefined();
  expect(gear.nodes[0].nodes).toEqual(["⚙️"]);
  expect(gear.nodes[0].calls.bg).toBeDefined();
  const peace = head("✌🏻 peace")!;
  expect(peace.nodes[0].nodes).toEqual(["✌🏻"]);
  expect(peace.nodes[0].calls.bg).toBeDefined();
  const plain = head("plain")!;
  expect(plain.nodes[0].nodes).toEqual(["P"]);
  expect(plain.nodes[0].calls.bg).toBeDefined();
});

test("picker rows show and match the label the tab bar shows", () => {
  const view = picker(0);
  const claude = { key: "claude", name: "Claude Code", agent: true };
  testSpaces = [{ id: "api", name: "api", status: "working", tabs: [
    { id: "agent-tab", name: "1", named: false },
    { id: "shell-tab", name: "2", named: false },
    { id: "mine-tab", name: "fix login", named: true },
  ] }];
  testPanes = [
    { pane: "p1", terminal: "t1", tab: "agent-tab", title: "✳ Herdr session names", program: claude },
    { pane: "p2", terminal: "t2", tab: "shell-tab", title: "~/src/api", program: { key: "zsh", name: "zsh" } },
    { pane: "p3", terminal: "t3", tab: "mine-tab", title: "Other task", program: claude },
  ];
  commands.length = 0;
  let tree = view.render();
  expect(find(tree, "pk-agent-tab").nodes[1].nodes).toEqual(["Herdr session names"]);
  expect(find(tree, "pk-shell-tab").nodes[1].nodes).toEqual(["zsh"]);
  expect(find(tree, "pk-mine-tab").nodes[1].nodes).toEqual(["fix login"]);
  view.input.value = () => "session";
  view.input.handlers.change({}, cx);
  tree = view.render();
  expect(find(tree, "pk-agent-tab")).toBeDefined();
  expect(find(tree, "pk-shell-tab")).toBeUndefined();
  expect(find(tree, "pk-mine-tab")).toBeUndefined();
  view.input.handlers.submit({}, cx);
  expect(commands).toEqual([["tab.select", { id: "agent-tab" }]]);
});

function search(view: any, query: string) {
  view.input.value = () => query;
  view.input.handlers.change({}, cx);
  return view.render();
}

test("picker explains only the words missing from the row, across panes and live descendants", () => {
  const view = picker(0);
  testSpaces = [{ name: "Studio", status: "working", tabs: [{ id: "a", name: "Release", named: true }] }];
  testAgents = [{ tab: "a", address: "t1", program: { name: "Codex" } }];
  testPanes = [
    { tab: "a", terminal: "t1", title: "Cobalt" },
    { tab: "a", terminal: "t2", name: "Falcon builds" },
  ];
  testTerms = [
    { address: "t1", state: "live", name: "Rivet", title: "Quartz" },
    { address: "t2", state: "live" },
    { address: "t3", state: "live", parent: "t2" },
    { address: "t4", state: "live", parent: "t3", name: "Sparrow", title: "Juniper reports" },
    { address: "t5", state: "finished", parent: "t1", title: "gone" },
    { address: "t6", state: "live", parent: "t5", title: "orphan" },
  ];
  for (const name of ["Cobalt", "Falcon builds", "Rivet", "Quartz", "Sparrow", "Juniper reports"]) {
    const row = find(search(view, name), "pk-a");
    expect(row.nodes[2].nodes).toEqual([name]);
  }
  const visible = find(search(view, "CODEX   release studio"), "pk-a");
  expect(visible.nodes).toHaveLength(3);
  expect(visible.nodes[2].nodes).toEqual(["Codex"]);
  const mixed = find(search(view, "reports STUDIO falcon juniper"), "pk-a");
  expect(mixed.nodes[2].nodes).toEqual(["Juniper reports · Falcon builds"]);
  for (const q of ["gone", "orphan", "falcon missing"]) expect(find(search(view, q), "pk-a")).toBeUndefined();
  commands.length = 0;
  search(view, "sparrow");
  view.input.handlers.submit({}, cx);
  expect(commands).toEqual([["tab.select", { id: "a" }]]);
});

test("picker stops search at another pane even in a cycle and keeps team counts", () => {
  const view = picker(0);
  testSpaces = [{ name: "Studio", status: "working", tabs: [{ id: "a", name: "1" }, { id: "b", name: "2" }] }];
  testPanes = [{ tab: "a", terminal: "t1" }, { tab: "b", terminal: "t2" }];
  testAgents = [{ tab: "a", address: "t1", program: { name: "Codex" } }];
  testTerms = [
    { address: "t1", state: "live", parent: "t3" },
    { address: "t2", state: "live", parent: "t1", name: "Rivet" },
    { address: "t3", state: "live", parent: "t2", name: "Falcon" },
  ];
  const initial = view.rows();
  expect(find(search(view, "  \t "), "pk-a").nodes[2].nodes).toEqual(["Codex  +2"]);
  expect(view.rows()).toEqual(initial);
  expect(find(search(view, "1"), "pk-a").nodes[2].nodes).toEqual(["1"]);
  for (const q of ["falcon", "rivet"]) {
    const tree = search(view, q);
    expect(find(tree, "pk-a")).toBeUndefined();
    expect(find(tree, "pk-b")).toBeDefined();
  }
});

test("visible matches beat earlier hidden matches within and across spaces", () => {
  const view = picker(0);
  testSpaces = [
    { name: "Busy", status: "blocked", tabs: [{ id: "a", name: "Build", named: true }, { id: "b", name: "Docs", named: true }] },
    { name: "Quiet", tabs: [{ id: "c", name: "Falcon", named: true }] },
  ];
  testPanes = [{ tab: "a", title: "Falcon" }];
  const tree = search(view, "falcon");
  expect(find(tree, "pk-earlier")).toBeUndefined();
  expect(view.rows().filter((r: any) => r.kind === "ctx").map((r: any) => r.ctx.id)).toEqual(["c", "a"]);
  expect(find(tree, "pk-c").calls.bg).toEqual(["hover"]);
  commands.length = 0;
  view.input.handlers.submit({}, cx);
  expect(commands).toEqual([["tab.select", { id: "c" }]]);
  testSpaces[0].tabs[1].name = "Falcon docs";
  search(view, "falcon");
  expect(view.rows().filter((r: any) => r.kind === "ctx").map((r: any) => r.ctx.id)).toEqual(["b", "c", "a"]);
});
