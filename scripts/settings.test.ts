import { test, expect } from "bun:test";
import { readFile } from "node:fs/promises";

// What a click in the Settings window writes to settings.json, without a window or a core.
const source = await readFile(new URL("../defaults/frame/settings/main.js", import.meta.url), "utf8");
// settings.json as the mod sees it through readTextFile / writeTextFile.
const disk: {
  raw: string | null;
  writes: number;
  fail?: string;
  readFail?: string;
  race?: string;
  beforeWrite?: () => Promise<void>;
  toasts: any[];
} = { raw: null, writes: 0, toasts: [] };

function resetDisk(raw: string | null, { fail, readFail, race }: Pick<typeof disk, "fail" | "readFail" | "race"> = {}) {
  Object.assign(disk, { raw, writes: 0, fail, readFail, race, beforeWrite: undefined, toasts: [] });
  shown.name = "example";
}

function delayNextWrite() {
  let signalStarted!: () => void;
  let release!: () => void;
  const started = new Promise<void>((resolve) => { signalStarted = resolve; });
  const released = new Promise<void>((resolve) => { release = resolve; });
  disk.beforeWrite = () => {
    disk.beforeWrite = undefined;
    signalStarted();
    return released;
  };
  return { started, release };
}
const shown = {
  name: "example",
  dropdown: false,
  options: {
    zebra: { kind: "switch", label: "Zebra", default: false },
    apple: { kind: "switch", label: "Apple", default: true },
    mode: { kind: "choice", label: "Sidebar button", default: "rail", choices: [
      { value: "rail", label: "Rail" }, { value: "hide", label: "Hide" },
    ] },
  },
};
const element: any = new Proxy({}, {
  get: () => () => element,
});
type Rendered = {
  items: (Rendered | string)[];
  id?: string;
  click?: (event: unknown, cx: unknown) => void;
};

function recordElement() {
  const node: Rendered = { items: [] };
  const proxy: any = new Proxy(node, {
    get(target, method) {
      if (method in target || method === "id" || method === "click") {
        if (method === "id" && !target.id) return (id: string) => { target.id = id; return proxy; };
        return Reflect.get(target, method);
      }
      if (method === "child") return (item: Rendered | string) => { node.items.push(item); return proxy; };
      if (method === "children") return (items: Rendered[]) => { node.items.push(...items); return proxy; };
      if (method === "when") return (yes: boolean, build: (el: Rendered) => void) => { if (yes) build(proxy); return proxy; };
      if (method === "on_click") return (action: Rendered["click"]) => { node.click = action; return proxy; };
      return () => proxy;
    },
  });
  return proxy;
}

function* renderedItems(node: Rendered | string): Iterable<Rendered | string> {
  yield node;
  if (typeof node !== "string") for (const child of node.items) yield* renderedItems(child);
}

function control(tree: Rendered | string, id: string) {
  return Array.from(renderedItems(tree)).find((item): item is Rendered => typeof item !== "string" && item.id === id);
}

function activeLayout(tree: Rendered, name: string) {
  const tile = `st-l-${name}`;
  const section = tree.items.find((item) => control(item, tile));
  expect(section).toBeDefined();
  return section!;
}

