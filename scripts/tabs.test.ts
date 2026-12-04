import { afterAll, beforeEach, expect, setSystemTime, test } from "bun:test";
import { readFile } from "node:fs/promises";

// Exercise the shipped tab bar without a window or a core.
type Handler = (event: unknown) => void;
class Element {
  nodes: Element[] = [];
  calls: Record<string, unknown[]> = {};
  findById(id: string): Element | undefined {
    if (this.calls.id?.[0] === id) return this;
    for (const child of this.nodes) {
      const found = child?.findById?.(id);
      if (found) return found;
    }
  }
  constructor() {
    const proxy: Element = new Proxy(this, {
      get: (target, key: string) => key in target ? Reflect.get(target, key) : (...args: unknown[]) => {
        if (key === "child") target.nodes.push(args[0] as Element);
        else if (key === "children") target.nodes.push(...(args[0] as Element[]));
        else if (key === "when") { if (args[0]) (args[1] as (el: Element) => void)(proxy); }
        else target.calls[key] = args;
        return proxy;
      },
    });
    return proxy;
  }
}
const source = await readFile(new URL("../defaults/mods/tabs/main.js", import.meta.url), "utf8");
const element = () => new Element();
const commands: string[] = [];
const store: Record<string, string> = {};
const values: Record<string, unknown> = {
  View: class {}, div: element, svg: element, image: element, h_flex: element,
  ScrollHandle: { new: () => ({ scroll_to_item() {} }) },
  spaces: () => [{ id: "s1", active: true, tabs: [{ id: "t1", name: "a" }, { id: "t2", name: "b", active: true }, { id: "t3", name: "c" }] }],
  panes: () => [], run(command: string) { commands.push(command); }, openOverlay() {}, theme: () => ({}),
  window: () => null, shared: () => null, layout: () => null, settings: () => ({ zoom: 1 }),
  localStorage: { getItem: (key: string) => store[key] ?? null, setItem(key: string, value: string) { store[key] = value; } },
};
function tabsClass(overrides: Record<string, unknown> = {}) {
  const globals = { ...values, ...overrides };
  return new Function(...Object.keys(globals), source.replace(/^import .*;\n/gm, "").replace("export default class Tabs", "return class Tabs"))(...Object.values(globals));
}
const Tabs = tabsClass();

let now = 1_000_000;
function wheel() {
  const view = new Tabs();
  view.init();
  // The mod is plain JS: its handler's shape is the documented ScrollWheelEvent listener.
  const handler = (view.render() as Element).calls.on_scroll_wheel[0] as Handler;
  return (y: number, touch_phase = "moved", lines?: number, ms = 8) => {
    now += ms;
    setSystemTime(new Date(now));
    handler({ delta: { x: 0, y }, delta_lines: lines === undefined ? undefined : { x: 0, y: lines }, touch_phase });
  };
}
beforeEach(() => { commands.length = 0; });
// Bun runs every test file in one process: give the later ones the real clock.
afterAll(() => setSystemTime());

test("a short touchpad swipe switches one tab", () => {
  const send = wheel();
  for (let i = 0; i < 12; i++) send(-6);
  expect(commands).toEqual(["tab.next"]);
});

test("a nudge below the threshold switches nothing", () => {
  const send = wheel();
  for (let i = 0; i < 3; i++) send(-5);
  expect(commands).toEqual([]);
});

test("each notch of a smooth-scrolling mouse switches one tab", () => {
  const send = wheel();
  // macOS smooths one notch into about 28 events of 1 px.
  for (let i = 0; i < 28; i++) send(-1, "moved", undefined, 10);
  send(-1, "moved", undefined, 700);
  for (let i = 0; i < 27; i++) send(-1, "moved", undefined, 10);
  expect(commands).toEqual(["tab.next", "tab.next"]);
});

test("a long swipe keeps switching, a tab per 60 px", () => {
  const send = wheel();
  // 20 px for the first tab, then 60 px each: 400 px is seven tabs.
  for (let i = 0; i < 40; i++) send(10, "moved", undefined, 40);
  expect(commands).toEqual(Array(7).fill("tab.prev"));
});

test("a fast flick shows each tab it passes for at least 100 ms", () => {
  const send = wheel();
  // 1200 px within 240 ms: enough for twenty tabs, time for three.
  for (let i = 0; i < 30; i++) send(-40);
  expect(commands).toEqual(["tab.next", "tab.next", "tab.next"]);
});

test("a pause or a turn starts a new gesture", () => {
  const send = wheel();
  for (let i = 0; i < 12; i++) send(-6);
  send(-30, "moved", undefined, 400);
  for (let i = 0; i < 4; i++) send(-5);
  for (let i = 0; i < 12; i++) send(6, "moved", undefined, 20);
  expect(commands).toEqual(["tab.next", "tab.next", "tab.prev"]);
});

test("each wheel notch switches one tab", () => {
  const send = wheel();
  send(-20, "moved", -1);
  send(-20, "moved", -1);
  send(2, "moved", 0.1);
  expect(commands).toEqual(["tab.next", "tab.next", "tab.prev"]);
});

const label = new Function("View", `${source.replace(/^import .*;\n/gm, "").replace("export default class Tabs", "class Tabs")}; return label;`)(class {});

