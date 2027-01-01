import { afterAll, beforeEach, expect, setSystemTime, test } from "bun:test";
import { readFile } from "node:fs/promises";

// Exercise the shipped tab bars without a window or a core.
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

function sheetTabs(tabIds: string[], hidden?: string[]) {
  let ids = tabIds;
  const viewport = { width: 0, x: 0 };
  const scrolledTo: number[] = [];
  const picked: string[] = [];
  const overlays: string[][] = [];
  const scroll = {
    scroll_to_item: (index: number) => scrolledTo.push(index),
    offset: () => ({ x: viewport.x }),
    viewport_size: () => ({ width: viewport.width }),
  };
  const path = { move_to: () => path, line_to: () => path, close: () => path, build() {} };
  const globals = {
    ...values, v_flex: element,
    spaces: () => ids.length ? [{ active: true, tabs: ids.map(id => ({ id, named: true, name: id })) }] : [],
    props: () => ({ hidden }), closeOverlay() {},
    run: (_command: string, { id }: { id: string }) => picked.push(id),
    openOverlay: ({ props }: { props: { hidden: string[] } }) => overlays.push(props.hidden),
    ScrollHandle: { new: () => scroll },
    PathBuilder: { fill: () => path }, Background: { linear_gradient() {} },
    globalThis: { window: { paint_path: element } },
    SIDEBAR: { id: "sidebar" }, findNode: () => null, rememberWidth() {}, sidebarMode: () => "rail",
  };
  const SheetTabs = new Function(...Object.keys(globals), sheetSource.replace(/^import .*;\n/gm, "").replace("export default class Tabs", "return class Tabs"))(...Object.values(globals));
  const view = new SheetTabs();
  const pending = new Set<() => void>();
  const cx = {
    focus_handle: () => ({ focus() {} }),
    notify() {}, stop_propagation() {},
    timer: { after(_ms: number, callback: (context: unknown) => void) {
      const fire = () => { pending.delete(fire); callback(cx); };
      pending.add(fire);
      return { cancel: () => pending.delete(fire) };
    } },
  };
  view.init(undefined, cx);
  return {
    render: (tabs = ids): Element => { ids = tabs; return view.render(cx); },
    measureOnce: () => { for (const fire of [...pending]) fire(); },
    pending, cx, viewport, scroll, scrolledTo, picked, overlays,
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

// Exercise sheet-tabs with laid-out pill slots, zoom scaling, and two-frame reveals.
function liveSheet(initTabs: { id: string; w: number; active?: boolean }[], initStrip: number, opts?: {
  zoom?: number; deferReveal?: boolean; pillW?: (side: "left" | "right", n: number) => number;
}) {
  const zoom = opts?.zoom ?? 1, snap = (n: number) => Math.round(n * zoom);
  const px = (n: number) => Math.round((n / zoom) * 100) / 100;
  const pillW = opts?.pillW ?? ((side, n) => (side === "left" ? 29 : 35) + String(n).length * 7);
  let tabs = initTabs, strip = initStrip, space = "s1", offPx = 0, viewPx = 0, maxPx = 0;
  let queued: number | null = null, nextReveal: number | null = null, dirty = true;
  const sizes = new Map<string, number>(), scrolledTo: number[] = [], pills: [string | null, string | null][] = [];
  const timers = new Set<{ at: number; fire: () => void }>();
  const scroll = {
    scroll_to_item: (i: number) => { scrolledTo.push(i); queued = i; },
    offset: () => ({ x: Math.max(0, px(offPx)) }),
    viewport_size: () => ({ width: px(viewPx) }),
    content_size: () => ({ width: px(viewPx + maxPx) }),
  };
  const path = { move_to: () => path, line_to: () => path, close: () => path, build() {} };
  const globals = {
    ...values, v_flex: element, settings: () => ({ zoom }), props: () => ({}), closeOverlay() {}, openOverlay() {},
    spaces: () => tabs.length ? [{ id: space, active: true, tabs: tabs.map(t => ({ id: t.id, named: true, name: t.id, active: Boolean(t.active) })) }] : [],
    run: (cmd: string, args?: { id?: string }) => {
      if (cmd === "tab.prev" || cmd === "tab.next") {
        commands.push(cmd);
        const i = tabs.findIndex(t => t.active);
        if (i >= 0) {
          const next = (i + (cmd === "tab.next" ? 1 : tabs.length - 1)) % tabs.length;
          tabs = tabs.map((t, ix) => ({ ...t, active: ix === next }));
          dirty = true;
        }
      } else if (cmd === "tab.select" && args?.id) {
        tabs = tabs.map(t => ({ ...t, active: t.id === args.id }));
        dirty = true;
      }
    },
    ScrollHandle: { new: () => scroll }, PathBuilder: { fill: () => path }, Background: { linear_gradient() {} },
    globalThis: { window: { paint_path: element } }, SIDEBAR: { id: "sidebar" }, findNode: () => null, rememberWidth() {}, sidebarMode: () => "rail",
  };
  const SheetTabs = new Function(...Object.keys(globals), sheetSource.replace(/^import .*;\n/gm, "").replace("export default class Tabs", "return class Tabs"))(...Object.values(globals));
  const view = new SheetTabs();
  const cx = {
    focus_handle: () => ({ focus() {} }), notify() { dirty = true; }, stop_propagation() {},
    timer: { after(ms: number, cb: (c: unknown) => void) {
      const t = { at: now + ms, fire: () => { timers.delete(t); cb(cx); } };
      timers.add(t);
      return { cancel: () => timers.delete(t) };
    } },
  };
  view.init(undefined, cx);
  let root: Element;
  const tag = (side: string) => (root.findById(`more-${side}`)?.calls.accessibility_label?.[0] as string | undefined) ?? null;
  const reveal = (ix: number, widths: number[]) => {
    let left = 0;
    for (let i = 0; i < ix; i++) left += widths[i];
    const w = widths[ix] ?? 0;
    if (w > viewPx || left < offPx) offPx = left;
    else if (left + w > offPx + viewPx) offPx = left + w - viewPx;
  };
  const frame = () => {
    dirty = false;
    root = view.render(cx);
    const lTag = tag("left"), rTag = tag("right");
    const lMin = (root.findById("more-left-slot")?.calls.min_w?.[0] as number | undefined) ?? 0;
    const rMin = (root.findById("more-right-slot")?.calls.min_w?.[0] as number | undefined) ?? 0;
    const lPx = lTag ? snap(Math.max(lMin, pillW("left", parseInt(lTag, 10)))) : 0;
    const rPx = rTag ? snap(Math.max(rMin, pillW("right", parseInt(rTag, 10)))) : 0;
    const budgetPx = snap(strip), slotPx = tabs.map(t => snap(t.w)), totalPx = slotPx.reduce((a, b) => a + b, 0);
    viewPx = Math.min(totalPx, Math.max(0, budgetPx - lPx - rPx));
    maxPx = Math.max(0, totalPx - viewPx);
    if (opts?.deferReveal) {
      if (nextReveal !== null) { reveal(nextReveal, slotPx); nextReveal = null; }
      if (queued !== null) { nextReveal = queued; queued = null; }
    } else if (queued !== null) { reveal(queued, slotPx); queued = null; }
    offPx = Math.max(0, Math.min(offPx, maxPx));
    const next: [string, number][] = [
      ...(lTag ? [["more-left-slot", lPx] as [string, number]] : []),
      ...tabs.map((t, i): [string, number] => [`tab-slot-${t.id}`, slotPx[i]]),
      ["tab-scroll", viewPx],
      ...(rTag ? [["more-right-slot", rPx] as [string, number]] : []),
      ["tab-strip", Math.min(totalPx + lPx + rPx, budgetPx)],
      ["sheet-tab-row", budgetPx + 120],
    ];
    for (const k of [...sizes.keys()]) if (!next.some(([id]) => id === k)) sizes.delete(k);
    for (const [id, width] of next) if (sizes.get(id) !== width) {
      sizes.set(id, width);
      (root.findById(id)?.calls.on_size_change?.[0] as ((s: { width: number }, c: unknown) => void) | undefined)?.({ width }, cx);
    }
    pills.push([lTag, rTag]);
  };
  const flush = (ms = 30) => {
    now += ms; setSystemTime(new Date(now));
    let ran = false;
    for (const t of [...timers]) if (t.at <= now) { t.fire(); ran = true; }
    return ran;
  };
  const settle = () => { for (let i = 0; i < 12; i++) if (dirty || nextReveal !== null) frame(); else if (!flush(30) || !dirty) break; };
  const swipe = (dx: number, dy: number, phase = "moved", ms = 12, lines?: { x: number; y: number }) => {
    now += ms; setSystemTime(new Date(now));
    const move = lines ? lines.x * 20 || lines.y * 20 : dx || dy;
    if (phase !== "ended" && phase !== "cancelled" && move) offPx = Math.max(0, Math.min(maxPx, offPx - move * zoom));
    (root.calls.on_scroll_wheel[0] as (e: unknown, c: unknown) => void)({ delta: { x: dx, y: dy }, delta_lines: lines, touch_phase: phase }, cx);
  };
  settle();
  return {
    get off() { return px(offPx); }, get max() { return px(maxPx); }, get timers() { return timers.size; },
    get root() { return root; }, cx, view, scrolledTo, pills, frame, flush, settle, swipe,
    update(nextTabs = tabs, nextStrip = strip, nextSpace = space) { tabs = nextTabs; strip = nextStrip; space = nextSpace; dirty = true; },
  };
}

test("a sideways swipe with macOS zero-delta start, drift, and momentum never switches tabs", () => {
  const s = liveSheet([{ id: "a", w: 120, active: true }, { id: "b", w: 120 }, { id: "c", w: 120 }, { id: "d", w: 120 }], 300);
  s.swipe(0, 0, "started");
  s.swipe(-0.5, 2, "moved");
  for (let i = 0; i < 15; i++) s.swipe(-18, 6);
  s.swipe(0, 0, "ended");
  for (let i = 0; i < 8; i++) s.swipe(-2, 4);
  s.swipe(-20, 0, "moved", 20, { x: -1, y: 0.2 });
  expect(commands).toEqual([]);

  // Reversing right after an exact 20 px step switches back, and a post-step diagonal keeps followActive.
  s.swipe(0, 0, "started", 400);
  s.swipe(0, -20);
  s.frame();
  s.swipe(0, 25, "moved", 110);
  s.frame();
  s.swipe(-20, 2, "moved", 16);
  expect(commands).toEqual(["tab.next", "tab.prev"]);
  expect(s.view.followActive).toBe(true);
});

test("sideways scrolling never snaps back on pill resizes or later off-screen tab growth", () => {
  const s = liveSheet([
    { id: "t0", w: 100 }, { id: "t1", w: 100 }, { id: "t2", w: 90, active: true }, { id: "t3", w: 180 }, { id: "t4", w: 180 },
  ], 340);
  s.scrolledTo.length = 0;
  s.swipe(0, 0, "started");
  for (let i = 0; i < 20; i++) s.swipe(-25, 3, "moved", 40);
  s.settle();
  expect(s.off).toBe(s.max);
  expect(s.scrolledTo).toEqual([]);

  // >1 s later an off-screen agent tab grows (even while active tab is visible); the strip stays put.
  s.flush(2000);
  s.update([{ id: "t0", w: 205 }, { id: "t1", w: 180 }, { id: "t2", w: 90, active: true }, { id: "t3", w: 45 }, { id: "t4", w: 55 }]);
  s.settle();
  expect(s.scrolledTo).toEqual([]);

  // Clicking a clipped active tab or switching spaces re-arms followActive and reveals cleanly.
  s.swipe(140, 0, "started", 400);
  s.settle();
  (s.root.findById("tab-t2")!.calls.on_mouse_up[1] as (e: unknown, c: unknown) => void)({}, s.cx);
  s.settle();
  expect(s.scrolledTo).toContain(2);
  s.update([{ id: "s2-a", w: 90 }, { id: "s2-b", w: 90, active: true }], 340, "s2");
  s.settle();
  expect(s.pills.at(-1)).toEqual([null, null]);

  // Sub-threshold vertical drift (even with tiny initial transverse wobble) defers reveal, then restores once idle.
  const v = liveSheet([{ id: "a", w: 100 }, { id: "b", w: 100 }, { id: "c", w: 100 }, { id: "d", w: 100, active: true }], 340);
  v.scrolledTo.length = 0;
  v.swipe(0, 0, "started");
  v.swipe(1, 0.25);
  v.swipe(0, 13);
  v.flush(30);
  v.frame();
  expect(v.scrolledTo).toEqual([]);
  v.flush(260);
  v.settle();
  expect(v.scrolledTo).toContain(3);
});

test("reaching either end settles pill counts in one step without flashes or zoom 1.1 oscillation", () => {
  const s = liveSheet(["a", "b", "c", "d", "e"].map((id, i) => ({ id, w: 100, active: i === 2 })), 345);
  s.swipe(0, 0, "started");
  s.swipe(-120, 0);
  s.settle();
  s.pills.length = 0;
  s.swipe(-200, 0);
  s.settle();
  expect(s.pills.some(([l, r]) => l === "3 more tabs" && r === null)).toBe(false);
  expect(s.pills.at(-1)).toEqual(["2 more tabs", null]);

  s.pills.length = 0;
  s.swipe(300, 0);
  s.settle();
  expect(s.pills.map(([, r]) => r)).not.toContain("3 more tabs");
  expect(s.pills.at(-1)).toEqual([null, "2 more tabs"]);

  // Fractional zoom and proportional digit widths ("4 ›" wider than "5 ›", and 2-digit far-edge jumps) stay still.
  const z = liveSheet(Array.from({ length: 7 }, (_, i) => ({ id: `t${i}`, w: 100, active: i === 0 })), 342, {
    zoom: 1.1, pillW: (_side, n) => n === 4 ? 46 : n === 5 ? 43 : 44,
  });
  z.pills.length = 0;
  for (let i = 0; i < 6; i++) z.flush(30);
  expect(z.pills).toEqual([]);

  const far = liveSheet(Array.from({ length: 14 }, (_, i) => ({ id: `t${i}`, w: 39, active: i === 0 })), 194, {
    pillW: (side, n) => (side === "left" ? 27 : 33) + String(n).length * 5.5,
  });
  far.swipe(-60, 0, "started");
  far.settle();
  far.pills.length = 0;
  far.swipe(-500, 0);
  far.settle();
  expect(far.pills.some(([l, r]) => l === "11 more tabs" && r === null)).toBe(false);
  expect(far.pills.at(-1)).toEqual(["10 more tabs", null]);
});

test("a delayed two-frame reveal still refreshes overflow pills once it lands", () => {
  const s = liveSheet(Array.from({ length: 8 }, (_, i) => ({ id: `t${i}`, w: 100, active: i === 0 })), 340, { deferReveal: true });
  s.update(Array.from({ length: 8 }, (_, i) => ({ id: `t${i}`, w: 100, active: i === 5 })));
  s.frame();
  s.flush(30);
  expect(s.timers).toBe(1);
  s.settle();
  expect(s.pills.at(-1)).toEqual(["4 more tabs", "2 more tabs"]);
  expect(s.timers).toBe(0);
});