let record = false;
let platform = "linux";
let wslList: { code: number; stdout: string; stderr: string } | Error;
const commands: string[] = [];
let otherLayouts: Record<string, { title?: string }> = {};
const makeElement = () => record ? recordElement() : element;
let unavailable: Record<string, unknown> = {};
const values: Record<string, any> = {
  View: class {},
  div: makeElement,
  h_flex: makeElement,
  v_flex: makeElement,
  svg: makeElement,
  Popup: { new: makeElement },
  window: () => ({ platform }),
  updates: () => ({ core: { version: "0.1.22" } }),
  hc: async () => ({ code: 0, stdout: '{"machines":[]}', stderr: "" }),
  exec: async () => {
    if (wslList instanceof Error) throw wslList;
    return wslList;
  },
  layout: () => otherLayouts[shown.name] ?? shown,
  layouts: () => ["example", ...Object.keys(otherLayouts)],
  run: (cmd: string, args: { name: string }) => {
    commands.push(cmd);
    if (cmd === "layout.switch") shown.name = args.name;
  },
  layoutOptions: () => ({}),
  unavailableLayoutOptions: () => unavailable,
  shared: () => shown.name,
  appHome: () => "/home",
  notify: (n: any) => { disk.toasts.push(n); },
  readTextFile: async () => {
    if (disk.readFail) throw new Error(disk.readFail);
    return disk.raw;
  },
  writeTextFile: async (_path: string, text: string, expected: string | null) => {
    disk.writes++;
    if (disk.beforeWrite) await disk.beforeWrite();
    if (disk.fail) throw new Error(disk.fail);
    if (disk.race !== undefined) {
      disk.raw = disk.race;
      disk.race = undefined;
    }
    if (expected !== disk.raw) throw new Error("changed since read");
    disk.raw = text;
  },
};
const names = [...source.matchAll(/^import \{([^}]*)\}/gm)].flatMap(m => m[1].split(",").map(n => n.trim()));
const args = names.map(name => values[name] ?? (() => undefined));
const Settings = new Function(...names, source.replace(/^import .*;\n/gm, "").replace("export default class Settings", "return class Settings"))(...args);

function settled(invoke: (cx: unknown) => void) {
  return new Promise<void>((done) => {
    invoke({ spawn: (task: (cx: unknown) => Promise<void>) => task({ notify: done }) });
  });
}

async function change(raw: string | null, edit: (q: Record<string, any>) => void, fail?: string, readFail?: string) {
  resetDisk(raw, { fail, readFail });
  const view = new Settings();
  await settled((cx) => view.change(edit, cx));
  return { view, toasts: disk.toasts };
}

test("unavailable positions keep their row, explain why, and cannot be clicked", () => {
  record = true;
  unavailable = {
    zebra: { blocked: { off: ["usage"] }, active: "on" },
    mode: { blocked: { hide: ["panel"] }, active: "rail" },
  };
  try {
    const view = new Settings();
    const tree = view.layoutOptionRows({});
    const strings = [...renderedItems(tree)].filter((item) => typeof item === "string");
    expect(strings).toContain("Zebra");
    expect(strings).toContain("Requires mod: usage.");
    expect(strings).toContain("Requires mod: panel.");
    expect(control(tree, "st-opt-zebra-0")).toBeDefined();
    expect(control(tree, "st-opt-zebra-0")?.click).toBeUndefined();
    expect(control(tree, "st-opt-zebra-1")?.click).toBeFunction();
    expect(control(tree, "st-opt-mode-0")?.click).toBeFunction();
    expect(control(tree, "st-opt-mode-1")?.click).toBeUndefined();
  } finally {
    record = false;
    unavailable = {};
  }
});

test("a change writes settings.json, keeping what else it holds", async () => {
  const { view, toasts } = await change('{"font_size": 15}', (q) => { q.wsl = "Ubuntu"; });
  expect(JSON.parse(disk.raw!)).toEqual({ font_size: 15, wsl: "Ubuntu" });
  expect(view.person).toEqual({ font_size: 15, wsl: "Ubuntu" });
  expect(toasts).toEqual([]);
});

type Choice = (value: string, cx: unknown) => void;

function captureChoice(view: InstanceType<typeof Settings>, render: () => void) {
  let choose!: Choice;
  view.layoutOptionPicker = (_t: unknown, _id: string, _options: unknown, _selected: unknown, action: Choice) => {
    choose = action;
    return element;
  };
  render();
  return (value: string) => settled((cx) => choose(value, cx));
}

