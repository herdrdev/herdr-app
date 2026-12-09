import { test, expect } from "bun:test";
import { readFile } from "node:fs/promises";

const source = (await readFile(new URL("../defaults/mods/agents/main.js", import.meta.url), "utf8"))
  .replace(/^import .*;\n/gm, "").replace("export default class Agents", "class Agents");

function harness(pins: string[], globals: Record<string, unknown> = {}) {
  const data = new Map([["pins", JSON.stringify(pins)]]);
  const writes: unknown[] = [];
  const storage = { getItem: (k: string) => data.get(k) ?? null, setItem: (k: string, v: string) => data.set(k, v), removeItem: (k: string) => data.delete(k) };
  const Agents = new Function("View", "localStorage", "props", "run", ...Object.keys(globals), `${source}; return Agents;`)(
    class {}, storage, () => ({}), (...args: unknown[]) => writes.push(args),
    ...Object.values(globals),
  );
  const agents = new Agents();
  agents.init({}, { timer: { every() {} } });
  return { agents, data, writes };
}

test("legacy pins migrate once listed, retaining offline pins until their labels arrive", () => {
  const { agents, data, writes } = harness(["t1", "offline/t2"]);
  agents.migratePins([]);
  expect(JSON.parse(data.get("pins")!)).toEqual(["t1", "offline/t2"]);
  const local = { address: "t1", state: "live", labels: {} };
  agents.migratePins([local]);
  agents.migratePins([local]);
  expect(writes).toEqual([["terminal.pin", { terminal: "t1", pinned: true }]]);
  expect(JSON.parse(data.get("pins")!)).toEqual(["t1", "offline/t2"]);
  agents.migratePins([{ ...local, labels: { "herdr.pinned": "1" } }]);
  expect(JSON.parse(data.get("pins")!)).toEqual(["offline/t2"]);
  const remote = { address: "offline/t2", state: "live", labels: {} };
  agents.migratePins([remote]);
  expect(writes).toHaveLength(2);
  agents.migratePins([{ ...remote, labels: { "herdr.pinned": "1" } }]);
  expect(data.has("pins")).toBe(false);
});

test("already shared pins need no write and pending writes survive restart", () => {
  expect(harness([]).data.has("pins")).toBe(false);
  const { agents, data, writes } = harness(["t1"]);
  agents.migratePins([{ address: "t1", state: "live", labels: { "herdr.pinned": "1" } }]);
  expect(writes).toHaveLength(0);
  expect(data.has("pins")).toBe(false);
  const retry = harness(["t2"]);
  retry.agents.migratePins([{ address: "t2", state: "live", labels: {} }]);
  expect(JSON.parse(retry.data.get("pins")!)).toEqual(["t2"]);
  const restarted = harness(JSON.parse(retry.data.get("pins")!));
  restarted.agents.migratePins([{ address: "t2", state: "live", labels: {} }]);
  expect(restarted.writes).toHaveLength(1);
});

test("an unnamed tab's row reads its terminal's title, not the tab number", () => {
  const title = new Function("View", "localStorage", "props", "run", `${source}; return title;`)(class {}, {}, () => ({}), () => {});
  const claude = { program: { name: "claude", key: "claude" }, title: "Herdr session names" };
  expect(title({ name: "3", named: false }, claude)).toBe("Herdr session names");
  expect(title({ name: "claude", named: true }, claude)).toBe("Herdr session names");
  expect(title({ name: "fix login", named: true }, claude)).toBe("fix login");
  expect(title({ name: "3", named: false }, { ...claude, title: "claude" })).toBe("3");
});

test("an empty OSC title published as the terminal address keeps the tab name", () => {
  const title = new Function("View", `${source}; return title;`)(class {});
  for (const address of ["t2", "remote/t2"]) {
    for (const identity of [{ terminal: address }, { address }]) {
      const lead = { ...identity, program: { name: "Claude Code", key: "claude" }, title: address };
      expect(title({ name: "2", named: false }, lead)).toBe("2");
      expect(title({ name: "Claude Code", named: true }, lead)).toBe("Claude Code");
      expect(title({ name: "fix login", named: true }, lead)).toBe("fix login");
      expect(title({ name: "2", named: false }, { ...lead, title: "renamed-task" })).toBe("renamed-task");
    }
  }
});

