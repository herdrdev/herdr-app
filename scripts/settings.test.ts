import { test, expect, mock } from "bun:test";

// What a click in the Settings window writes to settings.json, without a window or a core.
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
  bgColor?: string;
  click?: (event: unknown, cx: unknown) => void;
  mouseDowns?: Record<string, (event: unknown, cx: unknown) => void>;
};

function recordElement() {
  const node: Rendered = { items: [] };
  const proxy: any = new Proxy(node, {
    get(target, method) {
      if (method in target || method === "id" || method === "click" || method === "bgColor" || method === "mouseDowns") {
        if (method === "id" && !target.id) return (id: string) => { target.id = id; return proxy; };
        return Reflect.get(target, method);
      }
      if (method === "bg") return (color: string) => { target.bgColor = color; return proxy; };
      if (method === "child") return (item: Rendered | string) => { node.items.push(item); return proxy; };
      if (method === "children") return (items: Rendered[]) => { node.items.push(...items); return proxy; };
      if (method === "when") return (yes: boolean, build: (el: Rendered) => void) => { if (yes) build(proxy); return proxy; };
      if (method === "on_click") return (action: Rendered["click"]) => { node.click = action; return proxy; };
      if (method === "on_mouse_down") return (button: string, action: any) => { (node.mouseDowns ??= {})[button] = action; return proxy; };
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
let herdEnabled = true;
const overlayChanges: unknown[][] = [];
let wslList: { code: number; stdout: string; stderr: string } | Error;
const commands: string[] = [];
let otherLayouts: Record<string, { title?: string }> = {};
const makeElement = () => record ? recordElement() : element;
let unavailable: Record<string, unknown> = {};
const sharedStore: Record<string, unknown> = {};
let herdHc: ((args: string[]) => Promise<{ code: number; stdout: string; stderr: string }>) | undefined;
let remoteHandler: {
  load: () => any;
  saveRemote: (entry: any, original: string | null) => Promise<any>;
  removeRemote: (name: string) => Promise<any>;
  setActiveRemote: (name: string | null) => Promise<any>;
  testConnection: (entry: any) => Promise<any>;
  reconnectNow: () => any;
} | undefined;
let pickFilesHandler: ((opts?: any) => Promise<string[] | null>) | undefined;
mock.module("gpui-kit", () => ({ View: class {}, div: makeElement, svg: makeElement, image: makeElement, PathBuilder: {} }));
mock.module("gpui-base", () => ({
  h_flex: makeElement, v_flex: makeElement, TextView: {}, Popup: { new: makeElement },
  Scrollbar: { new: makeElement, vertical: makeElement },
  ScrollHandle: { new: () => ({ release() {} }) },
  InputState: {
    new: () => {
      let val = "";
      const listeners: Record<string, ((e: any, cx: any) => void)[]> = {};
      return {
        on(ev: string, fn: (e: any, cx: any) => void) { (listeners[ev] ??= []).push(fn); },
        set_value(next: string) { val = next; },
        value() { return val; },
        focus() {},
        blur() {},
        set_selected_range() {},
        emit(ev: string, cx: any) { for (const fn of listeners[ev] ?? []) fn({}, cx); },
      };
    },
  },
  Input: { new: makeElement },
}));
mock.module("herdr", () => ({
  theme: () => ({ background: "#17191d", foreground: "#eeeeef", border: "#ffffff18", blocked: "#f0705f", ansi2: "#4ade80", accent: "#60a5fa", input: "#ffffff30" }), themes: () => [], fonts: () => [], settings: () => ({ zoom: 1 }),
  telemetry: () => ({}), playSound: () => {}, props: () => ({ overlay: "settings" }),
  closeOverlay: (id: string) => overlayChanges.push(["close", id]),
  openOverlay: (spec: unknown) => overlayChanges.push(["open", spec]),
  nextCommand: () => new Promise(() => {}),
  window: () => ({ platform }),
  updates: () => ({ app: {}, core: { version: "0.1.22" } }),
  hc: async (args: string[]) => herdHc ? herdHc(args) : ({ code: 0, stdout: '{"machines":[]}', stderr: "" }),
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
  shared: (key: string) => key === "herd.enabled" ? herdEnabled : key in sharedStore ? sharedStore[key] : shown.name,
  home: () => "/home", appHome: () => "/home", setShared: (key: string, val: unknown) => { sharedStore[key] = val; },
  notify: (n: any) => { disk.toasts.push(n); },
  pickFiles: async (opts?: any) => pickFilesHandler ? pickFilesHandler(opts) : null,
  remote: {
    load: () => remoteHandler ? remoteHandler.load() : { remotes: [], active_remote: null, remote_errors: [], active_remote_error: null },
    saveRemote: (entry: any, original: string | null) => remoteHandler!.saveRemote(entry, original),
    removeRemote: (name: string) => remoteHandler!.removeRemote(name),
    setActiveRemote: (name: string | null) => remoteHandler!.setActiveRemote(name),
    testConnection: (entry: any) => remoteHandler!.testConnection(entry),
    reconnectNow: () => remoteHandler!.reconnectNow(),
  },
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
}));
const { default: Settings } = await import("../defaults/frame/settings/main.js");
const { palette } = await import("../defaults/frame/settings/ui.js");
const { surfaces } = await import("../defaults/mods/machine-add/main.js");

function contrastRatio(a: string, b: string) {
  const luminance = (hex: string) => [0.2126, 0.7152, 0.0722].reduce((sum, weight, i) => {
    const offset = 1 + i * 2;
    const channel = parseInt(hex.slice(offset, offset + 2), 16) / 255;
    return sum + weight * (channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4);
  }, 0);
  const [dark, light] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (light + 0.05) / (dark + 0.05);
}

const win98 = (await Bun.file(new URL("../defaults/themes/win98.json", import.meta.url)).json()).colors;
test.each([
  ["Graphite", { background: "#17191d", popover: "#25272b", foreground: "#eeeeef", muted: "#98999b", border: "#ffffff18", blocked: "#f0705f" }],
  ["Paper", { background: "#ffffff", popover: "#ffffff", foreground: "#1b1b1e", muted: "#69696b", border: "#00000017", blocked: "#c93c2c" }],
  ["Win98", win98],
])("%s keeps Settings and Add a machine readable", (name, theme) => {
  const settingsColors = palette(theme);
  const addColors = surfaces(theme);
  for (const colors of [settingsColors, addColors]) {
    for (const surface of [colors.canvas, colors.card]) {
      for (const text of [colors.foreground, colors.muted, colors.dim, colors.danger]) {
        expect(contrastRatio(text, surface)).toBeGreaterThanOrEqual(4.5);
      }
    }
  }
  expect(settingsColors).toMatchObject(addColors);
  if (name === "Win98") {
    expect(settingsColors.card).toBe(theme.popover);
    expect(settingsColors.canvas).not.toBe(settingsColors.card);
  }
});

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
  return view;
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
    const view = await clickFirstOption(raw);
    expect(disk.raw).toBe(raw);
    expect(disk.writes).toBe(0);
    expect(view.settingsErrors["layout:example:zebra"]).toContain("must be an object");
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
    await view.loadWsl();
    expect(view.wslListError).toContain("Couldn't list WSL distros: Error: wsl.exe unavailable");
    expect(view.person.wsl).toBe("Ubuntu");
    wslList = { code: 1, stdout: "", stderr: "WSL is starting" };
    await view.loadWsl();
    expect(view.wslListError).toContain("WSL is starting");
    wslList = { code: 0, stdout: "Ubuntu\r\n日本語\r\nubuntu\r\ndocker-desktop\r\n", stderr: "" };
    await view.loadWsl();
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

test("Your herd keeps the paused cloud link and gates setup and invites by core state", () => {
  const view = new Settings();
  const t = { dim: "#aaa", working: "#aa0", border: "#333", background: "#111" };
  record = true;
  try {
    view.herd = { joined: true, admin: true, relay_state: "cut", sync_state: "connected" };
    let tree = view.herdStatus(t);
    expect(Array.from(renderedItems(tree))).toContain("Relay access paused");
    expect(control(tree, "st-herd-cloud")?.click).toBeDefined();
    expect(control(view.machineHeaderAction(t), "st-herd-invite")?.click).toBeDefined();

    view.herd = { joined: true, admin: false, mode: "hosted", sync_state: "connected" };
    tree = view.herdStatus(t);
    expect(control(view.machineHeaderAction(t), "st-herd-invite")?.click).toBeDefined();
    expect(Array.from(renderedItems(tree))).toContain("Limited access · only herd admins can invite devices and manage access.");

    view.herd.admin = true;
    expect(control(view.machineHeaderAction(t), "st-herd-invite")?.click).toBeDefined();
    view.herd = { joined: false };
    expect(control(view.machineHeaderAction(t), "st-herd-setup")?.click).toBeDefined();
  } finally { record = false; }
});

test("limited and last-admin devices cannot change the admin toggle", () => {
  const view = new Settings();
  const desktop = { key: "desktop", name: "Desktop", inbound: "everyone", outbound: "everyone", admin: true };
  const phone = { key: "phone", name: "Phone", inbound: "nobody", outbound: "desktop", expires_at: 4_000_000_000, admin: false };
  const t = { muted: "#ccc", blocked: "#f00", border: "#333", background: "#111" };
  view.herd = { admin: true, members: [desktop, phone] };
  record = true;
  try {
    const limited = view.deviceDetail(t, phone);
    expect(control(limited, "st-device-admin")?.click).toBeUndefined();
    expect(control(limited, "st-device-scope-desktop")?.click).toBeDefined();
    expect(control(limited, "st-device-extend")?.click).toBeDefined();
    expect(control(view.deviceDetail(t, desktop), "st-device-admin")?.click).toBeUndefined();

    phone.outbound = "everyone";
    phone.expires_at = 0;
    const calls: string[][] = [];
    view.herdAction = (args: string[]) => calls.push(args);
    control(view.deviceDetail(t, phone), "st-device-admin")?.click?.(null, null);
    expect(calls).toEqual([["machine", "access", "phone", "--admin", "on"]]);

    view.herd.admin = false;
    const readOnly = view.deviceDetail(t, phone);
    expect(control(readOnly, "st-device-admin")?.click).toBeUndefined();
    expect(control(readOnly, "st-herd-danger")).toBeUndefined();
  } finally { record = false; }
});

test("Your herd keeps SSH add available when it cannot offer setup or invites", () => {
  const view = new Settings();
  view.person = {};
  view.machineList = [];
  const tabs: string[] = [];
  view.openMachineAdd = (tab: string) => tabs.push(tab);
  const t = { working: "#aa0", border: "#333", background: "#111" };
  record = true;
  try {
    for (const status of [
      undefined,
      { error: { kind: "usage" } },
      { joined: true, admin: false, sync_state: "connected" },
      { joined: true, admin: true, sync_state: "offline" },
      { joined: true, admin: true, sync_state: "connected", relay_state: "cut" },
      { joined: true, admin: true, sync_state: "removed" },
      { joined: true, admin: true, sync_state: "connected", equivocated: true },
    ]) {
      view.herd = status;
      const tree = view.machines(t);
      expect(control(tree, "st-herd-setup")).toBeUndefined();
      expect(control(tree, "st-m-add-ssh")).toBeUndefined();
      const headerBtn = view.machineHeaderAction(t);
      expect(headerBtn).toBeDefined();
      headerBtn!.click!(null, {});
    }
    expect(tabs).toEqual(Array(7).fill("ssh"));

    for (const status of [{ joined: false }, { joined: true, admin: true, sync_state: "connected" }]) {
      view.herd = status;
      expect(control(view.machines(t), "st-m-add-ssh")).toBeUndefined();
    }
  } finally { record = false; }
});

test("legacy SSH remove stays compatible and switching requires a confirmed herd member", async () => {
  const view = new Settings();
  const t = { muted: "#ccc", accent: "#abc", border: "#333", background: "#111" };
  const machine = { name: "lab", target: "user@lab", state: "connected", shadows_network: "lab-peer" };
  const member = { name: "lab-peer", key: "peer" };
  view.machineBusy = {};
  view.machineResults = {};
  view.handle = { focus() {} };
  view.loadMachines = async () => {};
  let task: Promise<void> | undefined;
  const cx = { notify() {}, spawn(run: (cx: any) => Promise<void>) { task = run(cx); } };
  const calls: string[][] = [];
  herdHc = async (args) => { calls.push(args); return { code: 0, stdout: "{}", stderr: "" }; };
  record = true;
  try {
    view.herd = { joined: false };
    expect(control(view.machineRow(t, machine), "st-switch-lab")).toBeUndefined();
    view.machineAction("lab", "rm", cx);
    await task;
    expect(calls).toEqual([["machine", "rm", "lab"]]);

    view.herd = { admin: true, joined: true, members: [member] };
    const shadowed = view.machineRow(t, machine);
    expect(control(shadowed, "st-m-rm-lab")).toBeUndefined();
    control(shadowed, "st-switch-lab")?.click?.(null, cx);
    await task;
    expect(calls.at(-1)).toEqual(["--json", "machine", "rm", "--ssh", "lab"]);
  } finally { record = false; herdHc = undefined; }
});

test("Escape dismisses the picker, confirm strip, and device page before closing Settings", () => {
  const view = new Settings();
  const cx = { notify() {} };
  view.handle = { focus() {} };
  view.stack = [{ key: "desktop", name: "Desktop" }];
  view.picking = "wsl";
  view.herdConfirm = "danger:machine:rm:desktop";
  overlayChanges.length = 0;

  view.dismiss(cx);
  expect(view.picking).toBeNull();
  expect(view.herdConfirm).toBeTruthy();
  expect(view.stack).toHaveLength(1);
  view.dismiss(cx);
  expect(view.herdConfirm).toBeNull();
  expect(view.stack).toHaveLength(1);
  view.dismiss(cx);
  expect(view.stack).toHaveLength(0);
  expect(overlayChanges).toEqual([]);
  view.dismiss(cx);
  expect(overlayChanges).toEqual([["close", "settings"]]);
});

test("Leave this herd explains who can remove this computer", () => {
  const view = new Settings();
  view.person = {};
  const description = (admin: boolean, others: boolean[]) => {
    view.herd = { joined: true, admin, members: [
      { is_self: true, admin }, ...others.map(admin => ({ admin, blocked: true })),
    ] };
    return Array.from(renderedItems(view.machines({})));
  };
  record = true;
  try {
    expect(description(true, [true])).toContain("This computer will remove itself from your herd and need a new invite to rejoin.");
    expect(description(true, [false])).toContain("This computer is the last admin. Make another device an admin first, or leave locally.");
    expect(description(false, [true])).toContain("This computer will lose access to your herd. An admin will still need to remove it from the herd.");
    expect(description(true, [])).toContain("This computer will lose access to your herd and need a new invite to rejoin.");
  } finally { record = false; }
});

test("only a failed leave offers to forget this computer locally", async () => {
  const view = new Settings();
  view.refreshMachines = async () => {};
  let task: Promise<void> | undefined;
  const cx = { notify() {}, spawn(run: (cx: any) => Promise<void>) { task = run(cx); } };
  const calls: string[][] = [];
  herdHc = async args => {
    calls.push(args);
    return args.includes("--local-only") ? { code: 0, stdout: "{}", stderr: "" }
      : { code: 1, stdout: "", stderr: "Offline" };
  };
  const render = (args = ["network", "leave"]) => view.herdDanger({}, "Leave", "", args);
  const confirm = async (args?: string[]) => {
    control(render(args), "st-herd-danger")!.click!(null, cx);
    control(render(args), "st-herd-confirm-confirm")!.click!(null, cx);
    await task;
  };
  const fallback = "st-herd-leave-local";
  record = true;
  try {
    expect(control(render(), fallback)).toBeUndefined();
    await confirm();
    expect(Array.from(renderedItems(render()))).toContain("Offline");
    const stale = control(render(), fallback)!.click!;
    expect(view.cancelHerdEdit()).toBe(true);
    expect(control(render(), fallback)).toBeUndefined();
    stale(null, cx);
    expect(calls).toEqual([["--json", "network", "leave"]]);
    await confirm();
    view.leaveHerd();
    expect(control(render(), fallback)).toBeUndefined();
    const pending = confirm();
    view.leaveHerd();
    await pending;
    expect(control(render(), fallback)).toBeUndefined();
    view.stack = [];
    view.handle = { focus() {} };
    const leaving = confirm();
    view.pushDevice({ key: "desktop", name: "Desktop" }, cx);
    await leaving;
    view.dismiss(cx);
    expect(view.stack).toHaveLength(0);
    expect(control(render(), fallback)).toBeUndefined();
    await confirm();
    control(render(), fallback)!.click!(null, cx);
    await task;
    expect(calls.at(-1)).toEqual(["--json", "network", "leave", "--local-only"]);
    expect(control(render(), fallback)).toBeUndefined();
    const remove = ["machine", "rm", "desktop"];
    await confirm(remove);
    expect(calls.at(-1)).toEqual(["--json", ...remove]);
    expect(control(render(remove), fallback)).toBeUndefined();
  } finally { record = false; herdHc = undefined; }
});

test("leaving the herd requires a separate confirmation control", () => {
  const view = new Settings();
  const cx = { notify() {} };
  const actions: string[][] = [];
  const args = ["network", "leave"];
  view.herdAction = (args: string[]) => actions.push(args);
  const render = () => view.herdDanger({ blocked: "#f00" }, "Leave this herd", "Requires a new invite.", args);
  record = true;
  try {
    const first = render();
    expect(control(first, "st-herd-confirm-confirm")).toBeUndefined();
    const trigger = control(first, "st-herd-danger")!.click!;
    trigger(null, cx);
    trigger(null, cx);
    const armed = render();
    expect(control(armed, "st-herd-danger")).toBeUndefined();
    expect(actions).toEqual([]);
    const confirm = control(armed, "st-herd-confirm-confirm")!.click!;
    control(armed, "st-herd-confirm-cancel")!.click!(null, cx);
    confirm(null, cx);
    expect(actions).toEqual([]);
    trigger(null, cx);
    control(render(), "st-herd-confirm-confirm")!.click!(null, cx);
    expect(actions).toEqual([args]);
  } finally { record = false; }
});

test("broken settings.json shows a warning with the current section", async () => {
  const view = new Settings();
  const previous = globalThis.window;
  Object.assign(globalThis, { window: { viewport_size: () => ({ width: 1280, height: 820 }) } });
  view.stack = [];
  view.section = "alerts";
  view.handle = { focus() {} };
  const cx = { notify() {} };
  record = true;
  try {
    resetDisk("{broken");
    await view.load();
    expect([...renderedItems(view.render(cx))]).toContain("settings.json has errors. Check settings.error before making changes.");
    resetDisk('{"sounds":{"enabled":false}}');
    await view.load();
    expect([...renderedItems(view.render(cx))]).not.toContain("settings.json has errors. Check settings.error before making changes.");
  } finally {
    record = false;
    Object.assign(globalThis, { window: previous });
  }
});

test("Add a machine closes Settings before opening the settings hand-off", () => {
  const view = new Settings();
  const previous = globalThis.window;
  Object.assign(globalThis, { window: { viewport_size: () => ({ width: 1280, height: 820 }) } });
  overlayChanges.length = 0;
  try {
    view.openMachineAdd("invite", { name: "lab" });
    expect(overlayChanges).toEqual([
      ["close", "settings"],
      ["open", expect.objectContaining({
        mod: "machine-add", kind: "dialog",
        props: { from: "settings", tab: "invite", herdSsh: { name: "lab" } },
      })],
    ]);
  } finally { Object.assign(globalThis, { window: previous }); }
});

function createRemoteHarness(initial: {
  remotes?: any[];
  docker_remotes?: any[];
  entries?: any[];
  active_remote?: string | null;
  remote_errors?: any[];
  active_remote_error?: any;
} = {}) {
  const initialEntries = initial.entries
    ? initial.entries.map((r) => ({ ...r }))
    : [
        ...(initial.remotes ?? []).map((r) => ({ kind: r.kind ?? "ssh", ...r })),
        ...(initial.docker_remotes ?? []).map((r) => ({ kind: "docker", ...r })),
      ];
  const state = {
    entries: initialEntries,
    get remotes() {
      return this.entries.filter((r) => r.kind !== "docker").map(({ kind: _kind, ...rest }) => ({ ...rest }));
    },
    active_remote: initial.active_remote ?? null,
    remote_errors: (initial.remote_errors ?? []).map((e) => ({ ...e })),
    active_remote_error: initial.active_remote_error ?? null,
  };
  const calls: string[] = [];
  const failures: {
    load?: string;
    save?: string;
    remove?: string;
    setActive?: string;
    reconnect?: string;
  } = {};
  const tasks: Promise<void>[] = [];
  let stopped = 0;
  const cx: any = {
    notify() {},
    stop_propagation() { stopped++; },
    spawn(fn: (cx: any) => Promise<void>) {
      tasks.push(fn(cx));
    },
  };
  remoteHandler = {
    load: () => {
      calls.push("load");
      if (failures.load) throw new Error(failures.load);
      return {
        remotes: state.remotes,
        docker_remotes: state.entries.filter((r) => r.kind === "docker").map((r) => ({ ...r })),
        entries: state.entries.map((r) => ({ ...r })),
        active_remote: state.active_remote,
        remote_errors: state.remote_errors.map((e) => ({ ...e })),
        active_remote_error: state.active_remote_error,
      };
    },
    saveRemote: async (entry, original) => {
      calls.push(`save:${original ?? ""}:${entry.name}`);
      if (failures.save) throw new Error(failures.save);
      if (original) {
        state.entries = state.entries.filter((r) => r.name !== original);
        state.remote_errors = state.remote_errors.filter((e) => e.raw_name !== original);
      }
      state.entries = state.entries.filter((r) => r.name !== entry.name);
      state.remote_errors = state.remote_errors.filter((e) => e.raw_name !== entry.name);
      state.entries.push({ kind: entry.kind ?? "ssh", ...entry });
      state.active_remote = entry.name;
      return {};
    },
    removeRemote: async (name) => {
      calls.push(`remove:${name}`);
      if (failures.remove) throw new Error(failures.remove);
      state.entries = state.entries.filter((r) => r.name !== name);
      if (state.active_remote === name) state.active_remote = null;
      return null;
    },
    setActiveRemote: async (name) => {
      calls.push(`setActive:${name ?? "null"}`);
      if (failures.setActive) throw new Error(failures.setActive);
      state.active_remote = name;
      return null;
    },
    testConnection: async (entry) => {
      if (entry.kind === "docker") {
        calls.push(`test:docker://${entry.user ? `${entry.user}@` : ""}${entry.container}`);
      } else {
        calls.push(`test:${entry.user}@${entry.host}:${entry.port}`);
      }
      return { ok: true, version: "0.1.22" };
    },
    reconnectNow: () => {
      calls.push("reconnectNow");
      if (failures.reconnect) throw new Error(failures.reconnect);
      return null;
    },
  };
  const view = new Settings();
  view.initRemote(cx);
  view.handle = { focus() {}, is_focused: () => false };
  view.section = "remote";
  const t = { ...palette({ background: "#17191d", foreground: "#eeeeef", border: "#ffffff18", blocked: "#f0705f" }), ansi2: "#4ade80", accent: "#60a5fa", input: "#ffffff30" };
  return {
    view, state, calls, failures, cx, t,
    get stopped() { return stopped; },
    resetStopped() { stopped = 0; },
    async settle() {
      while (tasks.length) await Promise.all(tasks.splice(0));
    },
    render() {
      return view.remote(t, cx);
    },
  };
}

test("Settings Remote renders full-row radio switching with green dot and no restart text", async () => {
  const h = createRemoteHarness({
    remotes: [
      { name: "prod", host: "10.0.0.1", port: 22, user: "alice", key: "~/.ssh/id_prod" },
      { name: "staging", host: "10.0.0.2", port: 2222, user: "bob", key: "~/.ssh/id_stg" },
    ],
    active_remote: null,
    remote_errors: [{ raw_name: "broken", detail: "host is required", raw_value: {} }],
  });
  record = true;
  try {
    await h.view.refreshRemote();
    let tree = h.render();
    const strings = [...renderedItems(tree)].filter((x): x is string => typeof x === "string");
    expect(strings.some((s) => /restart/i.test(s))).toBe(false);
    expect(control(tree, "st-remote-local-dot")?.bgColor).toBe("#4ade80");
    expect(control(tree, "st-remote-dot-prod")?.bgColor).toBe(h.t.dim);
    expect(control(tree, "st-remote-err-broken")?.click).toBeUndefined();

    // Header action renders + Add a Remote and opens frame-remote-add
    const previous = globalThis.window;
    Object.assign(globalThis, { window: { viewport_size: () => ({ width: 1280, height: 820 }) } });
    overlayChanges.length = 0;
    try {
      const headerBtn = h.view.remoteHeaderAction(h.t);
      expect(control(headerBtn, "st-remote-add")).toBeDefined();
      headerBtn.click!(null, h.cx);
      expect(overlayChanges).toEqual([
        ["close", "settings"],
        ["open", expect.objectContaining({ mod: "frame-remote-add", kind: "dialog", props: { from: "settings" } })],
      ]);
    } finally {
      Object.assign(globalThis, { window: previous });
    }

    // Full-row click switches to prod
    control(tree, "st-remote-prod")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "setActive:prod", "load", "reconnectNow"]);
    expect(h.state.active_remote).toBe("prod");
    tree = h.render();
    expect(control(tree, "st-remote-dot-prod")?.bgColor).toBe("#4ade80");
    expect(control(tree, "st-remote-local-dot")?.bgColor).toBe(h.t.dim);

    // Full-row click on This computer switches back to local
    h.calls.length = 0;
    control(tree, "st-remote-local")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["setActive:null", "load", "reconnectNow"]);
    expect(h.state.active_remote).toBeNull();
  } finally {
    record = false;
    remoteHandler = undefined;
  }
});

test("Settings Remote isolates nested Edit, Delete, inline form, and confirmStrip clicks and cancels on Escape", async () => {
  const h = createRemoteHarness({
    remotes: [{ name: "prod", host: "10.0.0.1", port: 22, user: "alice", key: "~/.ssh/id_prod" }],
    active_remote: null,
  });
  record = true;
  try {
    await h.view.refreshRemote();
    let tree = h.render();

    // Edit button stops both mouse_down and click without switching active target
    const editBtn = control(tree, "st-remote-edit-prod")!;
    h.resetStopped();
    editBtn.mouseDowns?.left?.(null, h.cx);
    editBtn.click!(null, h.cx);
    expect(h.stopped).toBeGreaterThanOrEqual(2);
    expect(h.calls).toEqual(["load"]);
    expect(h.view.remoteEdit?.mode).toBe("edit");

    tree = h.render();
    for (const id of ["st-remote-edit-form-prod", "st-remote-target-input", "st-remote-key-input", "st-remote-name-input", "st-remote-browse", "st-remote-test", "st-remote-cancel", "st-remote-save"]) {
      const node = control(tree, id)!;
      expect(node).toBeDefined();
      h.resetStopped();
      node.mouseDowns?.left?.(null, h.cx);
      expect(h.stopped).toBeGreaterThanOrEqual(1);
    }

    // Escape cancels inline edit without closing Settings
    overlayChanges.length = 0;
    h.view.dismiss(h.cx);
    expect(h.view.remoteEdit).toBeNull();
    expect(overlayChanges).toEqual([]);

    // Delete button opens confirmStrip without switching active target
    tree = h.render();
    const delBtn = control(tree, "st-remote-delete-prod")!;
    h.resetStopped();
    delBtn.mouseDowns?.left?.(null, h.cx);
    delBtn.click!(null, h.cx);
    expect(h.stopped).toBeGreaterThanOrEqual(2);
    expect(h.view.remoteEdit?.mode).toBe("delete");

    tree = h.render();
    expect(control(tree, "st-remote-rm-prod-strip")).toBeDefined();
    expect(control(tree, "st-remote-rm-prod-strip-cancel")).toBeDefined();
    expect(control(tree, "st-remote-rm-prod-strip-confirm")).toBeDefined();

    // Escape cancels confirmStrip without removing remote or closing Settings
    h.view.dismiss(h.cx);
    expect(h.view.remoteEdit).toBeNull();
    expect(h.state.remotes).toHaveLength(1);
    expect(overlayChanges).toEqual([]);
  } finally {
    record = false;
    remoteHandler = undefined;
  }
});

test("Settings Remote active deletion clears active_remote and calls reconnectNow while inactive deletion does not", async () => {
  const h = createRemoteHarness({
    remotes: [
      { name: "prod", host: "10.0.0.1", port: 22, user: "alice", key: "~/.ssh/id_prod" },
      { name: "staging", host: "10.0.0.2", port: 22, user: "bob", key: "~/.ssh/id_stg" },
    ],
    active_remote: "prod",
  });
  record = true;
  try {
    await h.view.refreshRemote();
    h.calls.length = 0;

    // Delete inactive remote staging -> no reconnectNow
    control(h.render(), "st-remote-delete-staging")!.click!(null, h.cx);
    control(h.render(), "st-remote-rm-staging-strip-confirm")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["remove:staging", "load"]);
    expect(h.state.active_remote).toBe("prod");

    // Delete active remote prod -> resets active_remote to null and calls reconnectNow
    h.calls.length = 0;
    control(h.render(), "st-remote-delete-prod")!.click!(null, h.cx);
    control(h.render(), "st-remote-rm-prod-strip-confirm")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["remove:prod", "load", "reconnectNow"]);
    expect(h.state.active_remote).toBeNull();
  } finally {
    record = false;
    remoteHandler = undefined;
  }
});