async function clickFirstOption(raw: string, race?: string, clicks = 1) {
  resetDisk(raw, { race });
  const view = new Settings();
  const labels: string[] = [];
  const actions: ((event: unknown, cx: unknown) => void)[] = [];
  view.row = (_t: unknown, label: string) => { labels.push(label); return element; };
  view.toggle = (_t: unknown, _id: string, _on: boolean, action: (event: unknown, cx: unknown) => void) => {
    actions.push(action);
    return element;
  };
  captureChoice(view, () => view.layoutOptionRows({}));
  expect(labels).toEqual(["Zebra", "Apple", "Sidebar button"]);
  await Promise.all(Array.from({ length: clicks }, () => settled((cx) => actions[0](null, cx))));
}

function layoutChoice(view: InstanceType<typeof Settings>) {
  view.row = () => element;
  view.toggle = () => element;
  return captureChoice(view, () => view.layoutOptionRows({}));
}

test("the Layout card follows a pick and brings its options with it", () => {
  resetDisk(null);
  otherLayouts = Object.fromEntries(Array.from({ length: 11 }, (_, i) => [
    `other-${i}`, { title: `Other ${i}` },
  ]));
  record = true;
  try {
    const view = new Settings();
    view.previews = {};
    view.layoutTitles = Object.fromEntries(Object.entries(otherLayouts).map(([name, { title }]) => [name, title]));
    const cx = { spawn() {}, notify() {} };
    const first = view.layoutPicker({}, cx);
    const firstActive = activeLayout(first, "example");
    expect(Array.from(renderedItems(firstActive))).toContain("Zebra");
    expect(control(firstActive, "st-opt-zebra")).toBeDefined();
    expect(control(firstActive, "st-l-other-0")).toBeUndefined();
    expect(Array.from(renderedItems(first))).toContain("11");
    const next = control(first, "st-l-other-0");
    expect(next).toBeDefined();
    next!.click!(null, cx);

    const second = view.layoutPicker({}, cx);
    const active = activeLayout(second, "other-0");
    expect(Array.from(renderedItems(active))).toContain("Other 0");
    expect(Array.from(renderedItems(active))).toContain("This layout has no options.");
    expect(control(second, "st-opt-zebra")).toBeUndefined();
    expect(control(active, "st-l-example")).toBeUndefined();
    expect(Array.from(renderedItems(second))).toContain("11");

    otherLayouts = { "other-0": otherLayouts["other-0"], "other-1": otherLayouts["other-1"] };
    const third = Array.from(renderedItems(view.layoutPicker({}, cx)));
    expect(third).toContain("2");
  } finally {
    record = false;
    otherLayouts = {};
  }
});

test("an option click can save when settings.json is empty", async () => {
  resetDisk("");
  await layoutChoice(new Settings())("hide");
  expect(JSON.parse(disk.raw!)).toEqual({ layouts: { example: { mode: "hide" } } });
  expect(disk.toasts).toEqual([]);
});

test("overlapping clicks keep the layout each control was rendered for", async () => {
  resetDisk('{"layouts":{"example":{"mode":"rail"},"other":{"mode":"hide"}},"keep":1}');
  const view = new Settings();
  const example = layoutChoice(view);
  const write = delayNextWrite();
  const pending = example("hide");
  await write.started;
  shown.name = "other";
  const other = layoutChoice(view);
  const second = other("rail");
  write.release();
  await Promise.all([pending, second]);
  expect(JSON.parse(disk.raw!)).toEqual({ layouts: { example: { mode: "hide" }, other: { mode: "rail" } }, keep: 1 });
  expect(disk.toasts).toEqual([]);
});

test("an option click retries a conflict and preserves unrelated choices", async () => {
  const raw = '{"layouts":{"example":{"retired":"keep"},"other":{"mode":"full"}},"outside":1}';
  const raced = '{"layouts":{"example":{"retired":"keep"},"other":{"mode":"full"}},"outside":2}';
  await clickFirstOption(raw, raced);
  expect(disk.writes).toBe(2);
  expect(JSON.parse(disk.raw!)).toEqual({
    layouts: { example: { retired: "keep", zebra: true }, other: { mode: "full" } },
    outside: 2,
  });
  expect(disk.toasts).toEqual([]);
});