test("a title that is a folder never replaces the tab's name", () => {
  const title = new Function("View", "localStorage", "props", "run", `${source}; return title;`)(class {}, {}, () => ({}), () => {});
  const claude = { program: { name: "claude", key: "claude" }, title: "Herdr session names" };
  expect(title({ name: "3", named: false }, { ...claude, title: "~/src/api" })).toBe("3");
  expect(title({ name: "3", named: false }, { ...claude, title: "/tmp" })).toBe("3");
  expect(title({ name: "3", named: false }, { ...claude, title: "\u2733 ~/src/api" })).toBe("3");
  expect(title({ name: "3", named: false }, { ...claude, title: "C:\\src\\api" })).toBe("3");
  expect(title({ name: "3", named: false }, { ...claude, title: "\u2733 Herdr session names" })).toBe("Herdr session names");
});

test("tab labels prefer the first agent, then focused terminal, then first terminal", () => {
  const leadPanes = new Function("View", `${source}; return leadPanes;`)(class {});
  const pane = (tab: string, terminal: string, agent = false, focused = false) => ({ tab, terminal, program: { agent }, focused });
  const all = [
    { tab: "agent", focused: true }, // A mod pane has no terminal.
    pane("agent", "shell", false, true), pane("agent", "first-agent", true), pane("agent", "second-agent", true, true),
    pane("focused", "first-shell"), pane("focused", "focused-shell", false, true),
    pane("first", "first"), pane("first", "second"),
  ];
  const leads = leadPanes(all);
  expect([...leads].map(([tab, p]: any) => [tab, p.terminal])).toEqual([
    ["agent", "first-agent"], ["focused", "focused-shell"], ["first", "first"],
  ]);
});

// Lightweight element descriptions: execute conditional builders and retain text,
// without running input callbacks or pretending to exercise native GPUI layout.
function element() {
  const node = { id: "", children: [] as any[] };
  const el: any = new Proxy(node, { get: (_, method) => {
    if (method === "node") return node;
    return (...args: any[]) => {
      if (method === "id") node.id = args[0];
      if (method === "on_click") (node as any).click = args[0];
      if (method === "bg") (node as any).bg = args[0];
      if (method === "child") node.children.push(args[0]?.node ?? args[0]);
      if (method === "children") node.children.push(...args[0].map((child: any) => child?.node ?? child));
      if (method === "when" && args[0]) args[1](el);
      return el;
    };
  } });
  return el;
}
function textOf(node: any): string {
  return typeof node === "string" ? node : (node?.children ?? []).map(textOf).join(" ");
}

test("a failed agent check keeps cached launchable agents and shows an error instead of missing agents", async () => {
  const menuSource = (await readFile(new URL("../defaults/mods/new-menu/main.js", import.meta.url), "utf8"))
    .replace(/^import .*;\n/gm, "").replace("export default class NewMenu", "class NewMenu");
  const cached = [
    { key: "claude", name: "Claude Code", run: ["claude"], installed: true },
    { key: "codex", name: "Codex", run: ["codex"], installed: false },
  ];
  for (const agents of [[], cached]) {
    const writes: unknown[] = [];
    const globals = {
      View: class {}, spaces: () => [], shared: () => ({ "": agents }), setShared: (...args: unknown[]) => writes.push(args),
      knownAgents: async () => { throw Error("shell failed"); },
      theme: () => ({}), props: () => ({}), keys: () => [], window: () => ({ platform: "macos" }), panes: () => [],
      div: element, svg: element, image: element, h_flex: element, v_flex: element,
    };
    const NewMenu = new Function(...Object.keys(globals), `${menuSource}; return NewMenu;`)(...Object.values(globals));
    const menu = new NewMenu();
    let task: Promise<void>;
    menu.init({}, { focus_handle: () => ({ focus() {} }), spawn: (run: (cx: unknown) => Promise<void>) => { task = run({ notify() {} }); } });
    await task!;
    const text = textOf(menu.render().node);
    expect(text).toContain("Could not check installed agents");
    expect(text).not.toContain("not installed");
    expect(text).not.toContain("Codex");
    if (agents.length) expect(text).toContain("Claude Code");
    expect(writes).toEqual([]);
  }
});

