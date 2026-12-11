import { test, expect } from "bun:test";
import { readFile } from "node:fs/promises";

const source = await readFile(new URL("../defaults/mods/changes/main.js", import.meta.url), "utf8");
const filesSource = await readFile(new URL("../defaults/mods/files/main.js", import.meta.url), "utf8");
const rowsSource = source.slice(source.indexOf("const untab ="), source.indexOf("\nexport default class"));
const diffRows = new Function(`${rowsSource}; return diffRows;`)();

test("Changes keeps tab indentation, to the next 4-column stop", () => {
  const rows = diffRows(["@@ -1,2 +1,2 @@", "-\tif x {", "+\t\tif x {", " a\tb", "+    spaces"]);
  expect(rows.map((r: { text: string }) => r.text)).toEqual(["@@ -1,2 +1,2 @@", "    if x {", "        if x {", "a   b", "    spaces"]);
});

// A timer turn runs every promise continuation that is ready.
const settled = () => new Promise(resolve => setTimeout(resolve));
const held = () => { let release!: () => void; const wait = new Promise<void>(resolve => { release = resolve; }); return { wait, release }; };
const never = new Promise<void>(() => {});
type Answer<T> = T & { wait?: Promise<void>; fail?: boolean; raw?: string };

// The panel on a machine with git repos /repo-a and /repo-b; any other folder is not a repo.
// Each git status in a repo, and each read of a file, takes the next answer queued for it, after its
// wait; without one, a repo has one untracked file (a.txt, b.txt) and a file reads "text".
async function panel(
  statuses: Record<string, Answer<{ files: string[] }>[]> = {},
  reads: Record<string, Answer<{ text: string }>[]> = {},
  both = false,
  startDelay = 50,
  options: { machine?: string | null; layout?: unknown; numstat?: string; diffs?: Record<string, string> } = {},
) {
  const at = { cwd: "/repo-a", active: true, visible: true, machine: options.machine ?? null, layout: options.layout ?? null };
  const directoryEntries = new Set(["a.txt"]);
  const asked: string[] = [], statusArgs: string[][] = [], diffPaths: string[] = [], readPaths: string[] = [], listCalls: string[] = [], vm = {};
  let now = 1;
  const sleepers: { at: number, wake: () => void }[] = [];
  const watches = new Set<(paths: string[]) => void>();
  const define = (source: string) => new Function("View", "InputState", "spaces", "panes", "focused", "exec", "readTextFile", "watchFolder", "window", "layout", "globalThis", "Date",
    source.replace(/^import .*;\n/gm, "").replace("export default class", "return class"))(
    class {},
    { new: () => ({ on() {}, value: () => "", set_value() {} }) },
    () => [{ active: true, folder: at.cwd, machine: at.machine }], () => [], () => null,
    async (command: string, args: string[], { cwd }: { cwd: string }) => {
      if (command === "sh") {
        listCalls.push(args.at(-1) ?? "");
        return { code: 0, stdout: [...directoryEntries].map(entry => `f\0${entry}\0`).join(""), stderr: "" };
      }
      const repo = /^\/repo-[ab]/.exec(cwd)?.[0];
      if (!repo) return { code: 128, stdout: "", stderr: "not a git repository" };
      if (args.includes("--show-toplevel")) return { code: 0, stdout: `${repo}\n`, stderr: "" };
      if (args.includes("status")) {
        asked.push(repo);
        statusArgs.push([...args]);
        const answer = statuses[repo]?.shift() ?? { files: [`${repo.slice(-1)}.txt`] };
        await answer.wait;
        if (answer.fail) return { code: 128, stdout: "", stderr: "fatal: bad object HEAD" };
        const stdout = answer.raw ?? answer.files.map(f => (/^[ MARCUD?!]{2} /.test(f) ? f : `?? ${f}`) + "\0").join("");
        return { code: 0, stdout, stderr: "" };
      }
      if (args.includes("--verify") && args.includes("HEAD")) {
        return options.numstat !== undefined ? { code: 0, stdout: "deadbeef\n", stderr: "" } : { code: 128, stdout: "", stderr: "no HEAD" };
      }
      if (args.includes("--numstat")) return { code: 0, stdout: options.numstat ?? "", stderr: "" };
      if (args.includes("diff")) {
        const path = args.at(-1) ?? "";
        diffPaths.push(path);
        return { code: 0, stdout: options.diffs?.[path] ?? "", stderr: "" };
      }
      return { code: 0, stdout: "", stderr: "" };
    },
    async (path: string) => {
      readPaths.push(path);
      const answer = reads[path]?.shift() ?? { text: "text\n" };
      await answer.wait;
      return answer.text;
    },
    () => {
      let deliver!: (paths: string[]) => void;
      const promise = new Promise<string[]>(resolve => { deliver = resolve; watches.add(resolve); });
      return Object.assign(promise, { cancel() { watches.delete(deliver); deliver([]); } });
    },
    () => ({ active: at.active, visible: at.visible }), () => at.layout, vm, { now: () => now },
  );
  const Changes = define(source), view = new Changes();
  const ticks: ((cx: unknown) => void)[] = [];
  const cx = {
    focus_handle: () => ({}),
    timer: { every(_interval: number, tick: (cx: unknown) => void) { ticks.push(tick); } },
    sleep(ms: number) { return new Promise<void>(wake => sleepers.push({ at: now + ms, wake })); },
    notify() {},
    spawn(task: (cx: unknown) => Promise<unknown>) {
      let done = false;
      task(cx).finally(() => { done = true; });
      return { is_done: () => done };
    },
  };
  const wait = async (ms: number) => {
    const until = now + ms;
    for (;;) {
      sleepers.sort((a, b) => a.at - b.at);
      const next = sleepers[0];
      if (!next || next.at > until) break;
      now = next.at;
      sleepers.shift()?.wake();
      await settled();
    }
    now = until;
    await settled();
  };
  view.init({}, cx);
  const files = both ? new (define(filesSource))() : null;
  files?.init({}, cx);
  await settled();
  await wait(startDelay);
  const show = async (cwd: string) => { at.cwd = cwd; view.refresh(cx); await settled(); await wait(50); };
  const edit = async (name = "a.txt") => {
    now++;
    directoryEntries.add(name);
    const listeners = [...watches];
    watches.clear();
    for (const deliver of listeners) deliver([`${at.cwd}/${name}`]);
    await settled();
  };
  return {
    view, files, cx, show, asked, statusArgs, diffPaths, readPaths, listCalls, edit, at,
    wait,
    poll: async () => { for (const tick of ticks) tick(cx); await settled(); await wait(50); },
    paths: () => view.files.map((f: { path: string }) => f.path),
    preview: () => view.rows.map((r: { text: string }) => r.text),
  };
}