test("two switch clicks before reload flip the latest saved value twice", async () => {
  await clickFirstOption('{"layouts":{"example":{"zebra":"retired","keep":1}}}', undefined, 2);
  expect(JSON.parse(disk.raw!)).toEqual({ layouts: { example: { zebra: false, keep: 1 } } });
  expect(disk.writes).toBeGreaterThanOrEqual(2);
  expect(disk.toasts).toEqual([]);
});

test("an option click leaves malformed settings maps alone", async () => {
  for (const raw of ['{"layouts":[]}', '{"layouts":{"example":[]}}']) {
    await clickFirstOption(raw);
    expect(disk.raw).toBe(raw);
    expect(disk.writes).toBe(0);
    expect(disk.toasts[0].body).toContain("must be an object");
  }
});

test("a broken settings.json is never written over, and says so", async () => {
  for (const raw of ['{"font_size": 15, "theme": "x",}', "null", "[]", "42", "{broken"]) {
    const { toasts } = await change(raw, (q) => { q.wsl = "Ubuntu"; });
    expect(disk.writes).toBe(0);
    expect(toasts).toEqual([{ title: "settings.json has errors: fix it first", level: "error" }]);
  }
});

test("a write that keeps failing is reported, not dropped", async () => {
  const { view, toasts } = await change("{}", (q) => { q.wsl = "Ubuntu"; }, "disk full");
  expect(disk.writes).toBe(3);
  expect(toasts).toEqual([{ title: "Not saved to settings.json", body: "disk full", level: "error" }]);
  expect(view.person?.wsl).toBeUndefined();
});

test("a settings.json that can't be read, or an edit that throws, says why", async () => {
  const unread = await change("{}", (q) => { q.wsl = "Ubuntu"; }, undefined, "permission denied");
  expect(disk.writes).toBe(0);
  expect(unread.toasts).toEqual([{ title: "Cannot read settings.json", body: "permission denied", level: "error" }]);

  const thrown = await change("{}", () => { throw new Error("no such section"); });
  expect(disk.writes).toBe(0);
  expect(thrown.toasts).toEqual([{ title: "Cannot read settings.json", body: "no such section", level: "error" }]);
});

test("Settings surfaces distro list failures and recovers without losing the selected distro", async () => {
  const view = new Settings();
  view.person = { wsl: "Ubuntu" };
  view.wslDistros = [];
  platform = "windows";
  try {
    wslList = new Error("wsl.exe unavailable");
    await view.loadMachines();
    expect(view.wslListError).toContain("Couldn't list WSL distros: Error: wsl.exe unavailable");
    expect(view.person.wsl).toBe("Ubuntu");
    wslList = { code: 1, stdout: "", stderr: "WSL is starting" };
    await view.loadMachines();
    expect(view.wslListError).toContain("WSL is starting");
    wslList = { code: 0, stdout: "Ubuntu\r\n日本語\r\nubuntu\r\ndocker-desktop\r\n", stderr: "" };
    await view.loadMachines();
    expect(view.wslListError).toBeNull();
    expect(view.wslDistros).toEqual(["Ubuntu", "日本語"]);
  } finally {
    platform = "linux";
  }
});

test("Settings WSL Restart runs app.restart without requesting an update", () => {
  const view = new Settings();
  view.person = { wsl: "Ubuntu" };
  view.wslDistros = ["Ubuntu"];
  view.machineList = [];
  commands.length = 0;
  record = true;
  platform = "windows";
  try {
    const restart = control(view.machines({}), "st-wsl-restart");
    expect(restart?.click).toBeFunction();
    restart!.click!(null, {});
    expect(commands).toEqual(["app.restart"]);
  } finally {
    record = false;
    platform = "linux";
  }
});

test("Settings saves the chosen distro at once and keeps what else settings.json holds", async () => {
  resetDisk('{"font":"Geist","core":"/home/Name With Space/hc"}');
  const view = new Settings();
  view.handle = { focus() {} };
  await view.load();
  await settled((cx) => view.selectWsl("Ubuntu", cx));
  const expected = { font: "Geist", core: "/home/Name With Space/hc", wsl: "Ubuntu" };
  expect(view.person).toEqual(expected);
  expect(JSON.parse(disk.raw!)).toEqual(expected);
});