for (const sort of ["priority", "grouped"]) test(`${sort} render reads panes once and refreshes labels on the next render`, () => {
  const list = Array.from({ length: 64 }, (_, i) => ({
    address: `t${i}`, pane: `p${i}`, tab: `tab${i}`, space: "s1", space_name: "Project",
    program: { name: "Claude", key: "claude", agent: true }, title: "Fallback", status: "idle", seq: i,
  }));
  const snapshot = list.map((a, i) => ({ tab: a.tab, terminal: a.address, program: a.program, title: `Task ${i}` }));
  let reads = 0;
  const orders: string[][] = [];
  const { agents } = harness([], {
    agents: () => list, terminals: () => list.map(a => ({ ...a, state: "live" })),
    panes: () => { reads++; return structuredClone(snapshot); }, focused: () => null,
    spaces: () => [{ tabs: list.map(a => ({ id: a.tab, name: "Claude", named: true })) }],
    layout: () => ({ id: "sidebar", size: { px: 268 } }), shared: () => sort,
    theme: () => ({}), setAgentOrder: (order: string[]) => orders.push(order),
    div: element, v_flex: element, h_flex: element, svg: element, image: element,
  });
  const first = textOf(agents.render({}).node);
  expect(reads).toBe(1);
  for (let i = 0; i < list.length; i++) expect(first).toContain(`Task ${i}`);
  expect(orders[0]).toHaveLength(list.length);
  snapshot[63].title = "Updated task";
  const second = textOf(agents.render({}).node);
  expect(reads).toBe(2);
  expect(second).toContain("Updated task");
  expect(second).not.toContain("Task 63");
  expect(orders[1]).toEqual(orders[0]);
});

for (const sort of ["priority", "grouped"]) for (const named of [false, true]) test(`${sort}: agents sharing a ${named ? "named" : "numbered"} tab keep their own titles`, () => {
  const program = { name: "Claude", key: "claude", agent: true };
  let list = ["Alpha task", "Beta task", "Solo task"].map((title, i) => ({
    address: `t${i}`, pane: `p${i}`, tab: i < 2 ? "shared" : "solo", space: "s1", space_name: "Project",
    program, title, status: "idle", seq: i,
  }));
  const { agents } = harness([], {
    agents: () => list, terminals: () => list.map(a => ({ ...a, state: "live" })),
    panes: () => list.map(a => ({ ...a, terminal: a.address })), focused: () => null,
    spaces: () => [{ tabs: [{ id: "shared", name: named ? "Named tab" : "1", named }, { id: "solo", name: "Solo tab", named: true }] }],
    layout: () => ({ id: "sidebar", size: { px: 268 } }), shared: () => sort,
    theme: () => ({}), setAgentOrder() {},
    div: element, v_flex: element, h_flex: element, svg: element, image: element,
  });
  const rows = () => {
    const result = new Map<string, string>();
    const walk = (node: any) => {
      if (node?.id?.startsWith("ag-t")) result.set(node.id, textOf(node));
      (node?.children ?? []).forEach(walk);
    };
    walk(agents.render({}).node);
    return result;
  };
  const shared = rows();
  expect(shared.get("ag-t0")).toContain("Alpha task");
  expect(shared.get("ag-t1")).toContain("Beta task");
  expect(shared.get("ag-t1")).not.toContain("Alpha task");
  expect(shared.get("ag-t0")).not.toContain("Named tab");
  expect(shared.get("ag-t2")).toContain("Solo tab");
  expect(shared.get("ag-t2")).not.toContain("Solo task");
  list = list.filter(a => a.address !== "t1");
  expect(rows().get("ag-t0")).toContain(named ? "Named tab" : "Alpha task");
});