test("Settings Remote inline edit updates inactive and active entries, enforces UI duplicate checks, and handles IPv6 compatibility", async () => {
  const h = createRemoteHarness({
    remotes: [
      { name: "prod", host: "10.0.0.1", port: 22, user: "alice", key: "~/.ssh/id_prod" },
      { name: "staging", host: "10.0.0.2", port: 22, user: "bob", key: "~/.ssh/id_stg" },
      { name: "v6legacy", host: "[::1]", port: 2222, user: "carol", key: "~/.ssh/id_v6" },
    ],
    active_remote: "prod",
    remote_errors: [{ raw_name: "broken", detail: "bad", raw_value: {} }],
  });
  record = true;
  try {
    await h.view.refreshRemote();
    h.calls.length = 0;

    // 1. Edit inactive remote -> calls saveRemote + load + reconnectNow
    control(h.render(), "st-remote-edit-staging")!.click!(null, h.cx);
    h.view.remoteTargetInput.set_value("bob@10.0.0.99:2200");
    h.view.remoteTargetInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "save:staging:staging", "load", "reconnectNow"]);
    expect(h.state.remotes.find((r) => r.name === "staging")).toMatchObject({ host: "10.0.0.99", port: 2200 });
    expect(h.state.active_remote).toBe("staging");

    // 2. Reject duplicate name against remotes & remote_errors without calling saveRemote
    h.calls.length = 0;
    control(h.render(), "st-remote-edit-staging")!.click!(null, h.cx);
    h.view.remoteNameInput.set_value("prod");
    h.view.remoteNameInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load"]);
    expect(h.view.remoteFormError).toContain("already exists");

    h.calls.length = 0;
    h.view.remoteNameInput.set_value("broken");
    h.view.remoteNameInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load"]);
    expect(h.view.remoteFormError).toContain("already exists");
    h.view.cancelRemoteEdit();

    // 3. Reject newly introduced bracketed IPv6 on non-IPv6 entry
    h.calls.length = 0;
    control(h.render(), "st-remote-edit-prod")!.click!(null, h.cx);
    h.view.remoteTargetInput.set_value("alice@[::1]:22");
    h.view.remoteTargetInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual([]);
    expect(h.view.remoteFormError).toContain("Bracketed IPv6");
    h.view.cancelRemoteEdit();

    // 4. Preserve editing compatibility for pre-existing bracketed IPv6 entry, while rejecting a different new IPv6 host
    h.calls.length = 0;
    control(h.render(), "st-remote-edit-v6legacy")!.click!(null, h.cx);
    h.view.remoteTargetInput.set_value("carol@[2001:db8::1]:2222");
    h.view.remoteTargetInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual([]);
    expect(h.view.remoteFormError).toContain("Bracketed IPv6");

    h.view.remoteTargetInput.set_value("carol@[::1]:2223");
    h.view.remoteTargetInput.emit("change", h.cx);
    h.view.remoteKeyInput.set_value("~/.ssh/id_v6_new");
    h.view.remoteKeyInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "save:v6legacy:v6legacy", "load", "reconnectNow"]);
    expect(h.state.remotes.find((r) => r.name === "v6legacy")).toMatchObject({ host: "[::1]", port: 2223, key: "~/.ssh/id_v6_new" });
  } finally {
    record = false;
    remoteHandler = undefined;
  }
});