test.each([
  ["Bengali spacing marks", "বাংলা ".repeat(8) + "END", 51],
  ["tab-indented CJK glyphs", "\t" + "界".repeat(20) + "END", 47],
])("Changes leaves horizontal room for %s", async (_name, text, columns) => {
  const h = await panel({}, { "/repo-a/a.txt": [{ text }] });
  expect(h.view.longest).toBeGreaterThanOrEqual(columns);
});

test("Changes follows a space switch while the last repo's preview never finishes", async () => {
  const h = await panel({}, { "/repo-a/a.txt": [{ text: "", wait: never }] });
  expect(h.paths()).toEqual(["a.txt"]);
  await h.show("/repo-b");
  expect(h.paths()).toEqual(["b.txt"]);
  await h.show("/plain");
  expect(h.paths()).toEqual([]);
  expect(h.view.error).toBe("Not a git repository");
});

test("Changes runs one load at a time in a repo, even when the one it left finishes late", async () => {
  const preview = held(), status = held();
  const h = await panel({ "/repo-b": [{ files: ["b.txt"], wait: status.wait }] }, { "/repo-a/a.txt": [{ text: "text\n", wait: preview.wait }] });
  await h.show("/repo-b");
  preview.release();
  await settled();
  h.view.refresh(h.cx);
  await settled();
  expect(h.asked).toEqual(["/repo-a", "/repo-b"]);
  status.release();
  await settled();
  await h.wait(50);
  expect(h.paths()).toEqual(["b.txt"]);
  expect(h.view.loading).toBe(false);
});