// A kept sub-agent: started by t1 (`hc run`), then given a pane (`terminal.keep`).
function keptRender(sort: string, { width = 268, kept = [{ address: "t3", parent: "t1" }], paneless = [] as { address: string; parent: string }[], pinned = [] as string[], statuses = {} as Record<string, string>, others = [] as string[] } = {}) {
  const program = { name: "Claude", key: "claude", agent: true };
  const status = (address: string) => statuses[address] ?? "working";
  const row = (address: string, seq: number) => ({ address, pane: `p-${address}`, tab: "tab1", space: "s1", space_name: "Project", program, title: `Task ${address}`, status: status(address), seq, pinned: pinned.includes(address) });
  const list = [row("t1", 1), ...kept.map((k, i) => row(k.address, i + 2)), ...others.map((a, i) => row(a, i + 10))];
  const live = (address: string, parent: string | null) => ({ address, parent, state: "live", status: status(address), program, labels: {} });
  const orders: string[][] = [];
  const { agents, writes } = harness([], {
    agents: () => list,
    terminals: () => [live("t1", null), ...others.map(a => live(a, null)), ...paneless.map(k => live(k.address, k.parent)), ...kept.map(k => live(k.address, k.parent))],
    panes: () => list.map(a => ({ tab: a.tab, terminal: a.address, program, title: a.title })), focused: () => null,
    spaces: () => [{ tabs: [{ id: "tab1", name: "Project", named: true }] }],
    layout: () => ({ id: "sidebar", size: { px: width } }), shared: () => sort,
    theme: () => ({}), setAgentOrder: (order: string[]) => orders.push(order),
    div: element, v_flex: element, h_flex: element, svg: element, image: element,
  });
  const ids: string[] = [];
  const clicks = new Map<string, () => void>();
  const texts = new Map<string, string>();
  const walk = (node: any) => {
    if (node?.id) { ids.push(node.id); texts.set(node.id, textOf(node)); if (node.click) clicks.set(node.id, node.click); }
    (node?.children ?? []).forEach(walk);
  };
  walk(agents.render({}).node);
  return { ids, clicks, writes, texts, order: orders[orders.length - 1] };
}

for (const sort of ["priority", "grouped"]) test(`${sort}: a kept sub-agent shows once, under its parent, and its row focuses its pane`, () => {
  const { ids, clicks, writes, texts, order } = keptRender(sort);
  expect(texts.get("ag-t1")).toContain("Project");
  expect(texts.get("ag-t1")).not.toContain("t1");
  expect(texts.get("sub-t3")).toContain("Claude");
  expect(texts.get("sub-t3")).not.toContain("Project");
  expect(ids).toContain("ag-t1");
  expect(ids).toContain("sub-t3");
  expect(ids).not.toContain("ag-t3");
  expect(order).toEqual(["t1"]);
  clicks.get("sub-t3")!();
  expect(writes).toContainEqual(["pane.focus", { terminal: "t3" }]);
});

for (const sort of ["priority", "grouped"]) test(`${sort}: a kept sub-agent under a pane-less one shows once in the tree`, () => {
  const { ids } = keptRender(sort, { paneless: [{ address: "t3", parent: "t1" }], kept: [{ address: "t4", parent: "t3" }] });
  expect(ids).toContain("sub-t3");
  expect(ids).toContain("sub-t4");
  expect(ids).not.toContain("ag-t4");
});

for (const sort of ["priority", "grouped"]) test(`${sort}: a kept sub-agent keeps its own row where no tree shows it`, () => {
  expect(keptRender(sort, { width: 44 }).ids).toContain("ag-t3"); // the rail draws no trees
  const pinned = keptRender(sort, { pinned: ["t3"] });
  expect(pinned.ids).toContain("ag-t3");
  expect(pinned.texts.get("ag-t1")).toContain("Task t1");
  expect(pinned.texts.get("ag-t3")).toContain("Task t3");
  expect(keptRender(sort, { kept: [{ address: "t3", parent: "t9" }] }).ids).toContain("ag-t3"); // its parent ended
});