test("Settings Remote handles CAS write failures, post-write load failure with Retry resuming reconnectNow, and reconnect failure with Retry reconnect", async () => {
  const h = createRemoteHarness({
    remotes: [{ name: "prod", host: "10.0.0.1", port: 22, user: "alice", key: "~/.ssh/id_prod" }],
    active_remote: null,
  });
  record = true;
  try {
    await h.view.refreshRemote();

    // 1. Failed CAS write on switch does not call reconnectNow
    h.calls.length = 0;
    h.failures.setActive = "cas conflict";
    control(h.render(), "st-remote-prod")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["setActive:prod"]);
    expect(h.view.remoteWriteError).toContain("cas conflict");
    expect(h.view.pendingReconnect).toBe(false);
    h.failures.setActive = undefined;

    // 2. Post-write remote.load() failure surfaces Retry which resumes pending reconnectNow()
    h.calls.length = 0;
    control(h.render(), "st-remote-edit-prod")!.click!(null, h.cx);
    h.view.remoteTargetInput.set_value("alice@10.0.0.5:22");
    h.view.remoteTargetInput.emit("change", h.cx);
    // Let pre-save load succeed, then fail the post-write load
    let loadCount = 0;
    const origLoad = remoteHandler!.load;
    remoteHandler!.load = () => {
      loadCount++;
      if (loadCount === 2) {
        h.calls.push("load");
        throw new Error("disk unreadable");
      }
      return origLoad();
    };
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "save:prod:prod", "load"]);
    expect(h.view.pendingReconnect).toBe(true);
    expect(h.view.remoteLoadError).toContain("disk unreadable");

    const retryBtn = control(h.render(), "st-remote-retry-load");
    expect(retryBtn).toBeDefined();
    h.calls.length = 0;
    retryBtn!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "reconnectNow"]);
    expect(h.view.pendingReconnect).toBe(false);
    expect(h.view.remoteLoadError).toBeNull();

    // 3. Post-write reconnectNow() failure surfaces Retry reconnect without re-calling saveRemote
    h.calls.length = 0;
    h.failures.reconnect = "ssh timeout";
    control(h.render(), "st-remote-local")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["setActive:null", "load", "reconnectNow"]);
    expect(h.view.remoteReconnectError).toContain("ssh timeout");

    const retryReconnectBtn = control(h.render(), "st-remote-retry-reconnect");
    expect(retryReconnectBtn).toBeDefined();
    h.failures.reconnect = undefined;
    h.calls.length = 0;
    retryReconnectBtn!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["reconnectNow"]);
    expect(h.view.remoteReconnectError).toBeNull();
  } finally {
    record = false;
    remoteHandler = undefined;
  }
});