const claude = { program: { name: "Claude Code", key: "claude", agent: true }, title: "my-task" };

test("opening an agent from the + menu leaves the tab label free to follow the shell and the next agent", async () => {
  const menuSource = await readFile(new URL("../defaults/mods/new-menu/main.js", import.meta.url), "utf8");
  const launches: { name?: string; space: string; argv: string[] }[] = [];
  const globals = {
    ...values, v_flex: element, keys: () => [], props: () => ({}), closeOverlay() {},
    run(command: string, args: typeof launches[number]) {
      expect(command).toBe("tab.new");
      launches.push(args);
    },
  };
  const Menu = new Function(...Object.keys(globals), menuSource.replace(/^import .*;\n/gm, "").replace("export default class NewMenu", "return class NewMenu"))(...Object.values(globals));
  const menu = new Menu();
  menu.agents = [{ ...claude.program, run: ["claude"], installed: true }];
  const root: Element = menu.render();
  (root.findById("claude")!.calls.on_click[0] as () => void)();
  (root.calls.on_key_down[0] as Handler)({ key: "1", modifiers: {} });

  expect(launches).toHaveLength(2);
  for (const launch of launches) {
    expect(launch.space).toBe("s1");
    expect(launch.argv).toEqual(["claude"]);
    const tab = { name: launch.name || "2", named: Boolean(launch.name) };
    expect(label(tab, { program: claude.program })).toBe("Claude Code");
    expect(label(tab, { program: { name: "bash" } })).toBe("bash");
    expect(label(tab, { program: { key: "codex", name: "Codex", agent: true } })).toBe("Codex");
  }
});

test("a tab Herdr named after its agent follows the agent's session title", () => {
  expect(label({ name: "Claude Code", named: true }, claude)).toBe("my-task");
  expect(label({ name: "", named: false }, claude)).toBe("my-task");
  expect(label({ name: "", named: false }, { ...claude, title: "✦ [web] login" })).toBe("[web] login");
  expect(label({ name: "Claude Code", named: true }, { ...claude, title: "renamed-task" })).toBe("renamed-task");
});

test("an empty OSC title published as the terminal address keeps the program label", () => {
  for (const terminal of ["t2", "remote/t2"]) {
    const lead = { ...claude, terminal, title: terminal };
    expect(label({ name: "2", named: false }, lead)).toBe("Claude Code");
    expect(label({ name: "Claude Code", named: true }, lead)).toBe("Claude Code");
    expect(label({ name: "fix login", named: true }, lead)).toBe("fix login");
    expect(label({ name: "2", named: false }, { ...lead, title: "renamed-task" })).toBe("renamed-task");
  }
});

test("a name the person gave stays", () => {
  expect(label({ name: "fix login", named: true }, claude)).toBe("fix login");
});

test("a title that says nothing new keeps the tab's own name", () => {
  expect(label({ name: "Claude Code", named: true }, { ...claude, title: "Claude Code" })).toBe("Claude Code");
  expect(label({ name: "Claude Code", named: true }, { ...claude, title: "me@build-box" })).toBe("Claude Code");
  expect(label({ name: "", named: false }, { ...claude, title: "" })).toBe("Claude Code");
  expect(label({ name: "", named: false }, { ...claude, title: "~/src/api" })).toBe("Claude Code");
  expect(label({ name: "", named: false }, { ...claude, title: "✦ /tmp" })).toBe("Claude Code");
});

test("a shell's title never replaces its tab's name", () => {
  const shell = { program: { name: "zsh", key: "zsh" }, title: "vim notes.md" };
  expect(label({ name: "", named: false }, shell)).toBe("zsh");
  expect(label({ name: "notes", named: true }, shell)).toBe("notes");
  expect(label({ name: "", named: false }, undefined)).toBe("Terminal");
});

test("a large tab bar reads panes once per redraw and follows the first agent in each tab", () => {
  const tabs = Array.from({ length: 125 }, (_, i) => ({ id: `t${i}`, active: i === 1 }));
  const otherTabs = Array.from({ length: 73 }, (_, i) => ({ id: `other${i}` }));
  const shell = { name: "zsh", agent: false };
  const shells = [...tabs.slice(1), ...otherTabs].map(tab => ({ tab: tab.id, program: shell }));
  const agent = { tab: "t1", program: claude.program, title: "First agent" };
  const panes = [...shells, agent, { ...agent, title: "Second agent" }, { tab: "t2", program: { ...shell, name: "bash" } }];
  let reads = 0;
  const View = tabsClass({
    spaces: () => [{ active: true, tabs }, { active: false, tabs: otherTabs }],
    panes: () => { reads++; return structuredClone(panes); },
  });
  const view = new View();
  view.init();
  const labels = (root: Element, id: string) => root.findById(`tab-${id}`)!.nodes.flatMap(child => child.nodes);
  const first = view.render();
  expect(reads).toBe(1);
  expect(labels(first, "t0")).toContain("Terminal");
  expect(labels(first, "t1")).toContain("First agent");
  expect(labels(first, "t2")).toContain("zsh");
  expect(labels(first, "t124")).toContain("zsh");
  agent.title = "Renamed agent";
  const next = view.render();
  expect(reads).toBe(2);
  expect(labels(next, "t1")).toContain("Renamed agent");
});