test("Changes keeps the newer list when a load from an earlier visit to the repo finishes last", async () => {
  const first = held();
  const h = await panel({ "/repo-a": [{ files: ["old.txt"], wait: first.wait }, { files: ["new.txt"] }] });
  await h.show("/repo-b");
  await h.show("/repo-a");
  expect(h.paths()).toEqual(["new.txt"]);
  first.release();
  await settled();
  await h.wait(50);
  expect(h.paths()).toEqual(["new.txt"]);
  expect(h.view.loading).toBe(false);
});

test("Changes keeps the newer preview when one from an earlier visit to the repo finishes last", async () => {
  const first = held();
  const h = await panel({}, { "/repo-a/a.txt": [{ text: "old\n", wait: first.wait }, { text: "new\n" }] });
  await h.show("/repo-b");
  await h.show("/repo-a");
  expect(h.preview()).toEqual(["@@ -0,0 +1,1 @@", "new"]);
  first.release();
  await settled();
  expect(h.preview()).toEqual(["@@ -0,0 +1,1 @@", "new"]);
});

test("Files and Changes use one status and both catch edits during it", async () => {
  const first = held();
  const h = await panel({ "/repo-a": [{ files: [], wait: first.wait }, { files: ["a.txt"] }] }, {}, true);
  expect(h.asked).toEqual(["/repo-a"]);
  await h.edit();
  await h.edit();
  expect(h.asked).toEqual(["/repo-a"]);
  first.release();
  await settled();
  await h.wait(50);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a"]);
  expect(h.paths()).toEqual(["a.txt"]);
  expect(h.files.marks).toEqual({ "/repo-a/a.txt": "A" });
});

test("Files lists a file created between its directory listing and the Git scan", async () => {
  const h = await panel({ "/repo-a": [{ files: ["created.txt"] }] }, {}, true, 0);
  await h.edit("created.txt");
  await h.wait(50);
  await h.poll();
  expect(h.files.entries.get("").map((entry: { name: string }) => entry.name)).toContain("created.txt");
  expect(h.files.marks).toEqual({ "/repo-a/created.txt": "A" });
  expect(h.asked).toEqual(["/repo-a"]);
});

test("Changes backs off a slow poll until five scan lengths after it finished", async () => {
  const first = held();
  const h = await panel({ "/repo-a": [{ files: [], wait: first.wait }] });
  await h.wait(5000);
  first.release();
  await settled();
  await h.wait(24900);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a"]);
  await h.wait(200);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a"]);
});

test("Changes doesn't rescan in a loop when git status keeps failing after an edit", async () => {
  const failing = Array.from({ length: 50 }, () => ({ files: [], fail: true }));
  const h = await panel({ "/repo-a": failing });
  expect(h.view.error).toContain("bad object HEAD");
  const before = h.asked.length;
  await h.edit();
  for (let frame = 0; frame < 60; frame++) {
    h.view.refreshIfDue(h.cx);
    await h.wait(16);
  }
  expect(h.asked.length - before).toBeLessThanOrEqual(1);
});

test("Files and Changes space out watch scans, pause while unfocused and catch up once", async () => {
  const first = held();
  const h = await panel({ "/repo-a": [{ files: [], wait: first.wait }] }, {}, true);
  await h.wait(5000);
  first.release();
  await h.wait(50);
  await h.edit();
  await h.edit();
  await h.wait(5000);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a"]);

  h.at.active = false;
  await h.edit();
  await h.wait(30000);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a"]);

  h.at.active = true;
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a"]);
  expect(h.paths()).toEqual(["a.txt"]);
  expect(h.files.marks).toEqual({ "/repo-a/a.txt": "A" });
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a"]);
});

const panelLayout = (hidden: boolean, active: "files" | "changes") => ({
  id: "root",
  type: "row",
  children: [{
    id: "panel",
    type: "column",
    hidden,
    children: [{
      id: "panel-body",
      type: "stack",
      active,
      children: [
        { id: "files", type: "block", content: { mod: "files", props: { bare: true } } },
        { id: "changes", type: "block", content: { mod: "changes", props: { bare: true } } },
      ],
    }],
  }],
});