test("a kept sub-agent's done doesn't pull its working parent above other working agents", () => {
  const { order, texts } = keptRender("priority", { statuses: { t3: "done" }, others: ["t5"] });
  expect(order).toEqual(["t5", "t1"]);
  expect(texts.get("sub-t3")).toBeDefined();
});

test("a kept sub-agent keeps its own done status; a pane-less one stays idle", () => {
  const kidStatus = new Function("View", `${source}; return kidStatus;`)(class {});
  const listed = new Map([["t3", "done"]]);
  expect(kidStatus({ address: "t3", status: "done" }, listed)).toBe("done");
  expect(kidStatus({ address: "t4", status: "done" }, listed)).toBe("idle");
  expect(kidStatus({ address: "t4", status: "error" }, listed)).toBe("blocked");
  expect(kidStatus({ address: "t4", status: "working" }, listed)).toBe("working");
});

for (const width of [268, 44]) test(`the focused agent's row is marked as selected ${width < 160 ? "in the rail" : "in the wide list"}`, () => {
  const program = { name: "Claude", key: "claude", agent: true };
  const list = ["t1", "t2"].map((address, i) => ({
    address, pane: `p-${address}`, tab: address, space: "s1", space_name: "Project",
    program, title: address, status: "idle", seq: i, focused: address === "t2",
  }));
  const { agents } = harness([], {
    agents: () => list, terminals: () => list.map(a => ({ ...a, state: "live", labels: {} })),
    panes: () => list.map(a => ({ ...a, terminal: a.address })), focused: () => ({ agent: "t2" }),
    spaces: () => [{ tabs: list.map(a => ({ id: a.tab, name: a.address, named: true })) }],
    layout: () => ({ id: "sidebar", size: { px: width } }), shared: () => "grouped",
    theme: () => ({ selected: "selected", hover: "hover" }), setAgentOrder() {},
    div: element, v_flex: element, h_flex: element, svg: element, image: element,
  });
  const fills = new Map<string, unknown>();
  const walk = (node: any) => {
    if (node?.id?.startsWith("ag-t")) fills.set(node.id, node.bg);
    (node?.children ?? []).forEach(walk);
  };
  walk(agents.render({}).node);
  expect([...fills]).toEqual([["ag-t1", undefined], ["ag-t2", "selected"]]);
});

test("a title that opens with a bracket keeps it; each agent's own prefix still goes", () => {
  const title = new Function("View", "localStorage", "props", "run", `${source}; return title;`)(class {}, {}, () => ({}), () => {});
  const clean = new Function("View", "localStorage", "props", "run", `${source}; return clean;`)(class {}, {}, () => ({}), () => {});
  const claude = { program: { name: "claude", key: "claude" }, title: "" };
  // The reported bug: a Claude Code session renamed "[herdr] config" showed as "herdr] config".
  expect(title({ name: "3", named: false }, { ...claude, title: "[herdr] config" })).toBe("[herdr] config");
  // Titles as each agent writes them (from its source).
  const titles: [string, string][] = [
    ["[herdr] config", "[herdr] config"], // Claude Code: the session name
    ["⠋ [herdr] config | herdr-app", "[herdr] config | herdr-app"], // Codex working
    ["[ ! ] Action Required | [herdr] config | herdr-app", "Action Required | [herdr] config | herdr-app"], // Codex needs you
    ["[ . ] Action Required | [herdr] config | herdr-app", "Action Required | [herdr] config | herdr-app"], // ... its other blink phase
    ["● [ ! ] Action Required | herdr-app", "Action Required | herdr-app"], // ... with the microphone on
    ["✦  [herdr] config (herdr-app)", "[herdr] config (herdr-app)"], // Gemini working
    ["◇  Ready (herdr-app)", "Ready (herdr-app)"], // Gemini idle
    ["OC | [herdr] config", "OC | [herdr] config"], // OpenCode
    ["π - [herdr] config - herdr-app", "π - [herdr] config - herdr-app"], // Pi
    ["⠋ - Thinking - [herdr] config - grok", "Thinking - [herdr] config - grok"], // Grok: the spinner's " - " goes too
  ];
  for (const [raw, shown] of titles) expect(clean(raw)).toBe(shown);
});

