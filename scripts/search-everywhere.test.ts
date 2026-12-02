import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";
import { CHUNK_ROWS, HISTORY_ROWS, QUERY_LIMIT, RESULT_LIMIT, literalPattern, scanRows } from "../defaults/mods/search-everywhere/search.js";

const source = await readFile(new URL("../defaults/mods/search-everywhere/main.js", import.meta.url), "utf8");
const row = (text: string, wrapped = false) => ({ cells: [...text].map((text) => ({ text })), wrapped });

function fixture() {
  const first = { pane: "pa", terminal: "t1", tab: "a" };
  const second = { pane: "pb", terminal: "remote/t2", tab: "remote/b" };
  const text = new Map([
    [first.terminal, [row("Current tab")]],
    [second.terminal, [row("Earlier line"), row("Other space: BUILD PASSED")]],
  ]);
  const calls: unknown[][] = [];
  const jobs: Promise<void>[] = [];
  const timers: (() => void)[] = [];
  const cx = {
    focus_handle() {}, notify() {},
    sleep: () => new Promise<void>((resolve) => timers.push(resolve)),
    spawn(fn: (cx: unknown) => Promise<void>) { jobs.push(fn(cx)); },
  };
  const imports = {
    View: class {}, InputState: { new: () => ({ on() {}, focus() {} }) },
    ScrollHandle: { new: () => ({ scroll_to_item() {} }) },
    closeOverlay: (id: string) => calls.push(["close", id]),
    focused: () => first, panes: () => [first, second],
    props: () => ({ overlay: "search" }),
    spaces: () => [
      { name: "Local", tabs: [{ id: "a", name: "Current" }] },
      { name: "Builds", tabs: [{ id: "remote/b", name: "Tests" }] },
    ],
    run: (...args: unknown[]) => calls.push(args),
    terminalRows(terminal: string, from: number, count: number) {
      const rows = text.get(terminal);
      return rows ? { total: rows.length, rows: rows.slice(from, from + count) } : null;
    },
    CHUNK_ROWS, HISTORY_ROWS, QUERY_LIMIT, RESULT_LIMIT, literalPattern, scanRows,
  };
  const Search = new Function(...Object.keys(imports), source.replace(/^import .*;\n/gm, "").replace("export default class", "return class"))(...Object.values(imports));
  const view = new Search();
  view.init({}, cx);
  const step = async () => { timers.shift()?.(); await Promise.resolve(); };
  async function finish() {
    for (let i = 0; timers.length; i++) {
      expect(i).toBeLessThan(40);
      await step();
    }
    await Promise.all(jobs);
  }
  return { view, cx, text, calls, step, finish };
}

test("finds literal, case-insensitive matches newest first", () => {
  const hits = scanRows([row("a.[B] first"), row("AxB"), row("last a.[b]")], 10, literalPattern("A.[b]")).matches;
  expect(hits).toEqual([
    { row: 12, preview: "last a.[b]" }, { row: 10, preview: "a.[B] first" },
  ]);
});

test("joins soft wraps across read chunks but not hard line breaks", () => {
  const pattern = literalPattern("error code");
  const tail = scanRows([row("code 42")], 11, pattern);
  expect(scanRows([row("error ", true)], 10, pattern, tail.next).matches)
    .toEqual([{ row: 10, preview: "error code 42" }]);
  expect(scanRows([row("error ")], 10, pattern, tail.next).matches).toEqual([]);
});

test("keeps a wide grapheme and does not duplicate a match in a wrapped row", () => {
  const wide = { cells: [{ text: "漢", wide: true }, { text: "É" }, { text: "" }, { text: "x" }], wrapped: false };
  expect(scanRows([row("prefix ", true), wide], 10, literalPattern("漢é x")).matches)
    .toEqual([{ row: 11, preview: "漢É x" }]);
});

test("bounds the preview around the match and removes control characters", () => {
  const text = "x".repeat(300) + "needle\u001b‮" + "y".repeat(300);
  const [hit] = scanRows([row(text)], 0, literalPattern("needle")).matches;
  expect(hit.preview).toMatch(/^…x+needle +y+…$/);
  expect(hit.preview.length).toBeLessThan(100);
});

test("finds an inactive space and focuses its pane before scrolling", async () => {
  const { view, cx, calls, finish } = fixture();
  view.search("build passed", cx);
  await finish();
  const [hit] = view.results;
  expect(view.results).toHaveLength(1);
  expect(hit.label).toBe("Builds / Tests · remote/t2");
  expect(hit.preview).toBe("Other space: BUILD PASSED");
  view.open(hit, cx);
  expect(calls).toEqual([
    ["close", "search"],
    ["pane.focus", { pane: "pb" }],
    ["terminal.scroll", { terminal: "remote/t2", to: "top" }],
    ["terminal.scroll", { terminal: "remote/t2", lines: 1 }],
  ]);
});

test("matches typed spaces without matching empty padding", async () => {
  const { view, cx, text, finish } = fixture();
  const padded = row("needle");
  padded.cells.push({ text: "" });
  text.set("t1", [row(" needle "), padded]);
  for (const query of [" needle", "needle "]) {
    view.search(query, cx);
    await finish();
    expect(view.query).toBe(query);
    expect(view.results.map((hit: { row: number }) => hit.row)).toEqual([0]);
  }
  view.search("  ", cx);
  expect(view.results).toHaveLength(0);
  expect(view.message).toBe("Type to search.");
});

test("replacing a query discards the earlier scan", async () => {
  const { view, cx, step, finish } = fixture();
  view.search("current tab", cx);
  await step();
  expect(view.results[0].terminal).toBe("t1");
  view.search("build passed", cx);
  await finish();
  expect(view.results.map((hit: { terminal: string }) => hit.terminal)).toEqual(["remote/t2"]);
});

test("refreshes stale results without moving a terminal", async () => {
  const { view, cx, text, calls, finish } = fixture();
  view.search("build passed", cx);
  await finish();
  text.set("remote/t2", [row("History was cleared")]);
  view.open(view.results[0], cx);
  await finish();
  expect(calls).toEqual([]);
  expect(view.results).toHaveLength(0);
});

test("limits history and results and reports unavailable panes", async () => {
  const { view, cx, text, finish } = fixture();
  text.set("t1", [row("needle"), ...Array.from({ length: HISTORY_ROWS }, () => row("newer"))]);
  text.delete("remote/t2");
  view.search("needle", cx);
  await finish();
  expect(view.results).toHaveLength(0);
  expect(view.message).toContain("1 unavailable or incomplete");
  view.search("newer", cx);
  await finish();
  expect(view.results).toHaveLength(RESULT_LIMIT);
  expect(view.message).toContain("Refine your search");
});