test("Settings saves Windows as no distro", async () => {
  resetDisk('{"font":"Geist","wsl":"Ubuntu"}');
  const view = new Settings();
  view.handle = { focus() {} };
  await view.load();
  await settled((cx) => view.selectWsl(null, cx));
  expect(view.person).toEqual({ font: "Geist" });
  expect(JSON.parse(disk.raw!)).toEqual({ font: "Geist" });
});

const key = (keystroke: string, mods: Partial<Record<"shift" | "control" | "alt" | "platform" | "function", boolean>> = {}) => {
  const k = keystroke.split(/-(?=.)/).pop()!;
  return { key: k, keystroke, modifiers: { shift: false, control: false, alt: false, platform: false, function: false, ...mods } };
};

/** Presses `e` while the quick terminal's key is being recorded; what settings.json holds after. */
async function press(raw: string, e: ReturnType<typeof key>) {
  resetDisk(raw);
  const view = new Settings();
  Object.assign(view, { recording: true, keyError: null });
  let pending: Promise<void> | undefined;
  view.record(e, { spawn: (f: (cx: any) => Promise<void>) => { pending = f({ notify: () => {} }); } });
  await pending;
  return { view, saved: JSON.parse(disk.raw!) };
}

test("quick terminal keys read in words, modifiers in macOS's order", () => {
  const view = new Settings();
  expect(view.keyLabel("shift-escape")).toBe("Shift + Esc");
  expect(view.keyLabel("cmd-shift-.")).toBe("Shift + Command + .");
  expect(view.keyLabel("cmd-ctrl-alt-space")).toBe("Control + Option + Command + Space");
  expect(view.keyLabel("cmd--")).toBe("Command + -");
  expect(view.keyLabel("f13")).toBe("F13");
  expect(view.keyLabel("shift-shift")).toBe("Double-tap Shift");
  expect(view.keyLabel("cmd-cmd")).toBe("Double-tap Command");
});

test("drop-down options only take clicks while a drop-down layout or the scratch space is in use", () => {
  record = true;
  try {
    const view = new Settings();
    view.person = { quick_terminal: { key: "shift-shift" } };
    const ids = ["st-qt-height-minus", "st-qt-height-plus", "st-qt-full", "st-qt-slide", "st-qt-autohide", "st-qt-opacity-minus", "st-qt-opacity-plus", "st-qt-blur-minus", "st-qt-blur-plus"];
    for (const [layout, live, scratch] of [["main", false, false], ["example", false, false], ["dropdown", true, false], ["mydrop", true, false], ["main", true, true]] as const) {
      shown.name = layout;
      shown.dropdown = live && !scratch;
      view.person = { quick_terminal: { key: "shift-shift", scratch } };
      const page = view.quickTerminal({});
      for (const id of ids) expect([id, Boolean(control(page, id)?.click)]).toEqual([id, live]);
      expect(Boolean(control(page, "st-qt-use")?.click)).toBe(!live);
      expect(Boolean(control(page, "st-qt-key")?.click)).toBe(true);
    }
  } finally {
    record = false;
    shown.name = "example";
    shown.dropdown = false;
  }
});

test("tapping one modifier twice records a double-tap key; chords, slow taps and mixed modifiers don't", () => {
  const view = new Settings();
  const none = { shift: false, control: false, alt: false, platform: false };
  const shift = { ...none, shift: true };
  const taps = (steps: [number, object][]) => {
    view.tap = null;
    return steps.map(([ms, mods]) => view.tapped(mods, ms));
  };
  expect(taps([[0, shift], [80, none], [200, shift]])).toEqual([null, null, "shift-shift"]);
  expect(taps([[0, { ...none, platform: true }], [50, none], [120, { ...none, platform: true }]])).toEqual([null, null, "cmd-cmd"]);
  expect(taps([[0, shift], [80, none], [900, shift]])).toEqual([null, null, null]);
  expect(taps([[0, shift], [900, none], [950, shift]])).toEqual([null, null, null]);
  expect(taps([[0, shift], [80, none], [150, { ...none, alt: true }]])).toEqual([null, null, null]);
  expect(taps([[0, shift], [20, { ...shift, platform: true }], [40, none], [100, shift]])).toEqual([null, null, null, null]);
});

