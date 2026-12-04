import { test, expect } from "bun:test";
import { chmod, readFile, mkdtemp, mkdir, writeFile, rm, symlink } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const source = await readFile(new URL("../defaults/mods/files/main.js", import.meta.url), "utf8");
const directorySource = source.slice(source.indexOf("const PER_FOLDER"), source.indexOf("\nexport default class"));
const loadDirectory = (exec: Function, platform: string, settings = {}) => new Function("exec", "window", "settings", `${directorySource}; return directory;`)(exec, () => ({ platform }), () => settings);
async function runCommand(command: string, args: string[]) {
  // Hidden like the app's spawns: a visible console would give PowerShell UTF-8 and hide code page bugs.
  const p = Bun.spawn([command, ...args], { stdout: "pipe", stderr: "pipe", windowsHide: true });
  const [code, stdout, stderr] = await Promise.all([p.exited, new Response(p.stdout).text(), new Response(p.stderr).text()]);
  return { code, stdout, stderr };
}

const platform = process.platform === "win32" ? "windows" : process.platform;
const directory = loadDirectory(runCommand, platform);

async function filesPanel(root: string, run = runCommand) {
  const Files = new Function("View", "spaces", "panes", "focused", "exec", "watchFolder", "window", "settings", "Date",
    source.replace(/^import .*;\r?\n/gm, "").replace("export default class", "return class"))(
    class {}, () => [{ active: true, folder: root }], () => [], () => null,
    async (command: string, args: string[]) => command === "git" ? { code: 128 } : run(command, args),
    () => new Promise(() => {}), () => ({ platform }), () => ({}), { now: () => now },
  );
  let now = 0;
  let tick: (cx: unknown) => void;
  let task: Promise<void>;
  const cx = {
    timer: { every(_interval: number, callback: (cx: unknown) => void) { tick = callback; } },
    notify() {},
    spawn(run: (cx: unknown) => Promise<void>) { task = run(cx); },
  };
  const view = new Files();
  view.init({}, cx);
  await task!;
  return {
    children: (path = "") => view.entries.get(path)?.map((entry: { name: string }) => entry.name),
    error: () => view.error,
    async expand(path: string) { view.toggle(path, cx); await task; },
    async refresh() { view.refresh(cx); await task; },
    async advanceClock(ms: number) { now += ms; tick(cx); await task; },
  };
}

test("Files previews guest files under / without constructing a UNC path", async () => {
  const reads: string[] = [];
  const Files = new Function("View", "readTextFile", `${source.replace(/^import .*;$/gm, "").replace("export default class", "class")}; return Files;`)(
    class {}, async (path: string) => { reads.push(path); return null; },
  );
  const files = new Files();
  files.root = "/";
  files.current = () => true;
  let pending: Promise<void> | undefined;
  files.show("etc/hosts", { spawn: (f: (cx: { notify(): void }) => Promise<void>) => { pending = f({ notify() {} }); } });
  await pending;
  expect(reads).toEqual(["/etc/hosts"]);
});

test("Files retries a remote Windows directory with PowerShell on that machine", async () => {
  const calls: { command: string; args: string[]; on: string }[] = [];
  const list = loadDirectory(async (command: string, args: string[], options: { on: string }) => {
    calls.push({ command, args, on: options.on });
    if (command === "sh") throw new Error("herdr.exec: cannot start sh: program not found");
    return { code: 0, stdout: '{"name":"中文.txt","dir":false}', stderr: "" };
  }, "linux");
  const path = "C:/O’Brien's $folder";
  expect(await list(path, "winvm")).toEqual([{ name: "中文.txt", dir: false }]);
  expect(calls.map(c => [c.command, c.on])).toEqual([["sh", "winvm"], ["powershell", "winvm"]]);
  expect(calls[0].args.at(-1)).toBe(path);
  expect(calls[1].args.at(-1)).toContain("'C:/O’’Brien''s $folder'");
  expect(calls[1].args.at(-1)).toContain("[Console]::OutputEncoding");
});

test("Files does not mask remote command failures with PowerShell", async () => {
  for (const failure of [new Error("connection lost"), new Error("cannot start sh: permission denied"), { code: 1, stdout: "", stderr: "folder denied" }]) {
    const calls: string[] = [];
    const list = loadDirectory(async (command: string) => {
      calls.push(command);
      if (failure instanceof Error) throw failure;
      return failure;
    }, "linux");
    await expect(list("/folder", "linuxvm")).rejects.toThrow(failure instanceof Error ? failure.message : failure.stderr);
    expect(calls).toEqual(["sh"]);
  }
});

test("Files keeps remote POSIX directory listings on sh", async () => {
  const calls: string[] = [];
  const list = loadDirectory(async (command: string) => {
    calls.push(command);
    return { code: 0, stdout: "d\0folder\0f\0file.txt\0", stderr: "" };
  }, "windows");
  expect(await list("/folder", "linuxvm")).toEqual([{ name: "folder", dir: true }, { name: "file.txt", dir: false }]);
  expect(calls).toEqual(["sh"]);
});

