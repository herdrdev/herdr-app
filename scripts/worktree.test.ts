import { test, expect } from "bun:test";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const source = (await readFile(new URL("../defaults/mods/worktree/main.js", import.meta.url), "utf8"))
  .replace(/^import .*;\n/gm, "").replace("export default class Worktree", "class Worktree");

// Execute conditional builders and retain text, without native GPUI layout.
function element() {
  const node = { id: "", children: [] as any[] };
  const el: any = new Proxy(node, { get: (_, method) => {
    if (method === "node") return node;
    return (...args: any[]) => {
      if (method === "id") node.id = args[0];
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
function rowsOf(node: any): any[] {
  return node?.id?.match(/^wt-\d+$/) ? [node] : (node?.children ?? []).flatMap(rowsOf);
}

function harness(focusedMachine: string | null = null, raw: string | null = null, overrides: Record<string, unknown> = {}) {
  let spaceList: any[] = [];
  let paneList: any[] = [];
  const reads = { spaces: 0, panes: 0 };
  const writes: unknown[] = [];
  const destinations: (string | null)[] = [];
  const executions: any[] = [];
  const store = new Map<string, any>();
  const globals = {
    shared: (key: string) => structuredClone(store.get(key)), setShared: (key: string, value: any) => store.set(key, structuredClone(value)),
    View: class {}, div: element, v_flex: element, h_flex: element,
    Input: { new: element }, Scrollbar: { vertical: element }, theme: () => ({}),
    appHome: () => "/app", readTextFile: async () => raw,
    spaces: () => { reads.spaces++; return structuredClone(spaceList); },
    panes: () => { reads.panes++; return structuredClone(paneList); },
    props: () => ({ overlay: "overlay" }), closeOverlay: () => {},
    run: (command: string, args: any) => {
      writes.push([command, args]);
      if (command === "space.new") destinations.push(args.machine === "" ? null : args.machine ?? focusedMachine);
    },
    exec: async (command: string, args: string[], options: any) => {
      executions.push({ command, args, ...options });
      return { code: 0, stdout: "", stderr: "" };
    },
    ...overrides,
  };
  const { Worktree, root } = new Function(...Object.keys(globals), `${source}; return { Worktree, root };`)(...Object.values(globals));
  const worktree = new Worktree();
  Object.assign(worktree, { opening: true, text: "", at: 0, repo: { name: "repo" }, userHome: "/home/user", root: "/home/user/.herdr/worktrees" });
  return { worktree, root, reads, writes, destinations, executions, snapshot: (spaces: unknown[], panes: unknown[]) => { spaceList = spaces; paneList = panes; } };
}

test("open render reads spaces and panes once and refreshes both on the next render", () => {
  const { worktree, reads, snapshot } = harness();
  worktree.list = Array.from({ length: 80 }, (_, i) => ({ path: `/repo/wt-${i}`, branch: `branch-${i}`, at: 0 }));
  const spaces = worktree.list.map((c: any, i: number) => ({ id: `s${i}`, tabs: [{ id: `tab${i}` }] }));
  const panes = worktree.list.map((c: any, i: number) => ({ tab: `tab${i}`, cwd: `${c.path}/src` }));
  snapshot(spaces, panes);
  const first = rowsOf(worktree.render({}).node);
  expect(reads).toEqual({ spaces: 1, panes: 1 });
  expect(first).toHaveLength(80);
  for (let i = 0; i < first.length; i++) {
    expect(textOf(first[i])).toContain(`branch-${i}`);
    expect(textOf(first[i])).toContain(" open ");
  }
  snapshot(spaces.slice(0, -1), panes.map((p: any, i: number) => i === 0 ? { ...p, cwd: "/elsewhere" } : p));
  const second = rowsOf(worktree.render({}).node);
  expect(reads).toEqual({ spaces: 2, panes: 2 });
  expect(textOf(second[0])).not.toContain(" open ");
  expect(textOf(second[79])).not.toContain(" open ");
  expect(textOf(second[1])).toContain(" open ");
});

test("open clicks read fresh snapshots once and select an existing space or create one", () => {
  const { worktree, reads, writes, snapshot } = harness();
  const checkout = { path: "/repo/worktree", branch: "branch", at: 0 };
  worktree.list = [checkout];
  snapshot([], []);
  worktree.render({});
  snapshot([{ id: "existing", tabs: [{ id: "tab" }] }], [{ tab: "tab", cwd: checkout.path }]);
  worktree.open(checkout);
  expect(reads).toEqual({ spaces: 2, panes: 2 });
  expect(writes).toEqual([["space.select", { id: "existing" }]]);
  snapshot([], []);
  worktree.open(checkout);
  expect(reads).toEqual({ spaces: 3, panes: 3 });
  expect(writes[1]).toEqual(["space.new", { folder: checkout.path, machine: "" }]);
  worktree.open(undefined);
  expect(reads).toEqual({ spaces: 3, panes: 3 });
});

for (const on of [undefined, null, "server"]) {
  for (const focused of [null, "server"]) {
    test(`create and open stay on ${on ?? "local"} while ${focused ?? "local"} is focused`, async () => {
      const { worktree, destinations, executions } = harness(focused);
      Object.assign(worktree, {
        on, text: "feature", repo: { name: "repo", main: "/repo", top: "/repo" }, list: [],
      });
      expect(await worktree.create()).toBe("");
      expect(executions).toHaveLength(2);
      expect(executions.every(e => (e.on ?? null) === (on ?? null))).toBe(true);
      expect(executions[1].args).toEqual(["worktree", "add", "/home/user/.herdr/worktrees/repo/feature", "feature"]);
      worktree.open({ path: "/repo/existing" });
      expect(destinations).toEqual([on ?? null, on ?? null]);
    });
  }
}

for (const [branch, folder] of [
  ["음악수행", "음악수행"], ["쪼지학", "쪼지학"],
  ["हिन्दी", "हिन्दी"], ["हिंदी", "हिंदी"],
  ["का", "का"], ["कि", "कि"],
  ["বাংলা", "বাংলা"],
  ["feature/हिन्दी", "feature-हिन्दी"],
  ["feature/음악수행-１２٣", "feature-음악수행-１２٣"],
  ["음악수행".normalize("NFD"), "음악수행"],
  ["feature/ASCII_1.2--fix", "feature-ASCII_1.2--fix"],
]) {
  test(`branch ${branch} uses folder ${folder}`, async () => {
    const { worktree, executions, writes } = harness();
    Object.assign(worktree, { text: branch, repo: { name: "repo", main: "/repo", top: "/repo" } });
    expect(await worktree.create()).toBe("");
    const path = `/home/user/.herdr/worktrees/repo/${folder}`;
    expect(executions[1].args).toEqual(["worktree", "add", path, branch]);
    expect(writes[0][1].folder).toBe(path);
  });
}

test("symbol-only branches get stable distinct non-empty folders", async () => {
  const folders: string[] = [];
  for (const branch of ["🎵", "🎶", "🎵"]) {
    const { worktree, executions } = harness();
    Object.assign(worktree, { text: branch, repo: { name: "repo", main: "/repo", top: "/repo" } });
    expect(await worktree.create()).toBe("");
    const path = executions[1].args[2];
    expect(path).toMatch(/\/repo\/branch-[0-9a-f]{8}$/);
    folders.push(path);
  }
  expect(folders[0]).toBe(folders[2]);
  expect(folders[0]).not.toBe(folders[1]);
});

test("space matching keeps deepest checkout, machine, live-folder and fallback rules", () => {
  const { worktree, reads, writes, snapshot } = harness();
  const paths = ["C:/repo", "C:/repo/nested", "C:/repo/fallback", "C:/repo-other"];
  worktree.list = paths.map(path => ({ path }));
  snapshot([
    { id: "remote", machine: "server", folder: paths[0] },
    { id: "nested", folder: paths[0], tabs: [{ id: "tab" }] },
    { id: "fallback", folder: paths[2] },
    { id: "other", folder: paths[3] },
  ], [
    { tab: "tab" },
    { tab: "tab", cwd: "C:\\repo\\nested\\src" },
    { tab: "tab", cwd: paths[0] },
  ]);
  for (const checkout of worktree.list) worktree.open(checkout);
  expect(writes).toEqual([
    ["space.new", { folder: paths[0], machine: "" }],
    ["space.select", { id: "nested" }],
    ["space.select", { id: "fallback" }],
    ["space.select", { id: "other" }],
  ]);
  worktree.on = "server";
  worktree.open(worktree.list[0]);
  expect(writes[4]).toEqual(["space.select", { id: "remote" }]);
  expect(reads).toEqual({ spaces: 5, panes: 5 });
});

test("a bare repo hidden beside its worktrees is named after its project", async () => {
  const replies: Record<string, string> = {
    "--show-toplevel": "/home/user/project/topic",
    "--git-common-dir": "/home/user/project/.bare",
  };
  const exec = async (_command: string, args: string[]) => ({ code: 0, stdout: replies[args.at(-1)!] + "\n", stderr: "" });
  const globals = { View: class {}, div: element, v_flex: element, h_flex: element, Input: { new: element }, Scrollbar: { vertical: element }, theme: () => ({}), exec };
  const repoOf = new Function(...Object.keys(globals), `${source}; return repoOf;`)(...Object.values(globals));
  expect(await repoOf("/home/user/project/topic", null)).toEqual({ common: "/home/user/project/.bare",
    top: "/home/user/project/topic", main: "/home/user/project/.bare", name: "project", linked: true,
  });
});

test("configured roots drive both the checkout and its space, expanding the target home", async () => {
  for (const [directory, userHome, on, expected] of [
    [undefined, "/home/user", null, "/home/user/.herdr/worktrees"],
    ["~/Developer/worktrees", "/home/remote", "server", "/home/remote/Developer/worktrees"],
    ["/srv/worktrees/", "/home/remote", "server", "/srv/worktrees"],
    ["C:\\Developer\\Work Trees\\", "C:\\Users\\user", null, "C:/Developer/Work Trees"],
    ["~\\Developer\\worktrees", "C:\\Users\\user", "server", "C:/Users/user/Developer/worktrees"],
    ["~", "/home/user", null, "/home/user"],
    ["/", "/home/user", null, ""],
  ] as const) {
    const { worktree, root, executions, writes } = harness(null, JSON.stringify({ worktrees: { directory } }));
    Object.assign(worktree, { opening: false, on, userHome, text: "feature/new", repo: { name: "repo", main: "/repo", top: "/repo" }, root: await root(userHome) });
    const folder = `${expected}/repo/feature-new`;
    expect(await worktree.create()).toBe("");
    expect(executions[1].args).toEqual(["worktree", "add", folder, "feature/new"]);
    expect(executions[1].on).toBe(on);
    expect(writes).toEqual([["space.new", { folder, machine: on ?? "", tab: undefined, argv: undefined }]]);
    expect(textOf(worktree.render({}).node)).toContain(`${expected.replace(userHome.replace(/\\/g, "/"), "~")}/repo/`);
  }
});

test("missing settings keep the old location, while invalid directories cannot create elsewhere", async () => {
  expect(await harness().root("/home/user")).toBe("/home/user/.herdr/worktrees");
  for (const directory of ["", "   ", 42, {}, "relative/worktrees", "C:relative"]) {
    const { root } = harness(null, JSON.stringify({ worktrees: { directory } }));
    await expect(root("/home/user")).rejects.toThrow("worktrees.directory");
  }
  await expect(harness(null, "{").root("/home/user")).rejects.toThrow();
});

function execute(command: string, args: string[], { cwd }: { cwd: string }) {
  const result = Bun.spawnSync([command, ...args], { cwd, stdout: "pipe", stderr: "pipe" });
  return { code: result.exitCode, stdout: result.stdout.toString(), stderr: result.stderr.toString() };
}

function fixtureGit(cwd: string, ...args: string[]) {
  const result = execute("git", args, { cwd });
  if (result.code !== 0) throw new Error(result.stderr);
  return result.stdout.trim();
}

async function withLinkedCheckout(runTest: (main: string, linked: string) => Promise<void>) {
  const folder = await mkdtemp(join(process.platform === "linux" ? "/var/tmp" : tmpdir(), "herdr-worktree-"));
  try {
    const root = await realpath(folder);
    const main = join(root, "main"), linked = join(root, "linked with spaces");
    fixtureGit(root, "init", "--initial-branch=main", main);
    fixtureGit(main, "-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "--no-gpg-sign", "--allow-empty", "-m", "fixture");
    fixtureGit(main, "worktree", "add", "-b", "linked", linked);
    await runTest(main, linked);
  } finally {
    await rm(folder, { recursive: true, force: true });
  }
}

function removeDialog(folder: string, { branch, exec = execute, terminals = () => [], sleep = async () => {} }: {
  branch?: string; exec?: typeof execute; terminals?: () => { address: string; state: string }[]; sleep?: () => Promise<void>;
} = {}) {
  const closedSpaces: { id: string; checkoutPresent: boolean }[] = [];
  const closedOverlays: string[] = [];
  const { worktree, snapshot } = harness(null, null, {
    home: () => folder,
    props: () => ({ space: "target", action: "remove", overlay: "dialog", branch }),
    InputState: { new: () => ({ on() {}, focus() {} }) },
    run: (command: string, args: { id: string }) => {
      if (command === "space.close") closedSpaces.push({ id: args.id, checkoutPresent: existsSync(folder) });
    },
    closeOverlay: (id: string) => closedOverlays.push(id),
    terminals,
    exec,
  });
  snapshot([{ id: "target", name: "Worktree", folder, tabs: [{ id: "tab" }] }], [{ tab: "tab", terminal: "t1", cwd: folder }]);
  let pending = Promise.resolve();
  const cx = {
    notify() {},
    sleep,
    focus_handle: () => ({ focus() {} }),
    spawn: (task: (context: { notify(): void }) => Promise<void>) => { pending = task(cx); },
  };
  worktree.init({}, cx);
  return {
    worktree, closedSpaces, closedOverlays, ready: pending,
    enter: async () => { worktree.key({ key: "enter" }, cx); await pending; },
  };
}

test("remove leaves the main checkout and its space alone on Enter and with a branch prop", async () => {
  await withLinkedCheckout(async (main) => {
    for (const branch of [undefined, "main"]) {
      const dialog = removeDialog(main, { branch });
      await dialog.ready;
      if (!branch) await dialog.enter();
      expect(dialog.closedSpaces).toEqual([]);
      expect(dialog.closedOverlays).toEqual([]);
      expect(textOf(dialog.worktree.render({}).node)).toContain("This is the repository's main checkout");
      expect(dialog.worktree.error).toBe("");
      expect(existsSync(main)).toBe(true);
    }
  });
});

test("remove shows a locked checkout's reason and keeps the space open", async () => {
  await withLinkedCheckout(async (main, linked) => {
    fixtureGit(main, "worktree", "lock", "--reason", "Réservé for another machine\nLeave this checkout in place", linked);
    const dialog = removeDialog(linked);
    await dialog.ready;
    await dialog.enter();
    const message = textOf(dialog.worktree.render({}).node);
    expect(message).toContain("This worktree is locked:");
    expect(message).toContain("Réservé for another machine");
    expect(message).toContain("Leave this checkout in place");
    expect(dialog.closedSpaces).toEqual([]);
    expect(dialog.closedOverlays).toEqual([]);
    expect(existsSync(linked)).toBe(true);
  });
});

test("remove lets Git resolve the checkout when its listed path is spelled differently", async () => {
  await withLinkedCheckout(async (_main, linked) => {
    const top = fixtureGit(linked, "rev-parse", "--show-toplevel");
    const record = `worktree ${top}`;
    const differentlySpelled = record.replace(/linked with spaces$/, "LINKED WITH SPACES");
    expect(differentlySpelled).not.toBe(record);
    const dialog = removeDialog(linked, {
      exec: async (command, args, options) => {
        const result = await execute(command, args, options);
        if (args.includes("worktree") && args.includes("list") && args.includes("--porcelain")) {
          const records = result.stdout.split(/\r?\n/);
          expect(records).toContain(record);
          result.stdout = records.map(line => line === record ? differentlySpelled : line).join("\n");
        }
        return result;
      },
    });
    await dialog.ready;
    await dialog.enter();
    expect(dialog.worktree.error).toBe("");
    expect(dialog.closedSpaces).toEqual([{ id: "target", checkoutPresent: true }]);
    expect(existsSync(linked)).toBe(false);
  });
});

test("remove reports a late Git refusal after closing the space", async () => {
  await withLinkedCheckout(async (main, linked) => {
    const dialog = removeDialog(linked, {
      exec: (command, args, options) => {
        if (args[0] === "worktree" && args[1] === "remove") {
          fixtureGit(main, "worktree", "lock", "--reason", "locked just before removal", linked);
        }
        return execute(command, args, options);
      },
    });
    await dialog.ready;
    await dialog.enter();
    expect(dialog.worktree.error).toContain("locked just before removal");
    expect(dialog.closedSpaces).toEqual([{ id: "target", checkoutPresent: true }]);
    expect(dialog.closedOverlays).toEqual([]);
    expect(existsSync(linked)).toBe(true);
  });
});

test("remove warns about new changes and waits for the space's terminal before running Git", async () => {
  await withLinkedCheckout(async (main, linked) => {
    let state = "live";
    const dialog = removeDialog(linked, {
      terminals: () => [{ address: "t1", state }, { address: "t2", state: "live" }],
      sleep: async () => {
        expect(dialog.closedSpaces).toEqual([{ id: "target", checkoutPresent: true }]);
        expect(existsSync(linked)).toBe(true);
        state = "finished";
      },
      exec: (command, args, options) => {
        if (args[0] === "worktree" && args[1] === "remove") expect(state).toBe("finished");
        return execute(command, args, options);
      },
    });
    await dialog.ready;
    await writeFile(join(linked, "untracked.txt"), "uncommitted");
    await dialog.enter();
    expect(textOf(dialog.worktree.render({}).node)).toContain("It has uncommitted changes");
    expect(dialog.closedSpaces).toEqual([]);
    expect(existsSync(join(linked, "untracked.txt"))).toBe(true);

    await dialog.enter();
    expect(dialog.closedSpaces).toEqual([{ id: "target", checkoutPresent: true }]);
    expect(dialog.closedOverlays).toEqual(["dialog"]);
    expect(existsSync(linked)).toBe(false);
    expect(fixtureGit(main, "branch", "--list", "linked")).toBe("linked");
  });
});

// A repo as git would answer for it. `remotes` maps a remote to the branches it
// has, or to "down" when it can't be reached; `cached` lists tracking refs.
function branches({ local = [] as string[], remotes = {} as Record<string, string[] | "down" | "hangs">, cached = [] as string[], on = null as string | null, text = "", failAdd = "" } = {}) {
  const notes: any[] = [];
  const calls: any[] = [];
  const exec = async (_command: string, args: string[], options: any) => {
    calls.push({ args, ...options });
    const done = (code: number, stdout = "", stderr = "") => ({ code, stdout, stderr });
    const rest = args[0] === "-c" ? args.slice(2) : args;
    if (rest[0] === "show-ref") {
      const ref = rest.at(-1)!;
      return done(local.some((b) => ref === `refs/heads/${b}`) || cached.some((b) => ref === `refs/remotes/${b}`) ? 0 : 1);
    }
    if (rest[0] === "remote") return done(0, Object.keys(remotes).join("\n"));
    if (rest[0] === "ls-remote") {
      const [remote, ref] = rest.slice(-2);
      const has = remotes[remote];
      if (has === "hangs") throw new Error("git took longer than 20 s and was stopped");
      if (has === "down") return done(128, "", "fatal: unable to access the remote");
      return has.some((b) => ref === `refs/heads/${b}`) ? done(0, `abc123\t${ref}\n`) : done(2);
    }
    if (rest[0] === "worktree" && failAdd) return done(128, "", failAdd);
    return done(0);
  };
  const h = harness(null, null, { exec, notify: (n: any) => notes.push(n) });
  Object.assign(h.worktree, { on, text, repo: { name: "repo", main: "/repo", top: "/repo" } });
  const added = () => calls.find((c) => c.args[0] === "worktree")?.args;
  return { ...h, notes, calls, added, exec };
}
const at = (folder: string) => `/home/user/.herdr/worktrees/repo/${folder}`;
const tracked = (branch: string, remote = "origin", folder = branch.replaceAll("/", "-")) =>
  ["worktree", "add", "--track", "-b", branch, at(folder), `refs/remotes/${remote}/${branch}`];

test("a local branch is checked out as it is, without asking a remote", async () => {
  const h = branches({ text: "x", local: ["x"], remotes: { origin: ["x"] } });
  expect(await h.worktree.create()).toBe("");
  expect(h.added()).toEqual(["worktree", "add", at("x"), "x"]);
  expect(h.calls.some((c) => c.args.includes("ls-remote"))).toBe(false);
  expect(h.notes).toEqual([]);
});

for (const text of ["origin/feat/login", "feat/login"]) {
  test(`${text} is fetched into a tracking feat/login`, async () => {
    const h = branches({ text, remotes: { origin: ["feat/login"] } });
    expect(await h.worktree.create()).toBe("");
    expect(h.added()).toEqual(tracked("feat/login"));
    expect(h.calls.map((c) => c.args.slice(2)).find((a) => a[0] === "fetch")).toEqual(["fetch", "--no-tags", "origin", "+refs/heads/feat/login:refs/remotes/origin/feat/login"]);
    expect(h.writes[0][1].folder).toBe(at("feat-login"));
    expect(h.notes).toEqual([]);
  });
}

test("a remote name keeps an existing local branch and says so", async () => {
  const h = branches({ text: "origin/feat/login", local: ["feat/login"], remotes: { origin: ["feat/login"] } });
  expect(await h.worktree.create()).toBe("");
  expect(h.added()).toEqual(["worktree", "add", at("feat-login"), "feat/login"]);
  expect(h.calls.some((c) => c.args.includes("fetch"))).toBe(false);
  expect(h.notes[0].title).toBe("Used the local branch feat/login");
});

test("a stray local origin/x wins over the remote and is named as local", async () => {
  const h = branches({ text: "origin/x", local: ["origin/x"], remotes: { origin: ["x"] } });
  expect(await h.worktree.create()).toBe("");
  expect(h.added()).toEqual(["worktree", "add", at("origin-x"), "origin/x"]);
  expect(h.notes[0].body).toContain("local branch with that name");
});

test("a remote name may hold slashes", async () => {
  const h = branches({ text: "team/fork/x", remotes: { team: [], "team/fork": ["x"] } });
  expect(await h.worktree.create()).toBe("");
  expect(h.added()).toEqual(tracked("x", "team/fork"));
});

test("origin is preferred, one other remote is used, several need naming", async () => {
  const both = branches({ text: "x", remotes: { upstream: ["x"], origin: ["x"] } });
  expect(await both.worktree.create()).toBe("");
  expect(both.added()).toEqual(tracked("x"));

  const one = branches({ text: "x", remotes: { origin: [], upstream: ["x"] } });
  expect(await one.worktree.create()).toBe("");
  expect(one.added()).toEqual(tracked("x", "upstream"));

  const two = branches({ text: "x", remotes: { origin: [], upstream: ["x"], fork: ["x"] } });
  expect(await two.worktree.create()).toBe("Type upstream/x or fork/x to choose a remote.");
  expect(two.added()).toBeUndefined();
});

test("an unknown name starts from HEAD; a name missing on its remote creates nothing", async () => {
  const fresh = branches({ text: "feat/xyz", remotes: { origin: [] } });
  expect(await fresh.worktree.create()).toBe("");
  expect(fresh.added()).toEqual(["worktree", "add", "-b", "feat/xyz", at("feat-xyz"), "HEAD"]);

  const typo = branches({ text: "origin/typo", remotes: { origin: ["x"] }, cached: ["origin/typo"] });
  expect(await typo.worktree.create()).toBe("typo was not found on origin.");
  expect(typo.added()).toBeUndefined();
  expect(typo.writes).toEqual([]);
});

test("a repository without remotes behaves as before", async () => {
  const h = branches({ text: "origin/x" });
  expect(await h.worktree.create()).toBe("");
  expect(h.added()).toEqual(["worktree", "add", "-b", "origin/x", at("origin-x"), "HEAD"]);
});

test("every git call runs on the space's machine and cannot prompt", async () => {
  const h = branches({ text: "x", on: "server", remotes: { origin: ["x"] } });
  expect(await h.worktree.create()).toBe("");
  expect(h.calls.every((c) => c.on === "server")).toBe(true);
  for (const c of h.calls.filter((c) => c.args.includes("ls-remote") || c.args.includes("fetch"))) {
    expect(c.args.slice(0, 2)).toEqual(["-c", "credential.interactive=false"]);
    expect(c.timeout).toBeGreaterThan(0);
  }
});

for (const state of ["down", "hangs"] as const) {
  for (const text of ["x", "origin/x"]) {
    test(`a remote that ${state === "down" ? "fails" : "hangs"} uses the cached ${text} with a warning`, async () => {
      const h = branches({ text, remotes: { origin: state }, cached: ["origin/x"] });
      expect(await h.worktree.create()).toBe("");
      expect(h.added()).toEqual(tracked("x"));
      expect(h.notes[0]).toMatchObject({ level: "warning", title: "origin/x may be out of date" });
    });
  }

  test(`a remote that ${state === "down" ? "fails" : "hangs"} shows why for an uncached remote name, every time`, async () => {
    const h = branches({ text: "origin/x", remotes: { origin: state } });
    for (let i = 0; i < 2; i++) expect(await h.worktree.create()).toStartWith("Couldn't fetch from origin:");
    expect(h.added()).toBeUndefined();
  });
}

test("an uncached short name needs Enter again while its remote can't be asked", async () => {
  const h = branches({ text: "x", remotes: { origin: "down" } });
  expect(await h.worktree.create()).toStartWith("Enter again creates x as a new branch from here.");
  expect(h.added()).toBeUndefined();
  expect(await h.worktree.create()).toBe("");
  expect(h.added()).toEqual(["worktree", "add", "-b", "x", at("x"), "HEAD"]);
});

test("editing the name asks again", async () => {
  const h = branches({ remotes: { origin: "down" } });
  let change: any;
  const input = { value: () => "x", on: (event: string, fn: any) => { if (event === "change") change = fn; } };
  const quiet = { on: () => {}, focus: () => {} };
  const { Worktree } = new Function("View", "InputState", "props", "spaces", "home", `${source}; return { Worktree };`)(
    class {}, { new: () => Object.assign(input, { focus: () => {} }) }, () => ({ action: "new" }), () => [], () => "/home/user");
  const view = new Worktree();
  view.init({}, { focus_handle: () => quiet, spawn: () => {}, notify: () => {} });
  view.unsure = "x";
  change(null, { notify: () => {} });
  expect(view.unsure).toBe("");
  h.worktree.unsure = "other";
  Object.assign(h.worktree, { text: "x" });
  expect(await h.worktree.create()).toStartWith("Enter again");
});

test("an unreachable origin is not skipped for another remote", async () => {
  const h = branches({ text: "x", remotes: { origin: "down", upstream: ["x"] } });
  expect(await h.worktree.create()).toContain("Type upstream/x to choose a remote.");
  expect(h.added()).toBeUndefined();
});

test("another remote being down does not hide a branch on origin", async () => {
  const h = branches({ text: "x", remotes: { origin: ["x"], upstream: "down" } });
  expect(await h.worktree.create()).toBe("");
  expect(h.added()).toEqual(tracked("x"));
});

test("a failed git worktree add posts no notice and opens no space", async () => {
  const h = branches({ text: "origin/x", local: ["x"], remotes: { origin: ["x"] }, failAdd: "fatal: 'x' is already checked out" });
  expect(await h.worktree.create()).toBe("fatal: 'x' is already checked out");
  expect(h.notes).toEqual([]);
  expect(h.writes).toEqual([]);
});

for (const [name, remotes, error] of [
  ["a remote branch", { origin: ["x"] }, ""],
  ["a missing one", { origin: [] }, "x was not found on origin."],
] as const) {
  test(`a branch given to the dialog follows the same rules: ${name}`, async () => {
    const h = branches({ remotes: remotes as any });
    const closed: string[] = [];
    Object.assign(h.worktree, { text: "origin/x", busy: false });
    h.worktree.close = () => closed.push("closed");
    await h.worktree.work({ notify: () => {}, sleep: async () => {} });
    expect(h.worktree.error).toBe(error);
    expect(closed).toHaveLength(error ? 0 : 1);
  });
}

for (const [name, remotes, error] of [
  ["creates it with the given first tab", { origin: ["feat/login"] }, ""],
  ["stays open to say why not", { origin: [] }, "feat/login was not found on origin."],
] as const) {
  test(`a dialog opened with a remote branch ${name}`, async () => {
    const given = { overlay: "o", action: "new", folder: "/repo", branch: "origin/feat/login", tab: "agent", argv: ["claude"] };
    const git = branches({ remotes: remotes as any });
    const closed: string[] = [];
    const writes: any[] = [];
    const added: string[][] = [];
    const exec = async (_c: string, args: string[]) => {
      if (args[0] === "rev-parse") return { code: 0, stdout: args.includes("--show-toplevel") ? "/repo" : "/repo/.git", stderr: "" };
      if (args[0] === "worktree") added.push(args);
      return git.exec("git", args, {});
    };
    const field = { value: () => given.branch, on: () => {}, focus: () => {} };
    const store = new Map<string, any>();
    const globals = { shared: (k: string) => store.get(k), setShared: (k: string, v: any) => store.set(k, v), View: class {}, InputState: { new: () => field }, props: () => given, spaces: () => [], panes: () => [], home: () => "/home/user",
      appHome: () => "/app", readTextFile: async () => null, exec, notify: () => {}, closeOverlay: (id: string) => closed.push(id), run: (...a: any[]) => writes.push(a) };
    const { Worktree } = new Function(...Object.keys(globals), `${source}; return { Worktree };`)(...Object.values(globals));
    const view = new Worktree();
    let work: Promise<unknown> = Promise.resolve();
    const cx: any = { focus_handle: () => ({ focus: () => {} }), spawn: (fn: any) => { work = fn(cx); }, notify: () => {}, sleep: async () => {}, timer: { after: () => {} } };
    view.init({}, cx);
    await work;
    expect(view.error).toBe(error);
    expect(closed).toEqual(error ? [] : ["o"]);
    expect(added).toEqual(error ? [] : [tracked("feat/login")]);
    expect(writes).toEqual(error ? [] : [["space.new", { folder: at("feat-login"), machine: "", tab: "agent", argv: ["claude"] }]]);
  });
}

for (const [clone, spec, retried] of [
  ["a single-branch clone", "+refs/heads/main:refs/remotes/origin/main", true],
  ["a full clone", "+refs/heads/*:refs/remotes/origin/*", false],
] as const) {
  test(`when git refuses the new tracking branch in ${clone}`, async () => {
    const git = branches({ remotes: { origin: ["x"] } });
    const calls: string[][] = [];
    let followed = false;
    const exec = async (c: string, args: string[], options: any) => {
      calls.push(args);
      if (args[0] === "config") return { code: 0, stdout: spec, stderr: "" };
      if (args[1] === "set-branches") followed = true;
      if (args[0] === "worktree" && !followed) return { code: 255, stdout: "", stderr: "fatal: no tracking" };
      return git.exec(c, args, options);
    };
    const h = harness(null, null, { exec, notify: () => {} });
    Object.assign(h.worktree, { text: "x", repo: { name: "repo", main: "/repo", top: "/repo" } });
    expect(await h.worktree.create()).toBe(retried ? "" : "fatal: no tracking");
    expect(calls.filter((a) => a[0] === "worktree")).toHaveLength(retried ? 2 : 1);
    expect(calls.some((a) => a[1] === "set-branches")).toBe(retried);
  });
}

const creationsSource = (await readFile(new URL("../defaults/mods/sheet-side/creations.js", import.meta.url), "utf8"))
  .replace(/^import .*;\n/gm, "").replace(/^export /gm, "");

// The dialog and the sidebar over one shared store and one clock. `sidebar: false`
// is a layout without it; `finish` ends the pending git worktree add.
function background({ sidebar = true, remotes = { origin: ["feat/x"] } as Record<string, string[]>, local = [] as string[], on = null as string | null, store = new Map<string, any>() } = {}) {
  const git = branches({ remotes, local });
  const notes: any[] = [];
  const runs: any[] = [];
  const adds: any[] = [];
  const closed: string[] = [];
  const spaceList: any[] = [{ id: "s1", active: true, folder: "/repo", machine: on, tabs: [{ id: "t1", active: true }] }];
  let now = 1_000_000;
  const clock = { now: () => now };
  const exec = (command: string, args: string[], options: any) => {
    if (args[0] !== "worktree") return git.exec(command, args, options);
    const done = Promise.withResolvers<any>();
    adds.push({ args, ...options, finish: (code = 0, stderr = "") => done.resolve({ code, stdout: "", stderr }), fail: (why: string) => done.reject(why) });
    return done.promise;
  };
  const globals = {
    View: class {}, Date: clock, exec,
    shared: (k: string) => structuredClone(store.get(k)), setShared: (k: string, v: any) => store.set(k, structuredClone(v)),
    spaces: () => structuredClone(spaceList), notify: (n: any) => notes.push(n), run: (name: string, args: any) => runs.push([name, args]),
    props: () => ({ overlay: "o", tab: "agent", argv: ["claude"] }), closeOverlay: (id: string) => closed.push(id),
  };
  const { Worktree } = new Function(...Object.keys(globals), `${source}; return { Worktree };`)(...Object.values(globals));
  const { Creations } = new Function(...Object.keys(globals), `${creationsSource}; return { Creations };`)(...Object.values(globals));
  const runner = new Creations();
  const work: Promise<unknown>[] = [];
  const tick = () => runner.tick({ spawn: (fn: any) => work.push(fn()) });
  const cx = { notify: () => {}, sleep: async (ms: number) => { now += ms; if (sidebar) tick(); } };
  const dialog = (text: string, common = "/repo/.git") => Object.assign(new Worktree(), { text, on, busy: false, root: "/home/user/.herdr/worktrees", repo: { name: "repo", main: "/repo", top: "/repo", common } });
  return {
    notes, runs, adds, closed, spaceList, runner, tick, cx, dialog, store,
    jobs: () => store.get("worktree.creating") ?? [],
    wait: (ms: number) => { now += ms; },
    settled: () => Promise.all(work),
    submit: async (text: string, common?: string) => { const view = dialog(text, common); await view.work(cx); return view; },
  };
}
const spaceArgs = { folder: at("feat-x"), machine: "", tab: "agent", argv: ["claude"] };

test("the dialog closes while git still runs, and the sidebar shows a row under the repo", async () => {
  const h = background();
  const view = await h.submit("origin/feat/x");
  expect(view.error).toBe("");
  expect(h.closed).toEqual(["o"]);
  expect(h.adds.map((a) => a.args)).toEqual([tracked("feat/x")]);
  expect(h.runs).toEqual([]);
  const repo = JSON.stringify([null, "/repo/.git"]);
  const rows = [{ w: { id: "main" }, g: { repo } }, { w: { id: "kid" }, g: { repo } }, { w: { id: "other" }, g: null }];
  expect(h.runner.among(rows, null).map((o: any) => o.row?.w.id ?? o.job.branch)).toEqual(["main", "kid", "feat/x", "other"]);
  expect(h.runner.among([rows[2]], null).map((o: any) => o.row?.w.id ?? o.job.branch)).toEqual(["other", "feat/x"]);
  expect(h.runner.among(rows, "server")).toHaveLength(3);
});

test("staying put switches to the new space", async () => {
  const h = background();
  await h.submit("feat/x");
  h.adds[0].finish();
  await h.settled();
  expect(h.runs).toEqual([["space.new", spaceArgs]]);
  expect(h.jobs()).toEqual([]);
  expect(h.notes).toEqual([]);
});

for (const [moved, change] of [
  ["space", (list: any[]) => { list[0].active = false; list.push({ id: "s2", active: true, tabs: [] }); }],
  ["tab", (list: any[]) => { list[0].tabs = [{ id: "t1", active: false }, { id: "t2", active: true }]; }],
] as const) {
  test(`having moved to another ${moved}, the new space waits behind a notice that opens it`, async () => {
    const h = background();
    await h.submit("feat/x");
    change(h.spaceList);
    h.adds[0].finish();
    await h.settled();
    expect(h.runs).toEqual([["space.new", { ...spaceArgs, focus: false }]]);
    h.tick();
    expect(h.notes).toEqual([]);
    h.spaceList.push({ id: "new", active: false, folder: at("feat-x").replaceAll("/", "\\"), machine: null, tabs: [] });
    h.tick();
    expect(h.notes).toEqual([{ level: "success", title: "feat/x is ready", body: "Click to open it.", action: { name: "space.select", args: { id: "new" } } }]);
    h.tick();
    expect(h.notes).toHaveLength(1);
  });
}

test("a space on another machine is made there", async () => {
  const h = background({ on: "server" });
  await h.submit("feat/x");
  expect(h.adds[0].on).toBe("server");
  h.adds[0].finish();
  await h.settled();
  expect(h.runs[0][1].machine).toBe("server");
});

for (const [how, end] of [["fails", (a: any) => a.finish(128, "fatal: nope")], ["times out", (a: any) => a.fail("git took longer than 600 s and was stopped")]] as const) {
  test(`when git ${how} the row goes and a notice says why`, async () => {
    const h = background();
    await h.submit("feat/x");
    end(h.adds[0]);
    await h.settled();
    expect(h.jobs()).toEqual([]);
    expect(h.runs).toEqual([]);
    expect(h.notes[0]).toMatchObject({ level: "error", title: "Couldn't create feat/x" });
    expect(h.notes[0].body).toContain(how === "fails" ? "fatal: nope" : "took longer");
  });
}

test("a branch being made isn't started again, by any spelling; another repo's is", async () => {
  const h = background();
  await h.submit("origin/feat/x");
  const again = await h.submit("feat/x");
  expect(again.error).toBe("feat/x is already being created.");
  expect(h.adds).toHaveLength(1);
  expect((await h.submit("feat/x", "/else/.git")).error).toBe("");
  expect(h.adds).toHaveLength(2);
});

test("without a sidebar the dialog makes it itself and stays until git is done", async () => {
  const h = background({ sidebar: false });
  const view = h.dialog("feat/x");
  const done = view.work(h.cx);
  while (!h.adds.length) await Bun.sleep(1);
  expect(view.busy).toBe(true);
  expect(h.closed).toEqual([]);
  expect(h.jobs()).toEqual([]);
  h.adds[0].finish();
  await done;
  expect(h.closed).toEqual(["o"]);
  expect(h.runs).toEqual([["space.new", spaceArgs]]);
});

test("a job whose dialog went away is never run later", async () => {
  const h = background();
  h.store.set("worktree.creating", [{ id: "old", state: "queued", at: 0, branch: "x" }]);
  h.tick();
  expect(h.jobs()).toEqual([]);
  expect(h.adds).toEqual([]);
});

test("after a quit, a leftover row is cleared with a notice and the branch can be tried again", async () => {
  const before = background();
  await before.submit("feat/x");
  const after = background({ store: before.store });
  after.tick();
  expect(after.jobs()).toHaveLength(1); // it may still be someone's
  after.wait(16_000);
  after.tick();
  expect(after.jobs()).toEqual([]);
  expect(after.notes[0]).toMatchObject({ level: "warning", title: "Creating feat/x was interrupted" });
  expect(after.notes[0].body).toContain(at("feat-x"));
  expect(after.adds).toEqual([]);
  expect((await after.submit("feat/x")).error).toBe("");
});

test("a long creation keeps its row", async () => {
  const h = background();
  await h.submit("feat/x");
  for (let i = 0; i < 100; i++) { h.wait(1000); h.tick(); }
  expect(h.jobs()).toHaveLength(1);
  expect(h.notes).toEqual([]);
});
