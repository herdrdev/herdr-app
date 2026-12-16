import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

async function load(mod: string, file: string, name: string, bindings = {}) {
  const url = new URL("../defaults/mods/" + mod + "/" + file, import.meta.url);
  const source = (await readFile(url, "utf8")).replace(/^import .*;\n/gm, "").replace(/^export (default )?/gm, "");
  return new Function(...Object.keys(bindings), source + "\nreturn " + name)(...Object.values(bindings));
}

async function harness() {
  const data = new Map<string, string>();
  const tasks: Promise<void>[] = [];
  const labels: string[][] = [];
  const actions: unknown[] = [];
  const after = new Map<number, ((context: unknown) => void)[]>();
  const delay = Promise.withResolvers<void>();
  const globals = {
    View: class {}, checking: () => false, props: () => null, ScrollHandle: { new: () => ({}) },
    // sheet-side/sessions.js (mm's background sessions) is its own module.
    MmSessions: class { background() { return []; } terminalOf() { return null; } labelOf() { return null; } },
    localStorage: {
      getItem: (key: string) => data.get(key),
      setItem: (key: string, value: string) => data.set(key, value),
    },
    run: (...args: unknown[]) => actions.push(args),
    hc: async (args: string[]) => { labels.push(args); await delay.promise; return { code: 0 }; },
  };
  const cx = {
    notify() {},
    spawn(fn: (context: unknown) => Promise<void>) { tasks.push(fn(cx)); },
    timer: {
      every() {},
      after(ms: number, fn: (context: unknown) => void) { after.set(ms, [...(after.get(ms) ?? []), fn]); },
    },
  };
  const AgentList = await load("sheet-side", "agents.js", "AgentList", globals);
  const Tabs = await load("sheet-tabs", "main.js", "Tabs", globals);
  return {
    data, labels, actions, cx, release: delay.resolve,
    agents: () => new AgentList(cx, true),
    tabs() { const view = new Tabs(); view.init(); return view; },
    expire(ms: number) { const callbacks = after.get(ms) ?? []; after.delete(ms); for (const call of callbacks) call(cx); },
    async settled() { await Promise.all(tasks.splice(0)); },
  };
}

test("the sidebar formats shortcut chords and secondary modifiers like the key guide", async () => {
  const formatShortcut = await load("sheet-side", "menus.js", "formatShortcut");
  const chord = "secondary-shift-PageDown ctrl--";
  expect(formatShortcut(chord, false)).toBe("Ctrl ⇧ Page Down, Ctrl -");
  expect(formatShortcut(chord, true)).toBe("⇧⌘Page Down, ⌃-");
});

test("the first space uses layout clicks over a previously saved panel", async () => {
  const h = await harness();
  h.data.set("panels", '{"s1":"files","s2":"changes"}');
  h.tabs().syncPanel({ id: "s1" }, { hidden: true }, {}, ["files", "changes"], h.cx);
  expect(h.actions).toEqual([]);
  expect(JSON.parse(h.data.get("panels")!)).toEqual({ s1: null, s2: "changes" });
});

test("a reset that interrupts panel restoration records the final closed state", async () => {
  const h = await harness();
  h.data.set("panels", '{"s2":"files"}');
  const tabs = h.tabs();
  tabs.syncPanel({ id: "s1" }, { hidden: true }, {}, ["files"], h.cx);
  tabs.syncPanel({ id: "s2" }, { hidden: true }, {}, ["files"], h.cx);
  expect(h.actions.at(-1)).toEqual(["layout.show", { id: "panel" }]);
  tabs.syncPanel({ id: "s2" }, { hidden: true }, {}, ["files"], h.cx);
  h.expire(1000);
  tabs.syncPanel({ id: "s2" }, { hidden: true }, {}, ["files"], h.cx);
  expect(JSON.parse(h.data.get("panels")!)).toEqual({ s1: null, s2: null });
});

test("closing a panel that is unavailable in this layout preserves its saved choice", async () => {
  const h = await harness();
  h.data.set("panels", '{"s2":"prs"}');
  const tabs = h.tabs();
  tabs.syncPanel({ id: "s1" }, { hidden: false }, { active: "files" }, ["files"], h.cx);
  tabs.syncPanel({ id: "s2" }, { hidden: false }, { active: "files" }, ["files"], h.cx);
  expect(h.actions).toEqual([["layout.hide", { id: "panel" }]]);
  tabs.syncPanel({ id: "s2" }, { hidden: true }, {}, ["files"], h.cx);
  expect(JSON.parse(h.data.get("panels")!)).toEqual({ s1: "files", s2: "prs" });
});

test("expiring optimistic feedback cannot drop an unpin queued behind a slow pin", async () => {
  const h = await harness();
  const list = h.agents();
  const agent = { address: "cloud/t1", pinned: false };
  list.togglePin(agent, h.cx);
  list.togglePin(agent, h.cx);
  h.expire(4000);
  expect(h.labels).toEqual([["label", "cloud/t1", "herdr.pinned=1"]]);
  h.release();
  await h.settled();
  expect(h.labels).toEqual([["label", "cloud/t1", "herdr.pinned=1"], ["label", "cloud/t1", "herdr.pinned="]]);
});

test("a click after feedback expires follows the pin state shown by the row", async () => {
  const h = await harness();
  const list = h.agents();
  const agent = { address: "cloud/t1", pinned: true };
  list.togglePin(agent, h.cx);
  h.expire(4000);
  list.togglePin(agent, h.cx);
  h.release();
  await h.settled();
  expect(h.labels).toEqual([["label", "cloud/t1", "herdr.pinned="], ["label", "cloud/t1", "herdr.pinned="]]);
});