test("Files lists literal folder names, not shell expressions", async () => {
  const root = await mkdtemp(join(process.platform === "linux" ? "/var/tmp" : tmpdir(), "herdr-files-"));
  try {
    for (const name of ["Test Folder (ACME)", "O'Brien $folder; (ACME)", "O’Brien ‘quoted’ ‚low‛"]) {
      const folder = join(root, name);
      await mkdir(join(folder, "child"), { recursive: true });
      await writeFile(join(folder, "hello.txt"), "hello");
      const entries = await directory(folder, null);
      expect(entries.sort((a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name))).toEqual([
        { name: "child", dir: true }, { name: "hello.txt", dir: false },
      ]);
    }
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("Files preserves Unicode names when listing and expanding folders", async () => {
  const root = await mkdtemp(join(tmpdir(), "herdr-files-unicode-"));
  try {
    const folder = "中文目录 O'Brien (测试)", file = "项目说明.txt", child = "子文件.txt";
    await mkdir(join(root, folder));
    await writeFile(join(root, file), "hello");
    await writeFile(join(root, folder, child), "hello");
    const entries = await directory(root, null);
    expect(entries).toHaveLength(2);
    expect(entries).toContainEqual({ name: folder, dir: true });
    expect(entries).toContainEqual({ name: file, dir: false });
    expect(await directory(join(root, folder), null)).toEqual([{ name: child, dir: false }]);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("Files follows directory links one level at a time", async () => {
  const root = await mkdtemp(join(tmpdir(), "herdr-files-links-"));
  try {
    const target = join(root, "versions");
    await mkdir(target);
    for (let minor = 1; minor <= 9; minor++) {
      await mkdir(join(target, `0.${minor}.0`));
    }
    await writeFile(join(target, "0.9.0", "STORY.md"), "story preview");
    await mkdir(join(root, ".hidden"));
    await writeFile(join(root, "ordinary.txt"), "ordinary");
    await symlink("versions", join(root, ".kb"), "dir");
    if (process.platform === "win32") await symlink(target, join(root, "junction"), "junction");
    await symlink(join(root, "ordinary.txt"), join(root, "file-link"), "file");
    await symlink(join(root, "missing"), join(root, "dangling"), "dir");
    // A cycle must be listed without recursively walking it.
    await symlink(target, join(target, "loop"), "dir");

    const entries = await directory(root, null);
    expect(entries).toHaveLength(process.platform === "win32" ? 7 : 6);
    if (process.platform === "win32") expect(entries).toContainEqual({ name: "junction", dir: true });
    expect(entries).toContainEqual({ name: ".kb", dir: true });
    expect(entries).toContainEqual({ name: "versions", dir: true });
    expect(entries).toContainEqual({ name: ".hidden", dir: true });
    expect(entries).toContainEqual({ name: "ordinary.txt", dir: false });
    expect(entries).toContainEqual({ name: "file-link", dir: false });
    expect(entries).toContainEqual({ name: "dangling", dir: false });
    const versions = await directory(join(root, ".kb"), null);
    expect(versions).toHaveLength(10);
    for (let minor = 1; minor <= 9; minor++) {
      expect(versions).toContainEqual({ name: `0.${minor}.0`, dir: true });
    }
    expect(versions).toContainEqual({ name: "loop", dir: true });
    expect(await directory(join(root, ".kb", "0.9.0"), null)).toEqual([{ name: "STORY.md", dir: false }]);
    expect(await readFile(join(root, ".kb", "0.9.0", "STORY.md"), "utf8")).toBe("story preview");
  } finally {
    await rm(root, { recursive: true, force: true });
  }
});

test("Files uses guest shell only for WSL or remote folders on Windows", async () => {
  for (const [platform, wsl, on, command] of [
    ["windows", null, null, "powershell"],
    ["windows", "Ubuntu", null, "sh"],
    ["windows", null, "remote", "sh"],
    ["linux", null, null, "sh"],
    ["macos", null, null, "sh"],
  ]) {
    const calls: [string, string[], unknown][] = [];
    const list = loadDirectory(
      async (name: string, args: string[], options: unknown) => {
        calls.push([name, args, options]);
        return { code: 0, stdout: name === "sh" ? "f\0note.txt\0" : '[{"name":"note.txt","dir":false}]', stderr: "" };
      }, platform as string, { wsl },
    );
    const path = "/home/O'Brien [literal]/中文";
    expect(await list(path, on)).toEqual([{ name: "note.txt", dir: false }]);
    expect(calls[0][0]).toBe(command);
    if (command === "sh") {
      expect(calls[0][1].at(-1)).toBe(path);
      expect(calls[0][2]).toEqual({ on });
    }
  }
});

test("Files continues refreshing after an expanded folder is deleted", async () => {
  const root = await mkdtemp(join(tmpdir(), "herdr-files-refresh-"));
  try {
    const parent = join(root, "project"), removed = join(parent, "test"), kept = join(parent, "tests");
    await mkdir(join(removed, "nested"), { recursive: true });
    await mkdir(kept);
    const panel = await filesPanel(root);
    await panel.expand("project");
    await panel.expand("project/test");
    await panel.expand("project/test/nested");
    await panel.expand("project/tests");

    await rm(removed, { recursive: true });
    await writeFile(join(kept, "new.txt"), "hello");
    await panel.refresh();
    expect(panel.children("project")).toEqual(["tests"]);
    expect(panel.children("project/tests")).toEqual(["new.txt"]);
    expect(panel.error()).toBeNull();

    await mkdir(removed);
    await writeFile(join(removed, "recreated.txt"), "hello");
    await panel.refresh();
    expect(panel.children("project")).toEqual(["test", "tests"]);
    expect(panel.children("project/test")).toBeUndefined();
    expect(panel.children("project/test/nested")).toBeUndefined();
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}, 15_000);

test("Files recovers when an expanded folder disappears after its parent is listed", async () => {
  const root = await mkdtemp(join(tmpdir(), "herdr-files-race-"));
  const removed = join(root, "removed"), kept = join(root, "kept");
  try {
    await mkdir(removed);
    await mkdir(kept);
    let removeAfterListing = false;
    const panel = await filesPanel(root, async (command, args) => {
      const result = await runCommand(command, args);
      if (removeAfterListing) {
        removeAfterListing = false;
        await rm(removed, { recursive: true });
      }
      return result;
    });
    await panel.expand("removed");
    await panel.expand("kept");

    await writeFile(join(kept, "new.txt"), "hello");
    removeAfterListing = true;
    await panel.refresh();
    expect(panel.children()).toEqual(["kept"]);
    expect(panel.children("kept")).toEqual(["new.txt"]);
    expect(panel.error()).toBeNull();

    await rm(root, { recursive: true });
    await panel.refresh();
    expect(panel.error()).toContain(platform === "windows" ? "PathNotFound" : "Cannot list this folder");
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}, 15_000);

test("Files polls past a deleted expanded folder when its parent listing is capped", async () => {
  const root = await mkdtemp(join(tmpdir(), "herdr-files-poll-"));
  try {
    const parent = join(root, "project"), removed = join(parent, "test"), kept = join(root, "tests");
    await mkdir(removed, { recursive: true });
    await mkdir(kept);
    await writeFile(join(removed, "old.txt"), "old");
    const panel = await filesPanel(root);
    await panel.expand("project");
    await panel.expand("project/test");
    await panel.expand("tests");
    expect(panel.children("project/test")).toEqual(["old.txt"]);

    await rm(removed, { recursive: true });
    for (let i = 0; i <= 500; i++) await writeFile(join(parent, `file-${i}.txt`), "");
    await writeFile(join(kept, "new.txt"), "new");

    await panel.advanceClock(9500);
    expect(panel.children("project")).toEqual(["test"]);

    await panel.advanceClock(500);
    expect(panel.children("project")).toHaveLength(500);
    expect(panel.children("project")).not.toContain("test");
    expect(panel.children("project/test")).toBeUndefined();
    expect(panel.children("tests")).toEqual(["new.txt"]);
    expect(panel.error()).toBeNull();
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}, 15_000);

test.skipIf(process.platform === "win32")("Files preserves a surviving expanded folder outside a capped POSIX listing", async () => {
  const root = await mkdtemp(join(tmpdir(), "herdr-files-capped-"));
  try {
    const hidden = join(root, ".test");
    await mkdir(hidden);
    const panel = await filesPanel(root);
    await panel.expand(".test");
    for (let i = 0; i <= 500; i++) await writeFile(join(root, `file-${i}.txt`), "");
    await writeFile(join(hidden, "new.txt"), "new");

    await panel.refresh();
    expect(panel.children()).not.toContain(".test");
    expect(panel.children(".test")).toEqual(["new.txt"]);
    expect(panel.error()).toBeNull();
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}, 15_000);

test.skipIf(process.platform === "win32" || process.getuid?.() === 0)("Files reports an unreadable expanded POSIX folder and recovers when permission returns", async () => {
  const root = await mkdtemp(join(tmpdir(), "herdr-files-denied-"));
  const folder = join(root, "denied");
  try {
    await mkdir(folder);
    const panel = await filesPanel(root);
    await panel.expand("denied");
    await writeFile(join(folder, "new.txt"), "new");

    await chmod(folder, 0o000);
    await panel.refresh();
    expect(panel.error()).toContain("Cannot list this folder");

    await chmod(folder, 0o700);
    await panel.refresh();
    expect(panel.children("denied")).toEqual(["new.txt"]);
    expect(panel.error()).toBeNull();
  } finally {
    await chmod(folder, 0o700).catch(() => {});
    await rm(root, { recursive: true, force: true });
  }
}, 15_000);
