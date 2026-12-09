import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

const source = (await readFile(new URL("../defaults/mods/sheet-side/agents.js", import.meta.url), "utf8"))
  .replace(/^import .*;\n/gm, "").replace(/^export /gm, "");

function element() {
  const node = { id: "", children: [] as any[] };
  const el: any = new Proxy(node, { get: (_, method) => {
    if (method === "node") return node;
    return (...args: any[]) => {
      if (method === "id") node.id = args[0];
      if (method === "on_click") (node as any).click = args[0];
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

const REVIEW = "a1111111111111111";
const trust = { "startup/trust": { app: "codex", state: "blocked", title: "Trust this folder?" } };

// The sidebar's agent list (priority, idle open) as it renders live terminals with records:
// which section each agent sits in, each row's text, and what clicking a row runs.
// Terminals with a parent are pane-less `hc run` helpers.
function render(terms: { address: string; app: string; parent?: string; status?: string; records?: Record<string, unknown> }[], rail = false) {
  const program = { name: "Agent", key: "agent", agent: true };
  const list = terms.filter(k => !k.parent).map((k, i) => ({
    address: k.address, pane: `p-${k.address}`, tab: `tab-${k.address}`, space: "s1", space_name: "Project",
    program, title: `Task ${k.address}`, status: k.status ?? "idle", seq: i,
  }));
  const runs: unknown[][] = [];
  const spawned: unknown[] = [];
  const globals = {
    agents: () => list,
    terminals: () => terms.map(k => ({ address: k.address, parent: k.parent ?? null, state: "live", status: k.status ?? "idle", program, labels: {}, report: { app: k.app }, foreground: { pid: 7 }, records: k.records ?? {} })),
    panes: () => list.map(a => ({ tab: a.tab, terminal: a.address, program, title: a.title })), focused: () => null,
    spaces: () => [{ tabs: list.map(a => ({ id: a.tab, name: a.title, named: true })) }],
    hc: async () => ({ code: 0 }), run: (...args: unknown[]) => runs.push(args), shared: () => null,
    setAgentOrder() {}, window: () => null, layoutOptions: () => ({}), exec: async () => ({ stdout: "" }),
    div: element, image: element, svg: element, h_flex: element,
    localStorage: { getItem: (key: string) => key === "idle.open" ? "true" : null, setItem() {} },
  };
  const AgentList = new Function(...Object.keys(globals), `${source}\nreturn AgentList;`)(...Object.values(globals));
  const cx = { spawn: (body: unknown) => spawned.push(body), notify() {}, timer: { every() {}, after() {} } };
  const rows = new AgentList(cx, false).rows({}, rail, cx);
  const section = new Map<string, string>();
  const texts = new Map<string, string>();
  const clicks = new Map<string, () => void>();
  let current = "";
  const walk = (node: any) => {
    if (node?.id?.startsWith("agent-section-")) current = ["Needs you", "Done", "Working", "Idle"].find(label => textOf(node).includes(label))!;
    if (/^agent-t/.test(node?.id ?? "")) section.set(node.id.slice(6), current);
    if (/^(agent|helper)-t/.test(node?.id ?? "")) { texts.set(node.id, textOf(node)); clicks.set(node.id, node.click); }
    (node?.children ?? []).forEach(walk);
  };
  rows.forEach((row: any) => walk(row.node));
  return { section, texts, clicks, runs, spawned };
}

test("the sidebar lists an agent's subagent records under it, and a row goes to the agent", () => {
  const { section, texts, clicks, runs, spawned } = render([{ address: "t1", app: "claude-code", records: { [REVIEW]: { app: "claude-code", state: "working", title: "Review" } } }]);
  expect(section.get("t1")).toBe("Working");
  expect(texts.get(`helper-t1-t1#${REVIEW}`)).toContain("Review");
  clicks.get(`helper-t1-t1#${REVIEW}`)!();
  expect(runs).toEqual([["pane.focus", { terminal: "t1" }]]);
  // Who started it is looked up once, in the background.
  expect(spawned).toHaveLength(1);
});

test("the sidebar shows only sub-agent records, judged by the app that sent them", () => {
  // Claude Code's background shell and Codex's startup dialog get no row; a shell does not say Working.
  const { section, texts } = render([
    { address: "t1", app: "claude-code", records: { b1ri45apb: { app: "claude-code", state: "working", title: "npm run dev" } } },
    { address: "t2", app: "codex", records: { "startup/update": { app: "codex", state: "working", title: "Updating" } } },
    { address: "t3", app: "hermes", records: { "helper/1": { state: "working", title: "Research" } } },
  ]);
  expect(section.get("t1")).toBe("Idle");
  expect(section.get("t2")).toBe("Idle");
  expect(section.get("t3")).toBe("Working");
  expect([...texts.keys()].filter(id => id.startsWith("helper-"))).toEqual(["helper-t3-t3#helper/1"]);
});

test("a hidden record that waits for the user keeps its idle agent, and the agent above it, under Needs you", () => {
  const own = render([{ address: "t1", app: "codex", records: trust }]);
  expect(own.section.get("t1")).toBe("Needs you");
  expect([...own.texts.keys()]).toEqual(["agent-t1"]);
  const child = render([{ address: "t1", app: "claude-code" }, { address: "t3", app: "codex", parent: "t1", records: trust }]);
  expect(child.section.get("t1")).toBe("Needs you");
  expect(child.texts.get("helper-t1-t3")).toContain("!");
  // The rail says so too.
  expect(render([{ address: "t1", app: "codex", records: trust }], true).texts.get("agent-t1")).toContain("!");
});