test("Settings Remote rejects unchanged edit name if remote_errors has a same-name malformed entry and preserves pendingReconnect across navigation and subsequent actions", async () => {
  for (const k of Object.keys(sharedStore)) delete sharedStore[k];
  const h = createRemoteHarness({
    remotes: [
      { name: "prod", host: "10.0.0.1", port: 22, user: "alice", key: "~/.ssh/id_prod" },
      { name: "staging", host: "10.0.0.2", port: 22, user: "bob", key: "~/.ssh/id_stg" },
    ],
    active_remote: "prod",
    remote_errors: [{ raw_name: "prod", detail: "duplicate malformed", raw_value: {} }],
  });
  record = true;
  try {
    await h.view.refreshRemote();

    // 1. Unchanged edit name still checks remote_errors
    h.calls.length = 0;
    control(h.render(), "st-remote-edit-prod")!.click!(null, h.cx);
    h.view.remoteTargetInput.set_value("alice@10.0.0.9:22");
    h.view.remoteTargetInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load"]);
    expect(h.view.remoteFormError).toContain("already exists");
    h.view.cancelRemoteEdit();

    // 2. Pending reconnect survives failed switch, inactive delete, and section navigation
    h.state.remote_errors = [];
    await h.view.refreshRemote();
    h.calls.length = 0;
    let failLoad = true;
    const origLoad = remoteHandler!.load;
    remoteHandler!.load = () => {
      if (failLoad) {
        h.calls.push("load");
        throw new Error("transient read error");
      }
      return origLoad();
    };
    control(h.render(), "st-remote-local")!.click!(null, h.cx);
    await h.settle();
    expect(h.view.pendingReconnect).toBe(true);
    expect(sharedStore["remote.pendingReconnect"]).toBe(true);

    // Failed setActiveRemote preserves pendingReconnect and keeps remoteLoadError + Retry visible
    h.failures.setActive = "cas race";
    control(h.render(), "st-remote-staging")!.click!(null, h.cx);
    await h.settle();
    expect(h.view.pendingReconnect).toBe(true);
    expect(h.view.remoteLoadError).toContain("transient read error");
    expect(control(h.render(), "st-remote-retry-load")).toBeDefined();
    h.failures.setActive = undefined;

    // Failed removeRemote preserves pendingReconnect and keeps remoteLoadError + Retry visible
    h.failures.remove = "remove error";
    control(h.render(), "st-remote-delete-staging")!.click!(null, h.cx);
    control(h.render(), "st-remote-rm-staging-strip-confirm")!.click!(null, h.cx);
    await h.settle();
    expect(h.view.pendingReconnect).toBe(true);
    expect(h.view.remoteLoadError).toContain("transient read error");
    expect(control(h.render(), "st-remote-retry-load")).toBeDefined();
    h.failures.remove = undefined;

    // Failed saveRemoteEdit (pre-save load failure) preserves pendingReconnect and keeps remoteLoadError + Retry visible
    control(h.render(), "st-remote-edit-staging")!.click!(null, h.cx);
    h.view.remoteTargetInput.set_value("bob@10.0.0.88:22");
    h.view.remoteTargetInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.view.pendingReconnect).toBe(true);
    expect(h.view.remoteLoadError).toContain("transient read error");
    expect(control(h.render(), "st-remote-retry-load")).toBeDefined();
    h.view.cancelRemoteEdit();

    // Inactive deletion while load still failing preserves pendingReconnect
    control(h.render(), "st-remote-delete-staging")!.click!(null, h.cx);
    control(h.render(), "st-remote-rm-staging-strip-confirm")!.click!(null, h.cx);
    await h.settle();
    expect(h.view.pendingReconnect).toBe(true);

    // Navigating away and back resumes reconnectNow once load recovers
    h.view.leaveRemote(h.cx);
    failLoad = false;
    h.calls.length = 0;
    h.view.enterRemote(h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "reconnectNow"]);
    expect(h.view.pendingReconnect).toBe(false);
    expect(sharedStore["remote.pendingReconnect"]).toBe(false);

    // 3. Handoff from frame-remote-add via sharedStore resumes pendingReconnect on enterRemote
    sharedStore["remote.pendingReconnect"] = true;
    h.calls.length = 0;
    h.view.enterRemote(h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "reconnectNow"]);
    expect(sharedStore["remote.pendingReconnect"]).toBe(false);

    // 4. Handoff of reconnectError from frame-remote-add surfaces Retry reconnect
    sharedStore["remote.reconnectError"] = "Saved, but reconnect failed: timeout";
    h.view.enterRemote(h.cx);
    await h.settle();
    expect(control(h.render(), "st-remote-retry-reconnect")).toBeDefined();
  } finally {
    record = false;
    remoteHandler = undefined;
    for (const k of Object.keys(sharedStore)) delete sharedStore[k];
  }
});

