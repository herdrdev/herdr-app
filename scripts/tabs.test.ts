import { afterAll, beforeEach, expect, setSystemTime, test } from "bun:test";
import { readFile } from "node:fs/promises";

// Exercise the shipped tab bars without a window or a core.
type Handler = (event: unknown) => void;
class Element {
  nodes: Element[] = [];
  calls: Record<string, unknown[]> = {};
  callLog: Array<[string, unknown[]]> = [];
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
        else { target.calls[key] = args; target.callLog.push([key, args]); }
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
const Tabs = new Function(...Object.keys(values), source.replace(/^import .*;\n/gm, "").replace("export default class Tabs", "return class Tabs"))(...Object.values(values));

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

const sheetSource = await readFile(new URL("../defaults/mods/sheet-tabs/main.js", import.meta.url), "utf8");

interface SheetTabsOptions {
  spaces?: () => unknown[];
  panes?: () => unknown[];
  keys?: () => Array<{ section: string; keys: string; action: string }>;
  tabHistory?: () => { index: number; back: Array<{ index: number; tab: string; space: string; machine: string | null }>; forward: Array<{ index: number; tab: string; space: string; machine: string | null }> };
  window?: () => unknown;
  props?: () => Record<string, unknown>;
  layout?: () => unknown;
  shared?: (key: string) => unknown;
}

function sheetTabs(tabIds: string[], hidden?: string[], opts: SheetTabsOptions = {}) {
  let ids = tabIds;
  const viewport = { width: 0, x: 0 };
  const scrolledTo: number[] = [];
  const picked: string[] = [];
  const ran: Array<[string, Record<string, unknown> | undefined]> = [];
  const overlays: string[][] = [];
  const overlaySpecs: Array<Record<string, unknown>> = [];
  let closedOverlays = 0;
  let stopCount = 0;
  const scroll = {
    scroll_to_item: (index: number) => scrolledTo.push(index),
    offset: () => ({ x: viewport.x }),
    viewport_size: () => ({ width: viewport.width }),
  };
  const path = { move_to: () => path, line_to: () => path, close: () => path, build() {} };
  const globals = {
    ...values, v_flex: element,
    Button: { new: (id: string) => element().id(id) },
    spaces: opts.spaces ?? (() => ids.length ? [{ id: "s1", name: "Main", active: true, tabs: ids.map(id => ({ id, named: true, name: id })) }] : []),
    panes: opts.panes ?? (() => []),
    keys: opts.keys ?? (() => []),
    tabHistory: opts.tabHistory ?? (() => ({ index: -1, back: [], forward: [] })),
    window: opts.window ?? (() => null),
    layout: opts.layout ?? (() => null),
    shared: opts.shared ?? (() => null),
    setShared() {},
    props: opts.props ?? (() => ({ hidden, overlay: "ov-1" })),
    closeOverlay() { closedOverlays++; },
    run: (command: string, args?: Record<string, unknown>) => {
      ran.push([command, args]);
      if (args && typeof args.id === "string") picked.push(args.id);
    },
    openOverlay: (spec: Record<string, unknown>) => {
      overlaySpecs.push(spec);
      const specProps = spec.props as { hidden?: string[] } | undefined;
      if (specProps?.hidden) overlays.push(specProps.hidden);
    },
    ScrollHandle: { new: () => scroll },
    PathBuilder: { fill: () => path }, Background: { linear_gradient() {} },
    globalThis: { window: { paint_path: element } },
    SIDEBAR: { id: "sidebar" }, DEFAULT_SIDEBAR_WIDTH: 240, expanded: (w: number) => w >= 120,
    findNode: (node: any, id: string) => node?.id === id ? node : node?.children?.find((c: any) => c.id === id) ?? null,
    rememberWidth() {}, sidebarMode: () => "rail", toggleSidebar() {},
  };
  const SheetTabs = new Function(...Object.keys(globals), sheetSource.replace(/^import .*;\n/gm, "").replace("export default class Tabs", "return class Tabs"))(...Object.values(globals));
  const view = new SheetTabs();
  const pending = new Set<() => void>();
  const cx = {
    focus_handle: () => ({ focus() {} }),
    notify() {},
    stop_propagation() { stopCount++; },
    timer: { after(_ms: number, callback: (context: unknown) => void) {
      const fire = () => { pending.delete(fire); callback(cx); };
      pending.add(fire);
      return { cancel: () => pending.delete(fire) };
    } },
  };
  view.init(undefined, cx);
  return {
    view,
    render: (tabs = ids): Element => { ids = tabs; return view.render(cx); },
    measureOnce: () => { for (const fire of [...pending]) fire(); },
    pending, cx, viewport, scroll, scrolledTo, picked, ran, overlays, overlaySpecs,
    get closedOverlays() { return closedOverlays; },
    get stopCount() { return stopCount; },
    resetStops() { stopCount = 0; },
  };
}

test("closing and moving tabs keeps overflow counts and popup targets tied to each tab", () => {
  const sheet = sheetTabs(["a", "b", "c", "d"]);
  const size = (root: Element, id: string, width: number) => {
    const handler = root.findById(id)!.calls.on_size_change[0] as (size: { width: number }, cx: unknown) => void;
    handler({ width }, sheet.cx);
  };
  const clickMore = (root: Element, side: string, count: number) => {
    const button = root.findById(`more-${side}`)!;
    expect(button.calls.accessibility_label).toEqual([`${count} more tabs`]);
    (button.calls.on_click[0] as () => void)();
  };
  const root = sheet.render();
  for (const [id, width] of [["a", 90], ["b", 70], ["c", 25], ["d", 35]] as const) size(root, `tab-slot-${id}`, width);
  Object.assign(sheet.viewport, { x: 120, width: 100 });
  sheet.measureOnce();
  clickMore(sheet.render(), "left", 2);
  expect(sheet.overlays.at(-1)).toEqual(["b", "a"]);

  sheet.render(["b", "c", "d"]);
  sheet.viewport.x = 30;
  sheet.measureOnce();
  const closed = sheet.render();
  expect(closed.findById("more-right")).toBeUndefined();
  clickMore(closed, "left", 1);
  expect(sheet.overlays.at(-1)).toEqual(["b"]);

  sheet.render(["b", "d", "c"]);
  sheet.viewport.x = 0;
  sheet.measureOnce();
  const moved = sheet.render();
  expect(moved.findById("more-left")).toBeUndefined();
  clickMore(moved, "right", 2);
  expect(sheet.overlays.at(-1)).toEqual(["d", "c"]);
});

test("an empty or collapsed strip leaves no retry timer and measures again when laid out", () => {
  const sheet = sheetTabs([]);
  const resize = (root: Element, width: number) => {
    const handler = root.findById("tab-scroll")!.calls.on_size_change[0] as (size: { width: number }, cx: unknown) => void;
    handler({ width }, sheet.cx);
  };
  resize(sheet.render(), 0);
  expect(sheet.pending.size).toBe(0);

  const collapsed = sheet.render(["a"]);
  expect(sheet.pending.size).toBe(1);
  sheet.measureOnce();
  expect(sheet.pending.size).toBe(0);

  const tabResized = collapsed.findById("tab-slot-a")!.calls.on_size_change[0] as (size: { width: number }, cx: unknown) => void;
  tabResized({ width: 100 }, sheet.cx);
  sheet.viewport.width = 50;
  resize(collapsed, 50);
  sheet.measureOnce();
  expect(sheet.render().findById("more-right")).toBeDefined();

  resize(sheet.render(), 30);
  expect(sheet.pending.size).toBe(1);
  sheet.render([]);
  expect(sheet.pending.size).toBe(0);
});

test("a long overflow menu scrolls to the keyboard selection in both directions", () => {
  const ids = Array.from({ length: 12 }, (_, i) => `tab-${i}`);
  const sheet = sheetTabs(ids, ids);
  const root = sheet.render();
  expect(root.calls.track_scroll).toEqual([sheet.scroll]);
  const press = root.calls.on_key_down[0] as (event: { key: string }, cx: unknown) => void;
  for (const key of ["up", "down", "down", "up", "up", "enter"]) press({ key }, sheet.cx);
  expect(sheet.scrolledTo).toEqual([11, 0, 1, 0, 11]);
  expect(sheet.picked).toEqual(["tab-11"]);
});

function mouseDownHandler(el: Element, button: string): ((e: unknown, cx: unknown) => void) | undefined {
  const entry = el.callLog.find(([name, args]) => name === "on_mouse_down" && args[0] === button);
  return entry?.[1][1] as ((e: unknown, cx: unknown) => void) | undefined;
}

test("sheet-tabs disabled back and forward buttons stop left and right clicks", () => {
  const sheet = sheetTabs(["a", "b"]);
  const root = sheet.render();
  for (const [id, tip] of [["history-back", "No previous tab"], ["history-forward", "No next tab"]] as const) {
    const btn = root.findById(id)!;
    expect(btn).toBeDefined();
    expect(btn.calls.tooltip).toEqual([tip]);
    expect(btn.calls.accessibility_label).toEqual([tip]);
    expect(btn.calls.opacity).toEqual([0.35]);
    expect(btn.calls.cursor_pointer).toBeUndefined();
    expect(btn.calls.on_click).toBeUndefined();

    sheet.resetStops();
    const left = mouseDownHandler(btn, "left");
    const right = mouseDownHandler(btn, "right");
    expect(left).toBeDefined();
    expect(right).toBeDefined();
    left!({}, sheet.cx);
    right!({}, sheet.cx);
    expect(sheet.stopCount).toBe(2);
    expect(sheet.overlaySpecs).toEqual([]);
    expect(sheet.ran).toEqual([]);
  }
});

test("sheet-tabs back and forward tooltips format targets and OS shortcuts", () => {
  const multiSpaces = () => [
    { id: "s1", name: "api", active: true, tabs: [{ id: "t1", named: true, name: "server" }, { id: "t2", named: true, name: "tests", active: true }] },
    { id: "s2", name: "web", active: false, tabs: [{ id: "t3", named: true, name: "Claude Code" }] },
  ];
  const samplePanes = () => [
    { tab: "t3", program: { name: "Claude Code", key: "claude", agent: true }, title: "build-ui" },
  ];
  const history = () => ({
    index: 1,
    back: [{ index: 0, tab: "t1", space: "s1", machine: null }],
    forward: [{ index: 2, tab: "t3", space: "s2", machine: null }],
  });

  // macOS shortcuts
  const mac = sheetTabs([], undefined, {
    spaces: multiSpaces,
    panes: samplePanes,
    tabHistory: history,
    window: () => ({ platform: "macos" }),
    keys: () => [
      { section: "global", keys: "ctrl-cmd-left", action: "tab.back" },
      { section: "global", keys: "ctrl-cmd-right", action: "tab.forward" },
    ],
  });
  const macRoot = mac.render();
  expect(macRoot.findById("history-back")!.calls.tooltip).toEqual(["Back: server (⌃⌘←)"]);
  expect(macRoot.findById("history-forward")!.calls.tooltip).toEqual(["Forward: web · build-ui (⌃⌘→)"]);

  // Linux / Windows shortcuts
  for (const platform of ["linux", "windows"]) {
    const other = sheetTabs([], undefined, {
      spaces: multiSpaces,
      panes: samplePanes,
      tabHistory: history,
      window: () => ({ platform }),
      keys: () => [
        { section: "global", keys: "alt-shift-left", action: "tab.back" },
        { section: "global", keys: "alt-shift-right", action: "tab.forward" },
      ],
    });
    const root = other.render();
    expect(root.findById("history-back")!.calls.tooltip).toEqual(["Back: server (Alt ⇧ ←)"]);
    expect(root.findById("history-forward")!.calls.tooltip).toEqual(["Forward: web · build-ui (Alt ⇧ →)"]);
  }

  // Unbound shortcuts omit parentheses
  const unbound = sheetTabs([], undefined, {
    spaces: multiSpaces,
    panes: samplePanes,
    tabHistory: history,
  });
  const unboundRoot = unbound.render();
  expect(unboundRoot.findById("history-back")!.calls.tooltip).toEqual(["Back: server"]);
  expect(unboundRoot.findById("history-forward")!.calls.tooltip).toEqual(["Forward: web · build-ui"]);
});

test("sheet-tabs enabled buttons run tab.back/tab.forward and guard empty right-click menus", () => {
  let liveHistory = {
    index: 1,
    back: [{ index: 0, tab: "t1", space: "s1", machine: null }],
    forward: [{ index: 2, tab: "t3", space: "s1", machine: null }],
  };
  const sheet = sheetTabs([], undefined, {
    spaces: () => [{
      id: "s1",
      name: "api",
      active: true,
      tabs: [
        { id: "t1", named: true, name: "one" },
        { id: "t2", named: true, name: "two", active: true },
        { id: "t3", named: true, name: "three" },
      ],
    }],
    tabHistory: () => liveHistory,
  });
  const root = sheet.render();
  const backBtn = root.findById("history-back")!;
  const fwdBtn = root.findById("history-forward")!;

  (backBtn.calls.on_click[0] as () => void)();
  (fwdBtn.calls.on_click[0] as () => void)();
  expect(sheet.ran).toEqual([["tab.back", undefined], ["tab.forward", undefined]]);

  // Right-click opens popup with only { historyMenu: side }.
  sheet.resetStops();
  mouseDownHandler(backBtn, "right")!({}, sheet.cx);
  mouseDownHandler(fwdBtn, "right")!({}, sheet.cx);
  expect(sheet.stopCount).toBe(2);
  expect(sheet.overlaySpecs).toEqual([
    { mod: "sheet-tabs", kind: "popup", width: 260, height: 64, props: { historyMenu: "back" } },
    { mod: "sheet-tabs", kind: "popup", width: 260, height: 64, props: { historyMenu: "forward" } },
  ]);

  // If live history becomes empty before right-click fires, do not open a popup.
  liveHistory = { index: 0, back: [], forward: [{ index: 1, tab: "gone", space: "s1", machine: null }] };
  sheet.overlaySpecs.length = 0;
  sheet.resetStops();
  mouseDownHandler(backBtn, "right")!({}, sheet.cx);
  mouseDownHandler(fwdBtn, "right")!({}, sheet.cx);
  expect(sheet.stopCount).toBe(2);
  expect(sheet.overlaySpecs).toEqual([]);
});

test("sheet-tabs history popup resolves live data, handles keys, and runs tab.history", () => {
  let backList = Array.from({ length: 12 }, (_, i) => ({
    index: 11 - i,
    tab: `t${11 - i}`,
    space: i % 2 === 0 ? "s1" : "s2",
    machine: null,
  }));
  let liveSpaces = [
    { id: "s1", name: "api", active: true, tabs: Array.from({ length: 6 }, (_, i) => ({ id: `t${i * 2 + 1}`, named: true, name: `tab-${i * 2 + 1}` })) },
    { id: "s2", name: "web", active: false, tabs: Array.from({ length: 6 }, (_, i) => ({ id: `t${i * 2}`, named: true, name: `tab-${i * 2}` })) },
  ];
  const sheet = sheetTabs([], undefined, {
    props: () => ({ historyMenu: "back", overlay: "hist-ov" }),
    spaces: () => liveSpaces,
    tabHistory: () => ({ index: 12, back: backList, forward: [] }),
  });
  expect(sheet.view.menu).toBeUndefined();
  expect(sheet.view.historyMenu).toBeDefined();

  const root = sheet.render();
  expect(root.calls.id).toEqual(["history-menu"]);
  const list = root.findById("history-menu-list")!;
  expect(list.calls.track_scroll).toEqual([sheet.scroll]);
  expect(list.nodes).toHaveLength(12);

  const press = root.calls.on_key_down[0] as (event: { key: string }, cx: unknown) => void;
  for (const key of ["up", "down", "down", "up", "up", "enter"]) press({ key }, sheet.cx);
  expect(sheet.scrolledTo).toEqual([11, 0, 1, 0, 11]);
  expect(sheet.closedOverlays).toBe(1);
  // Index 11 in backList is { index: 0, tab: "t0" }.
  expect(sheet.ran).toEqual([["tab.history", { index: 0, id: "t0" }]]);

  // Live shrink clamps selection and filters out closed tabs.
  backList = [
    { index: 1, tab: "t1", space: "s1", machine: null },
    { index: 0, tab: "t0", space: "s2", machine: null },
  ];
  liveSpaces = [
    { id: "s1", name: "api", active: true, tabs: [{ id: "t1", named: true, name: "renamed-one" }] },
    { id: "s2", name: "web", active: false, tabs: [] },
  ];
  const shrunk = sheet.render();
  const shrunkList = shrunk.findById("history-menu-list")!;
  expect(shrunkList.nodes).toHaveLength(1);
  expect(sheet.view.historyMenu.at).toBe(0);
  const row = shrunkList.findById("hist-1-t1")!;
  expect(row).toBeDefined();
  sheet.ran.length = 0;
  (row.calls.on_click[0] as () => void)();
  expect(sheet.closedOverlays).toBe(2);
  expect(sheet.ran).toEqual([["tab.history", { index: 1, id: "t1" }]]);

  // Escape closes without running any command.
  sheet.ran.length = 0;
  (shrunk.calls.on_key_down[0] as (event: { key: string }, cx: unknown) => void)({ key: "escape" }, sheet.cx);
  expect(sheet.closedOverlays).toBe(3);
  expect(sheet.ran).toEqual([]);
});

test("sheet-tabs accounts for navWidth in placement, compact, and tabRoom", () => {
  const sheet = sheetTabs(["a", "b"], undefined, {
    layout: () => ({ id: "root", children: [{ id: "sidebar", hidden: true }] }),
    shared: (key) => key === "workspace.panels" ? ["files", "changes"] : null,
  });
  const root = sheet.render();
  const childIds = root.nodes.map(n => n.calls.id?.[0] ?? n.nodes[0]?.calls.id?.[0]);
  expect(childIds.indexOf("restore-sidebar")).toBeGreaterThanOrEqual(0);
  expect(childIds.indexOf("history-nav")).toBe(childIds.indexOf("restore-sidebar") + 1);
  expect(childIds.indexOf("history-nav")).toBeLessThan(childIds.indexOf("tab-scroll"));

  // rowWidth = 370, left = 11, right = 12, restore = 28, navWidth = 54, captions = 0, tabNew = 28
  // => tabRoom = 370 - 11 - 12 - 28 - 54 - 28 = 237 (< 110 + 150 = 260, so panelLabels is false).
  // Without navWidth (54), tabRoom would have been 291 (>= 260, showing panel labels).
  const resize = root.calls.on_size_change[0] as (size: { width: number }, cx: unknown) => void;
  resize({ width: 370 }, sheet.cx);
  const narrow = sheet.render();
  const filesBtn = narrow.findById("panel-files")!;
  expect(filesBtn).toBeDefined();
  expect(filesBtn.calls.tooltip).toEqual(["Files"]);

  // Add 54px -> tabRoom = 291 (>= 260), panel labels appear and tooltip is omitted.
  resize({ width: 424 }, sheet.cx);
  const wide = sheet.render();
  const wideFiles = wide.findById("panel-files")!;
  expect(wideFiles).toBeDefined();
  expect(wideFiles.calls.tooltip).toBeUndefined();

  // showNav hides history-nav before dropping panel icons in narrow windows:
  // baseRoom = rowWidth - 11 - 12 - 28 - 28 = rowWidth - 79.
  // 110 + iconWidths (64) + 54 = 228.
  resize({ width: 306 }, sheet.cx);
  const noNav = sheet.render();
  expect(noNav.findById("history-nav")).toBeUndefined();
  expect(noNav.findById("panel-files")).toBeDefined();
  expect(noNav.findById("panel-files")!.calls.tooltip).toEqual(["Files"]);

  resize({ width: 307 }, sheet.cx);
  const withNav = sheet.render();
  expect(withNav.findById("history-nav")).toBeDefined();
  expect(withNav.findById("panel-files")).toBeDefined();

  // compact threshold uses base chrome without navWidth:
  // 168 - 11 - 12 - 0 - 28 - 28 = 89 (< 90 => compact: pl(4), pr(4))
  // 169 - 11 - 12 - 0 - 28 - 28 = 90 (>= 90 => not compact: pl(11), pr(12))
  resize({ width: 168 }, sheet.cx);
  const compactRow = sheet.render();
  expect(compactRow.calls.pl).toEqual([4]);
  expect(compactRow.calls.pr).toEqual([4]);
  expect(compactRow.findById("history-nav")).toBeUndefined();
  resize({ width: 169 }, sheet.cx);
  const nonCompactRow = sheet.render();
  expect(nonCompactRow.calls.pl).toEqual([11]);
  expect(nonCompactRow.calls.pr).toEqual([12]);
  expect(nonCompactRow.findById("history-nav")).toBeUndefined();
});