test("a title's leading emoji stays, a status glyph before it goes", () => {
  const title = new Function("View", "localStorage", "props", "run", `${source}; return title;`)(class {}, {}, () => ({}), () => {});
  const row = (t: string) => title({ name: "3", named: false }, { program: { name: "claude", key: "claude" }, title: t });
  for (const e of ["🔴", "🟦", "✅", "❌", "⭐", "🚀", "🧠", "⚪", "🇰🇷", "👍🏽", "👨\u200d💻", "❤️", "⚙️", "#️⃣", "✋🏽"]) expect(row(`${e} login`)).toBe(`${e} login`);
  expect(row("\u2733 🟢 login")).toBe("🟢 login");
  expect(row("[ ! ] 🔴 login")).toBe("🔴 login");
  expect(row("\u25cf [ ! ] 🔴 login")).toBe("🔴 login");
  expect(row("\u2733 login")).toBe("login");
  expect(row("\u280b - Thinking")).toBe("Thinking");
  expect(row("✋  Action Required (proj)")).toBe("Action Required (proj)");
  expect(row("⏳  ❤️ deploy")).toBe("❤️ deploy");
  // A folder is still a folder behind its emoji.
  expect(row("🔴 ~/proj")).toBe("3");
  // An emoji is a name a person chose: alone, or beside the program's name, it is the row's name.
  expect(row("🔴")).toBe("🔴");
  expect(row("🔴 claude")).toBe("🔴 claude");
});

// What render() hands to records(): spawn keeps the lookup so a test can run it.
function recordsHarness(exec: (...args: any[]) => Promise<{ stdout: string }> = async () => ({ stdout: "" })) {
  const calls: unknown[][] = [];
  const { agents } = harness([], { exec: (...args: unknown[]) => { calls.push(args); return exec(...args); } });
  const spawned: ((cx: unknown) => Promise<void>)[] = [];
  const cx = { spawn: (body: (cx: unknown) => Promise<void>) => spawned.push(body), notify() {}, sleep: async () => {} };
  const rows = (all: any[], address: string) => {
    agents.recs = agents.records(all, cx);
    return agents.tree(all, address).map((s: any) => [s.t.name, s.lines.length, s.t.status]);
  };
  return { agents, calls, spawned, cx, rows };
}
const REVIEW = "a1111111111111111";
const SEARCH = "a2222222222222222";
const claude = (address: string, records: Record<string, unknown>) => ({ address, state: "live", program: { name: "Claude Code" }, foreground: { pid: 7 }, records });

test("an agent's records are rows under it, and a subagent's own subagent sits under that one", () => {
  const { agents, rows } = recordsHarness();
  agents.meta.set(`t1#${REVIEW}`, { up: null, name: "Review" });
  agents.meta.set(`t1#${SEARCH}`, { up: REVIEW, name: "Search" });
  const t1 = claude("t1", {
    [REVIEW]: { app: "claude-code", state: "working", title: "Review" },
    [SEARCH]: { app: "claude-code", state: "blocked", title: "Search" },
  });
  expect(rows([t1], "t1")).toEqual([["Review", 1, "working"], ["Search", 2, "blocked"]]);
  // A kept record of a finished or failed run is not work and does not ask for the user.
  const kept = claude("t3", { "subagents/1": { app: "hermes", state: "error", title: "worker" }, "subagents/2": { app: "hermes", state: "done", title: "scout" } });
  expect(rows([kept], "t3")).toEqual([["worker", 1, "idle"], ["scout", 1, "idle"]]);
  // Another agent's rows stay its own, and a terminal that ended has none.
  expect(rows([t1, claude("t2", {})], "t2")).toEqual([]);
  expect(rows([{ ...t1, state: "exited" }], "t1")).toEqual([]);
});