test("quick terminal steppers move in whole steps and stop at their ends", () => {
  const view = new Settings();
  expect(view.stepped(0.37, 100, 10, 100, 5)).toBe(0.42);
  expect(view.stepped(0.1, 100, 10, 100, 5)).toBe(0.15);
  expect(view.stepped(0.12, 100, 10, 100, -5)).toBe(0.1);
  expect(view.stepped(1, 100, 10, 100, 5)).toBe(1);
  expect(view.stepped(1, 100, 10, 100, -10)).toBe(0.9);
  expect(view.stepped(50, 1, 0, 100, -10)).toBe(40);
  expect(view.stepped(4, 1, 0, 100, -10)).toBe(0);
  expect(view.stepped(0.05, 100, 10, 100, -10)).toBe(0.05);
  expect(view.stepped(0.05, 100, 10, 100, 10)).toBe(0.15);
});

test("a recorded quick terminal key is written in keys.json's spelling, keeping the rest", async () => {
  const { view, saved } = await press('{"quick_terminal": {"height": 0.4}, "font_size": 15}', key("shift-escape", { shift: true }));
  expect(saved).toEqual({ quick_terminal: { height: 0.4, key: "shift-escape" }, font_size: 15 });
  expect(view.recording).toBe(false);
  expect(view.keyError).toBe(null);
});

test("recording takes no plain key, waits through a lone modifier, and Escape stops it", async () => {
  const before = '{"quick_terminal": {"key": "cmd-."}}';
  const plain = await press(before, key("a"));
  expect(plain.saved).toEqual({ quick_terminal: { key: "cmd-." } });
  expect(plain.view.recording).toBe(true);
  expect(plain.view.keyError).toBe("Hold Command, Control or Option with it, or use Shift+Esc, §, or an F key from F1 to F20.");
  const shiftA = await press(before, key("shift-a", { shift: true }));
  expect(shiftA.view.keyError).toBe("Hold Command, Control or Option with it, or use Shift+Esc, §, or an F key from F1 to F20.");
  const section = await press(before, key("§"));
  expect(section.view.keyError).toBeFalsy();
  const f21 = await press(before, key("f21"));
  expect(f21.view.keyError).toBe("macOS takes F keys up to F20.");
  const reset = await press(before, key("ctrl-alt-shift-escape", { control: true, alt: true, shift: true }));
  expect(reset.view.keyError).toBe("That's Herdr's reset key.");
  expect(reset.view.recording).toBe(true);
  expect(reset.saved).toEqual({ quick_terminal: { key: "cmd-." } });
  const modifier = await press(before, key("shift", { shift: true }));
  expect(modifier.view.recording).toBe(true);
  expect(modifier.view.keyError).toBe(null);
  const stop = await press(before, key("escape"));
  expect(stop.view.recording).toBe(false);
  expect(disk.writes).toBe(0);
  const fkey = await press(before, key("f13"));
  expect(fkey.saved).toEqual({ quick_terminal: { key: "f13" } });
});

test("shift with a symbol key is recorded as macOS reports it, and a typed symbol alone is refused", async () => {
  const cmdShiftDot = await press("{}", key("cmd->", { platform: true }));
  expect(cmdShiftDot.saved).toEqual({ quick_terminal: { key: "cmd->" } });
  const shiftSlash = await press("{}", key("?"));
  expect(shiftSlash.saved).toEqual({});
  expect(shiftSlash.view.recording).toBe(true);
  const shiftEsc = await press("{}", key("shift-escape", { shift: true }));
  expect(shiftEsc.saved).toEqual({ quick_terminal: { key: "shift-escape" } });
});