test("Files and Changes pause remote polling when hidden or inactive in a stack and catch up when shown", async () => {
  const h = await panel({}, {}, true, 50, { machine: "remote", layout: panelLayout(false, "files") });
  expect(h.asked).toEqual(["/repo-a"]);
  const listsAfterInit = h.listCalls.length;

  // Hide the whole panel: neither Files nor Changes should poll while hidden.
  h.at.layout = panelLayout(true, "files");
  await h.wait(60000);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a"]);
  expect(h.listCalls.length).toBe(listsAfterInit);

  // Show only Changes: Changes catches up, while Files (inactive stack child) stays paused.
  h.at.layout = panelLayout(false, "changes");
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a"]);
  expect(h.listCalls.length).toBe(listsAfterInit);

  // Minimizing/hiding the OS window also pauses polling.
  h.at.visible = false;
  await h.wait(60000);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a"]);

  // Restoring visibility catches up once.
  h.at.visible = true;
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a", "/repo-a"]);
});

test("Files and Changes collapse oversized untracked trees and keep folder marks", async () => {
  const huge = Array.from({ length: 12000 }, (_, i) => `?? big-dir/file-${String(i).padStart(5, "0")}.dat`).join("\0") + "\0";
  const h = await panel(
    {
      "/repo-a": [
        { files: [], raw: huge },
        { files: ["big-dir/", "note.txt"] },
        { files: ["note.txt"] },
        { files: ["note.txt"] },
      ],
    },
    {},
    true,
    50,
    { machine: "remote" },
  );
  expect(h.statusArgs[0]).toContain("--untracked-files=all");

  // Large remote status backs off past the 10-second default interval.
  await h.wait(15000);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a"]);

  // After backoff, the next scan collapses untracked directories.
  await h.wait(50000);
  await h.poll();
  expect(h.statusArgs[1]).toContain("--untracked-files=normal");
  expect(h.files.markFor("/repo-a/big-dir")).toBe("A");
  expect(h.files.markFor("/repo-a/big-dir/nested/deep.dat")).toBe("A");
  expect(h.files.markFor("/repo-a/note.txt")).toBe("A");
  expect(h.files.markFor("/repo-a/other.txt")).toBeUndefined();

  // Changes prefers previewing a real file over an untracked folder, and explains folders without reading them.
  expect(h.view.open).toBe("note.txt");
  const readsBeforePick = h.readPaths.length;
  h.view.pick("big-dir", h.cx);
  await settled();
  expect(h.readPaths.length).toBe(readsBeforePick);
  expect(h.preview()).toEqual(["Untracked folder · browse individual files in the Files panel"]);

  // Once the untracked folder is gone, scanning recovers to --untracked-files=all.
  await h.wait(12000);
  await h.poll();
  expect(h.statusArgs[2]).toContain("--untracked-files=normal");
  await h.wait(12000);
  await h.poll();
  expect(h.statusArgs[3]).toContain("--untracked-files=all");
});

test("Changes skips git diff for binary files and backs off remote polling after large diffs", async () => {
  const bigDiff = "@@ -1,1 +1,1 @@\n+" + "x".repeat(200 * 1024) + "\n";
  const h = await panel(
    { "/repo-a": [{ files: [" M big.txt", " M bin.dat"] }, { files: [" M big.txt", " M bin.dat"] }] },
    {},
    false,
    50,
    { machine: "remote", numstat: "1\t1\tbig.txt\0-\t-\tbin.dat\0", diffs: { "big.txt": bigDiff } },
  );
  expect(h.diffPaths).toEqual(["big.txt"]);

  // Picking a binary file skips git diff completely.
  h.view.pick("bin.dat", h.cx);
  await settled();
  expect(h.diffPaths).toEqual(["big.txt"]);
  expect(h.preview()).toEqual(["Binary file changed"]);

  // Large remote diff (200 KiB -> 30s backoff) holds off past the default 10s poll interval.
  await h.wait(15000);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a"]);

  await h.wait(16000);
  await h.poll();
  expect(h.asked).toEqual(["/repo-a", "/repo-a"]);
});