test("a subagent waiting on its own subagent stays as an idle row above it", () => {
  const { agents, rows } = recordsHarness();
  agents.meta.set(`t1#${REVIEW}`, { up: null, name: "Review" });
  agents.meta.set(`t1#${SEARCH}`, { up: REVIEW, name: "Search" });
  // Claude Code reports only the one still working.
  const t1 = claude("t1", { [SEARCH]: { app: "claude-code", state: "working", title: "Search" } });
  expect(rows([t1], "t1")).toEqual([["Review", 1, "idle"], ["Search", 2, "working"]]);
});

test("a subagent not seen before is looked up once, on its agent's machine; a shell never is", async () => {
  const file = (id: string, json: object) => `/home/u/.claude/projects/-w/s1/subagents/agent-${id}.meta.json:${JSON.stringify(json)}`;
  const { calls, spawned, cx, rows } = recordsHarness(async () => ({
    stdout: [file(REVIEW, { description: "Review", spawnDepth: 1 }), file(SEARCH, { description: "Search", parentAgentId: REVIEW, spawnDepth: 2 })].join("\n") + "\n",
  }));
  const remote = claude("vps/t3", { [SEARCH]: { app: "claude-code", state: "working", title: "Search" } });
  // Before the answer it sits directly under its agent.
  expect(rows([remote], "vps/t3")).toEqual([["Search", 1, "working"]]);
  rows([remote], "vps/t3");
  expect(spawned).toHaveLength(1);
  await spawned[0](cx);
  expect(calls).toHaveLength(1);
  expect(calls[0][0]).toBe("sh");
  expect((calls[0][1] as string[]).slice(2)).toEqual(["sh", "7"]);
  expect(calls[0][2]).toEqual({ on: "vps", timeout: 8000 });
  expect(rows([remote], "vps/t3")).toEqual([["Review", 1, "idle"], ["Search", 2, "working"]]);
  expect(spawned).toHaveLength(1);
  rows([claude("t4", { b9x2k: { app: "claude-code", state: "working", title: "dev server" } })], "t4");
  expect(spawned).toHaveLength(1);
});

test("a subagent whose file never shows stays under its agent, after six looks", async () => {
  const { calls, spawned, cx, rows } = recordsHarness();
  const t1 = claude("t1", { [SEARCH]: { app: "claude-code", state: "working", title: "Search" } });
  rows([t1], "t1");
  await spawned[0](cx);
  expect(calls).toHaveLength(6);
  expect(rows([t1], "t1")).toEqual([["Search", 1, "working"]]);
  expect(spawned).toHaveLength(1);
});

test("only sub-agent records get a row, judged by the app that sent them", () => {
  const { rows } = recordsHarness();
  const agent = (address: string, app: string, records: Record<string, unknown>) => ({ ...claude(address, records), report: { app } });
  // Claude Code: its subagents, not its background shells and monitors.
  const t1 = agent("t1", "claude-code", {
    [REVIEW]: { app: "claude-code", state: "working", title: "Review" },
    b1ri45apb: { app: "claude-code", state: "working", title: "npm run dev" },
    bm0n1t0r2: { app: "claude-code", state: "working", title: "watch the logs" },
  });
  expect(rows([t1], "t1")).toEqual([["Review", 1, "working"]]);
  // Codex: only its startup dialogs; Pi and apps the list doesn't know: nothing to list.
  expect(rows([agent("t2", "codex", { "startup/trust": { app: "codex", state: "blocked", title: "Trust this folder?" } })], "t2")).toEqual([]);
  expect(rows([agent("t3", "pi", { r1: { app: "pi", state: "working", title: "x" } })], "t3")).toEqual([]);
  expect(rows([agent("t4", "other", { [REVIEW]: { app: "other", state: "working", title: "x" } })], "t4")).toEqual([]);
  // Hermes: every record is a helper; a record without its own app is the terminal's.
  expect(rows([agent("t5", "hermes", { "helper/1": { state: "working", title: "Research" } })], "t5")).toEqual([["Research", 1, "working"]]);
});