test("Settings Remote renders Docker rows with docker:// subtitle and supports inline Edit, Test connection, and Delete", async () => {
  const h = createRemoteHarness({
    entries: [
      { kind: "ssh", name: "prod", host: "10.0.0.1", port: 22, user: "alice", key: "~/.ssh/id_prod" },
      { kind: "docker", name: "dev", container: "dev-box" },
      { kind: "docker", name: "uidbox", container: "c-2", user: "1000:1000" },
    ],
    active_remote: "dev",
  });
  record = true;
  try {
    await h.view.refreshRemote();
    let tree = h.render();
    const strings = [...renderedItems(tree)].filter((x): x is string => typeof x === "string");
    expect(strings).toContain("docker://dev-box");
    expect(strings).toContain("docker://1000:1000@c-2");
    expect(control(tree, "st-remote-dot-dev")?.bgColor).toBe("#4ade80");
    expect(control(tree, "st-remote-dot-prod")?.bgColor).toBe(h.t.dim);

    // Full-row switch to uidbox
    h.calls.length = 0;
    control(tree, "st-remote-uidbox")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["setActive:uidbox", "load", "reconnectNow"]);
    expect(h.state.active_remote).toBe("uidbox");

    // Inline edit for Docker row -> Test connection, reject whitespace user, then save cleared user
    h.calls.length = 0;
    control(h.render(), "st-remote-edit-uidbox")!.click!(null, h.cx);
    tree = h.render();
    expect(control(tree, "st-remote-container-input")).toBeDefined();
    expect(control(tree, "st-remote-user-input")).toBeDefined();
    expect(control(tree, "st-remote-target-input")).toBeUndefined();

    control(tree, "st-remote-test")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["test:docker://1000:1000@c-2"]);
    expect(h.view.remoteTest).toEqual({ status: "ok", message: "Connected (0.1.22)" });

    // Whitespace-only user rejected before load/save
    h.calls.length = 0;
    h.view.remoteUserInput.set_value("   ");
    h.view.remoteUserInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual([]);
    expect(h.view.remoteFormError).toContain("whitespace");

    // Valid edit clearing user and updating container + name
    h.view.remoteContainerInput.set_value("c-3");
    h.view.remoteContainerInput.emit("change", h.cx);
    h.view.remoteUserInput.set_value("");
    h.view.remoteUserInput.emit("change", h.cx);
    h.view.remoteNameInput.set_value("dev3");
    h.view.remoteNameInput.emit("change", h.cx);
    control(h.render(), "st-remote-save")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load", "save:uidbox:dev3", "load", "reconnectNow"]);
    expect(h.state.entries.find((r) => r.name === "dev3")).toEqual({ kind: "docker", name: "dev3", container: "c-3" });
    expect(h.state.active_remote).toBe("dev3");

    // Inline delete active Docker remote resets active_remote to null and calls reconnectNow
    h.calls.length = 0;
    control(h.render(), "st-remote-delete-dev3")!.click!(null, h.cx);
    control(h.render(), "st-remote-rm-dev3-strip-confirm")!.click!(null, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["remove:dev3", "load", "reconnectNow"]);
    expect(h.state.active_remote).toBeNull();
  } finally {
    record = false;
    remoteHandler = undefined;
  }
});