test("subagents whose files name each other as parent still show", () => {
  const { agents, rows } = recordsHarness();
  agents.meta.set(`t1#${REVIEW}`, { up: SEARCH, name: "Review" });
  agents.meta.set(`t1#${SEARCH}`, { up: REVIEW, name: "Search" });
  const t1 = claude("t1", {
    [REVIEW]: { app: "claude-code", state: "working", title: "Review" },
    [SEARCH]: { app: "claude-code", state: "working", title: "Search" },
  });
  expect(rows([t1], "t1")).toEqual([["Review", 1, "working"], ["Search", 2, "working"]]);
});

// The priority list as it renders live terminals with records: which section each agent
// sits in, and each row's text. Terminals with a parent are pane-less `hc run` sub-agents.
function recordsRender(terms: { address: string; app: string; parent?: string; status?: string; records?: Record<string, unknown> }[]) {
  const program = { name: "Agent", key: "agent", agent: true };
  const list = terms.filter(k => !k.parent).map((k, i) => ({
    address: k.address, pane: `p-${k.address}`, tab: `tab-${k.address}`, space: "s1", space_name: "Project",
    program, title: `Task ${k.address}`, status: k.status ?? "idle", seq: i,
  }));
  const { agents } = harness([], {
    agents: () => list,
    terminals: () => terms.map(k => ({ address: k.address, parent: k.parent ?? null, state: "live", status: k.status ?? "idle", program, labels: {}, report: { app: k.app }, records: k.records ?? {} })),
    panes: () => list.map(a => ({ tab: a.tab, terminal: a.address, program, title: a.title })), focused: () => null,
    spaces: () => [{ tabs: list.map(a => ({ id: a.tab, name: a.title, named: true })) }],
    layout: () => ({ id: "sidebar", size: { px: 268 } }), shared: () => "priority",
    theme: () => ({}), setAgentOrder() {}, exec: async () => ({ stdout: "" }),
    div: element, v_flex: element, h_flex: element, svg: element, image: element,
  });
  const section = new Map<string, string>();
  const texts = new Map<string, string>();
  let current = "";
  const walk = (node: any) => {
    if (node?.id?.startsWith("sec-")) current = ["Needs you", "Done", "Working", "Idle"].find(label => textOf(node).includes(label))!;
    if (node?.id?.startsWith("ag-t")) section.set(node.id.slice(3), current);
    if (/^(ag|sub)-t/.test(node?.id ?? "")) texts.set(node.id, textOf(node));
    (node?.children ?? []).forEach(walk);
  };
  walk(agents.render({ spawn() {}, notify() {} }).node);
  return { section, texts };
}

test("a background shell does not lift an idle agent to Working; a subagent does", () => {
  const shell = recordsRender([{ address: "t1", app: "claude-code", records: { b1ri45apb: { app: "claude-code", state: "working", title: "npm run dev" } } }]);
  expect(shell.section.get("t1")).toBe("Idle");
  expect([...shell.texts.keys()]).toEqual(["ag-t1"]);
  const sub = recordsRender([{ address: "t1", app: "claude-code", records: { [REVIEW]: { app: "claude-code", state: "working", title: "Review" } } }]);
  expect(sub.section.get("t1")).toBe("Working");
  expect(sub.texts.get(`sub-t1#${REVIEW}`)).toContain("Review");
});

test("a hidden record that waits for the user keeps its idle agent, and the agent above it, under Needs you", () => {
  const trust = { "startup/trust": { app: "codex", state: "blocked", title: "Trust this folder?" } };
  const own = recordsRender([{ address: "t1", app: "codex", records: trust }]);
  expect(own.section.get("t1")).toBe("Needs you");
  expect([...own.texts.keys()]).toEqual(["ag-t1"]);
  // A hidden record that only works says nothing.
  expect(recordsRender([{ address: "t1", app: "codex", records: { "startup/update": { app: "codex", state: "working", title: "Updating" } } }]).section.get("t1")).toBe("Idle");
  // An `hc run` Codex at its trust dialog, under an idle Claude Code.
  const child = recordsRender([{ address: "t1", app: "claude-code" }, { address: "t3", app: "codex", parent: "t1", records: trust }]);
  expect(child.section.get("t1")).toBe("Needs you");
  expect(child.texts.get("sub-t3")).toContain("!");
});
