import { expect, test } from "bun:test";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const source = await readFile(new URL("../defaults/frame/remote-add/main.js", import.meta.url), "utf8");

type HarnessOptions = {
  sshConfig?: string | null;
  homeDir?: string;
  initialRemotes?: any[];
  initialErrors?: any[];
  initialShared?: Record<string, unknown>;
  fromSettings?: boolean;
  readTextFileImpl?: (path: string) => Promise<string | null>;
  execImpl?: (cmd: string, args: string[]) => Promise<{ code: number; stdout: string; stderr: string }>;
  pickFilesImpl?: () => Promise<string[] | null>;
};

function createHarness(opts: HarnessOptions = {}) {
  const state = {
    remotes: (opts.initialRemotes ?? []).map((r) => ({ ...r })),
    active_remote: null as string | null,
    remote_errors: (opts.initialErrors ?? []).map((e) => ({ ...e })),
    active_remote_error: null as any,
  };
  const calls: string[] = [];
  const closed: string[] = [];
  const commands: [string, unknown][] = [];
  const tasks: Promise<void>[] = [];
  const failures: { load?: string; save?: string; reconnect?: string; testConn?: string } = {};
  const focusLog: string[] = [];
  const sharedStore: Record<string, unknown> = { ...(opts.initialShared ?? {}) };

  function makeInput(name: string) {
    let val = "";
    const listeners: Record<string, ((e: any, cx: any) => void)[]> = {};
    return {
      on(ev: string, fn: (e: any, cx: any) => void) { (listeners[ev] ??= []).push(fn); },
      set_value(next: string) { val = next; },
      value() { return val; },
      focus() { focusLog.push(name); for (const fn of listeners.focus ?? []) fn({}, cx); },
      blur() { for (const fn of listeners.blur ?? []) fn({}, cx); },
      emit(ev: string, cxArg: any = cx) { for (const fn of listeners[ev] ?? []) fn({}, cxArg); },
    };
  }

  const element: any = new Proxy({}, { get: () => () => element });
  const inputQueue: any[] = [];
  const cx: any = {
    notify() {},
    stop_propagation() {},
    focus_handle: () => ({ focus() {} }),
    spawn(fn: (cx: any) => Promise<void>) { tasks.push(fn(cx)); },
    timer: { after() {}, every() {} },
  };

  const values: Record<string, any> = {
    View: class {},
    div: () => element,
    svg: () => element,
    v_flex: () => element,
    h_flex: () => element,
    Input: { new: () => element },
    InputState: {
      new: () => {
        const names = ["target", "key", "name"];
        const inp = makeInput(names[inputQueue.length] ?? `input-${inputQueue.length}`);
        inputQueue.push(inp);
        return inp;
      },
    },
    home: () => opts.homeDir ?? "/home/test",
    readTextFile: opts.readTextFileImpl ?? (async (path: string) => {
      if (path.endsWith("/.ssh/config")) return opts.sshConfig ?? null;
      return null;
    }),
    exec: opts.execImpl ?? (async (cmd: string, args: string[]) => {
      const p = Bun.spawnSync([cmd, ...args]);
      return { code: p.exitCode, stdout: p.stdout.toString(), stderr: p.stderr.toString() };
    }),
    theme: () => ({
      background: "#17191d", foreground: "#eeeeef", muted: "#98999b", border: "#ffffff18",
      blocked: "#f0705f", accent: "#60a5fa", accent_foreground: "#000000", ansi2: "#4ade80", working: "#eab308", input: "#ffffff30",
    }),
    props: () => ({ overlay: "remote-add", from: opts.fromSettings ? "settings" : undefined }),
    closeOverlay: (id: string) => closed.push(id),
    run: (cmd: string, args: unknown) => commands.push([cmd, args]),
    pickFiles: async () => (opts.pickFilesImpl ? opts.pickFilesImpl() : null),
    shared: (key: string) => sharedStore[key],
    setShared: (key: string, val: unknown) => { sharedStore[key] = val; },
    remote: {
      load: () => {
        calls.push("load");
        if (failures.load) throw new Error(failures.load);
        return {
          remotes: state.remotes.map((r) => ({ ...r })),
          active_remote: state.active_remote,
          remote_errors: state.remote_errors.map((e) => ({ ...e })),
          active_remote_error: state.active_remote_error,
        };
      },
      saveRemote: async (entry: any, original: string | null) => {
        calls.push(`save:${entry.name}`);
        if (failures.save) throw new Error(failures.save);
        if (original) state.remotes = state.remotes.filter((r) => r.name !== original);
        state.remotes = state.remotes.filter((r) => r.name !== entry.name);
        state.remotes.push({ ...entry });
        state.active_remote = entry.name;
        return {};
      },
      testConnection: async (entry: any) => {
        calls.push(`test:${entry.user}@${entry.host}:${entry.port}`);
        if (failures.testConn) throw new Error(failures.testConn);
        return { ok: true, version: "0.1.22" };
      },
      reconnectNow: () => {
        calls.push("reconnectNow");
        if (failures.reconnect) throw new Error(failures.reconnect);
        return null;
      },
    },
  };

  const body = source
    .replace(/^import .*;\r?\n/gm, "")
    .replace(/^export /gm, "")
    .replace("default class RemoteAdd", "class RemoteAdd");
  const mod = new Function(
    ...Object.keys(values),
    `${body}\nreturn { RemoteAdd, parseTarget, validateRemoteEntry, findDuplicateName, parseConfig, assessHost, surfaces };`,
  )(...Object.values(values));

  const view = new mod.RemoteAdd();
  view.init({}, cx);

  return {
    mod,
    view,
    state,
    calls,
    closed,
    commands,
    failures,
    focusLog,
    sharedStore,
    cx,
    async settle() {
      while (tasks.length) await Promise.all(tasks.splice(0));
    },
  };
}

test("parseTarget parses account@IP:port and rejects malformed or unbracketed IPv6 targets", () => {
  const { mod } = createHarness();
  expect(mod.parseTarget("alice@10.0.0.1")).toEqual({ user: "alice", host: "10.0.0.1", port: 22 });
  expect(mod.parseTarget("alice@example.com:2222")).toEqual({ user: "alice", host: "example.com", port: 2222 });
  expect(mod.parseTarget("alice@[::1]:2222")).toEqual({ user: "alice", host: "[::1]", port: 2222 });
  expect(mod.parseTarget("example.com").error).toContain("account@IP:port");
  expect(mod.parseTarget("@10.0.0.1").error).toContain("user");
  expect(mod.parseTarget("alice@").error).toContain("Host");
  expect(mod.parseTarget("alice@10.0.0.1:0").error).toContain("1-65535");
  expect(mod.parseTarget("alice@10.0.0.1:70000").error).toContain("1-65535");
  expect(mod.parseTarget("alice@10.0.0.1:abc").error).toContain("1-65535");
  expect(mod.parseTarget("alice@::1").error).toContain("Unbracketed IPv6");
  expect(mod.validateRemoteEntry({ name: "v6", host: "[::1]", port: 22, user: "alice", key: "~/.ssh/id" })).toContain("Bracketed IPv6");
});

test("parseConfig handles global directives, wildcard & negated Host inheritance, first-value-wins, and IdentityFile accumulation", async () => {
  const config = `
User global_user
Port 2202

Host *.prod !jump.prod
  User wildcard_user
  Port 2222
  IdentityFile ~/.ssh/prod_key

Host app.prod
  HostName 10.1.0.5
  IdentityFile ~/.ssh/app_key

Host jump.prod
  HostName 10.1.0.1
  IdentityFile ~/.ssh/jump_key

Host dev
  HostName 10.2.0.5
  User dev_user
  Port 2220
  IdentityFile ~/.ssh/dev_key

Host *
  User fallback_user
  Port 9999
  IdentityFile ~/.ssh/fallback_key
`;
  const h = createHarness({ sshConfig: config });
  const hosts = await h.mod.parseConfig(config);
  const byAlias = Object.fromEntries(hosts.map((x: any) => [x.alias, x]));

  // Global directives appear first -> first-value-wins for User and Port
  expect(byAlias["app.prod"]).toMatchObject({
    host: "10.1.0.5",
    user: "global_user",
    port: 2202,
    identityFiles: ["~/.ssh/prod_key", "~/.ssh/app_key", "~/.ssh/fallback_key"],
  });
  // Negated !jump.prod excludes ~/.ssh/prod_key
  expect(byAlias["jump.prod"]).toMatchObject({
    host: "10.1.0.1",
    user: "global_user",
    port: 2202,
    identityFiles: ["~/.ssh/jump_key", "~/.ssh/fallback_key"],
  });
  // dev has its own IdentityFile PLUS fallback_key from trailing Host *
  expect(byAlias["dev"].identityFiles).toEqual(["~/.ssh/dev_key", "~/.ssh/fallback_key"]);
});

test("parseConfig expands inline Include files via sh and flags failed globs or unreadable includes", async () => {
  const homeDir = await mkdtemp(join(tmpdir(), "herdr-ra-ssh-"));
  try {
    await mkdir(join(homeDir, ".ssh", "conf.d"), { recursive: true });
    const mainConfig = `
Host app
  HostName 10.0.0.10
  Include conf.d/*.conf
  Port 2222
`;
    await writeFile(join(homeDir, ".ssh", "conf.d", "01-auth.conf"), "User alice\nIdentityFile ~/.ssh/id_app\n");
    await writeFile(join(homeDir, ".ssh", "conf.d", "02-other.conf"), "Host db\n  HostName 10.0.0.20\n  User postgres\n  IdentityFile ~/.ssh/id_db\n");

    const h = createHarness({
      homeDir,
      readTextFileImpl: (p) => readFile(p, "utf8"),
    });
    const hosts = await h.mod.parseConfig(mainConfig);
    const byAlias = Object.fromEntries(hosts.map((x: any) => [x.alias, x]));
    expect(byAlias.app).toMatchObject({
      host: "10.0.0.10",
      user: "alice",
      port: 2222,
      identityFiles: ["~/.ssh/id_app"],
      hasUnresolvedInclude: false,
    });
    expect(byAlias.db).toMatchObject({
      host: "10.0.0.20",
      user: "postgres",
      port: 22,
      identityFiles: ["~/.ssh/id_db"],
      hasUnresolvedInclude: false,
    });

    // Failed wildcard Include glob -> hasUnresolvedInclude = true
    const failedGlob = createHarness({
      homeDir,
      execImpl: async () => ({ code: 1, stdout: "", stderr: "sh failed" }),
    });
    const globHosts = await failedGlob.mod.parseConfig("Include conf.d/*.conf\nHost app\n  HostName 10.0.0.1\n  User alice\n  IdentityFile ~/.ssh/id\n");
    expect(globHosts[0].hasUnresolvedInclude).toBe(true);
    expect(failedGlob.mod.assessHost(globHosts[0]).ok).toBe(false);

    // Unreadable included file -> hasUnresolvedInclude = true
    const unreadable = createHarness({
      homeDir,
      readTextFileImpl: async () => { throw new Error("EACCES"); },
    });
    const unreadableHosts = await unreadable.mod.parseConfig("Include secret.conf\nHost app\n  HostName 10.0.0.1\n  User alice\n  IdentityFile ~/.ssh/id\n");
    expect(unreadableHosts[0].hasUnresolvedInclude).toBe(true);
    expect(unreadable.mod.assessHost(unreadableHosts[0]).ok).toBe(false);

    // Missing literal Include (readTextFile returns null) -> hasUnresolvedInclude = true
    const missingInclude = createHarness({
      homeDir,
      readTextFileImpl: async () => null,
    });
    const missingHosts = await missingInclude.mod.parseConfig("Include does-not-exist.conf\nHost app\n  HostName 10.0.0.1\n  User alice\n  IdentityFile ~/.ssh/id\n");
    expect(missingHosts[0].hasUnresolvedInclude).toBe(true);
    expect(missingInclude.mod.assessHost(missingHosts[0]).ok).toBe(false);

    // Nested Include beyond depth 16 -> hasUnresolvedInclude = true
    const deepInclude = createHarness({
      homeDir,
      readTextFileImpl: async (p) => {
        const m = /level-(\d+)\.conf$/.exec(p);
        if (!m) return null;
        const n = Number(m[1]);
        return n <= 18 ? `Include ${join(homeDir, `.ssh/level-${n + 1}.conf`)}\n` : "User deep\n";
      },
    });
    const deepHosts = await deepInclude.mod.parseConfig(`Include ${join(homeDir, ".ssh/level-1.conf")}\nHost app\n  HostName 10.0.0.1\n  User alice\n  IdentityFile ~/.ssh/id\n`);
    expect(deepHosts[0].hasUnresolvedInclude).toBe(true);
    expect(deepInclude.mod.assessHost(deepHosts[0]).ok).toBe(false);

    // Include preserves exact chronological directive order across include boundaries
    const orderedFiles: Record<string, string> = {
      [join(homeDir, ".ssh/inc-global.conf")]: "Host prod\n  HostName 10.9.9.9\n  User alice\n",
      [join(homeDir, ".ssh/inc-key.conf")]: "Host *\n  IdentityFile ~/.ssh/inc_key\n",
    };
    const ordered = createHarness({
      homeDir,
      readTextFileImpl: async (p) => orderedFiles[p] ?? null,
    });
    const orderedCfg = `
Port 2200
Include ${join(homeDir, ".ssh/inc-global.conf")}
User bob

Host prod
  Include ${join(homeDir, ".ssh/inc-key.conf")}
  IdentityFile ~/.ssh/main_key
`;
    const [orderedProd] = await ordered.mod.parseConfig(orderedCfg);
    expect(orderedProd.user).toBe("alice");
    expect(orderedProd.port).toBe(2200);
    expect(orderedProd.identityFiles).toEqual(["~/.ssh/inc_key", "~/.ssh/main_key"]);
  } finally {
    await rm(homeDir, { recursive: true, force: true });
  }
});

test("parseConfig isolates Match blocks and assessHost gates %, ${VAR}, IdentityFile none, invalid Port, and bracketed IPv6", async () => {
  const { mod } = createHarness();
  const matchCfg = `
Match host prod exec "test -f /tmp/x"
  User match_user
  IdentityFile ~/.ssh/match_key

Host prod
  HostName 10.0.0.1
  User alice
  IdentityFile ~/.ssh/id_prod
`;
  const [prod] = await mod.parseConfig(matchCfg);
  expect(prod.user).toBe("alice"); // Match directive did not leak into Host prod
  expect(prod.hasMatch).toBe(true);
  expect(mod.assessHost(prod)).toMatchObject({ ok: false, focus: "target" });

  // % token and ${VAR}
  const [tok] = await mod.parseConfig("Host tok\n  HostName %h.internal\n  User alice\n  IdentityFile ~/.ssh/id\n");
  expect(mod.assessHost(tok)).toMatchObject({ ok: false, focus: "target" });

  const [envKey] = await mod.parseConfig("Host envk\n  HostName 10.0.0.1\n  User alice\n  IdentityFile ${HOME}/.ssh/id\n");
  expect(mod.assessHost(envKey)).toMatchObject({ ok: false, focus: "key" });

  const [noneKey] = await mod.parseConfig("Host nk\n  HostName 10.0.0.1\n  User alice\n  IdentityFile none\n");
  expect(mod.assessHost(noneKey)).toMatchObject({ ok: false, focus: "key" });

  const [badPort] = await mod.parseConfig("Host bp\n  HostName 10.0.0.1\n  User alice\n  Port 99999\n  IdentityFile ~/.ssh/id\n");
  expect(mod.assessHost(badPort)).toMatchObject({ ok: false, focus: "target" });

  const [v6] = await mod.parseConfig("Host v6\n  HostName [::1]\n  User alice\n  IdentityFile ~/.ssh/id\n");
  expect(mod.assessHost(v6)).toMatchObject({ ok: false, focus: "target" });
});

test("Option-A SSH config selection saves directly when unambiguous or pre-fills manual form with hint and focus", async () => {
  const sshConfig = `
Host clean
  HostName 10.0.0.1
  User alice
  Port 2222
  IdentityFile ~/.ssh/id_clean

Host nokey
  HostName 10.0.0.2
  User bob

Host dup
  HostName 10.0.0.3
  User carol
  IdentityFile ~/.ssh/id_dup

Host errdup
  HostName 10.0.0.4
  User dave
  IdentityFile ~/.ssh/id_err
`;
  const h = createHarness({
    sshConfig,
    initialRemotes: [{ name: "dup", host: "10.0.0.99", port: 22, user: "old", key: "~/.ssh/old" }],
    initialErrors: [{ raw_name: "errdup", detail: "invalid", raw_value: {} }],
  });
  await h.settle();
  expect(h.view.hosts).toHaveLength(4);
  h.calls.length = 0;

  // 1. Unambiguous host -> saves directly, refreshes, reconnects
  const clean = h.view.hosts.find((x: any) => x.alias === "clean");
  h.view.selectHost(clean, h.cx);
  await h.settle();
  expect(h.calls).toEqual(["load", "save:clean", "load", "reconnectNow"]);
  expect(h.view.addedInSession.has("clean")).toBe(true);
  expect(h.state.active_remote).toBe("clean");

  // 2. Missing key -> pre-fills manual form and focuses keyInput
  h.calls.length = 0;
  h.focusLog.length = 0;
  const nokey = h.view.hosts.find((x: any) => x.alias === "nokey");
  h.view.selectHost(nokey, h.cx);
  expect(h.calls).toEqual([]);
  expect(h.view.target).toBe("bob@10.0.0.2:22");
  expect(h.view.nameValue).toBe("nokey");
  expect(h.view.formHint).toContain("IdentityFile");
  expect(h.focusLog.at(-1)).toBe("key");

  // 3. Duplicate against remotes and remote_errors -> pre-fills manual form and focuses nameInput
  for (const alias of ["dup", "errdup"]) {
    h.calls.length = 0;
    h.focusLog.length = 0;
    const host = h.view.hosts.find((x: any) => x.alias === alias);
    h.view.selectHost(host, h.cx);
    await h.settle();
    expect(h.calls).toEqual(["load"]);
    expect(h.view.formHint).toContain("already exists");
    expect(h.focusLog.at(-1)).toBe("name");
  }
});

test("Manual form auto-defaults Name, tests connection, checks duplicates, and handles save/refresh/reconnect failures", async () => {
  const h = createHarness({
    initialRemotes: [{ name: "taken", host: "10.0.0.9", port: 22, user: "z", key: "~/.ssh/z" }],
    initialErrors: [{ raw_name: "broken", detail: "bad", raw_value: {} }],
    fromSettings: true,
    pickFilesImpl: async () => ["/keys/id_ed25519"],
  });
  await h.settle();

  // Auto-defaults Name from Target host until edited
  h.view.targetInput.set_value("alice@10.0.0.5:2222");
  h.view.targetInput.emit("change", h.cx);
  expect(h.view.nameValue).toBe("10.0.0.5");

  // Browse populates key
  h.view.browseKey(h.cx);
  await h.settle();
  expect(h.view.keyValue).toBe("/keys/id_ed25519");

  // Test connection
  h.calls.length = 0;
  h.view.testManual(h.cx);
  await h.settle();
  expect(h.calls).toEqual(["test:alice@10.0.0.5:2222"]);
  expect(h.view.testResult).toEqual({ status: "ok", message: "Connected (0.1.22)" });

  // Duplicate against remote_errors rejects without saveRemote
  h.calls.length = 0;
  h.view.nameInput.set_value("broken");
  h.view.nameInput.emit("change", h.cx);
  h.view.submitManual(h.cx);
  await h.settle();
  expect(h.calls).toEqual(["load"]);
  expect(h.view.formError).toContain("already exists");

  // Failed save does not set pendingReconnect or call reconnectNow
  h.view.nameInput.set_value("prod");
  h.view.nameInput.emit("change", h.cx);
  h.failures.save = "disk full";
  h.calls.length = 0;
  h.view.submitManual(h.cx);
  await h.settle();
  expect(h.calls).toEqual(["load", "save:prod"]);
  expect(h.view.formError).toContain("disk full");
  expect(h.view.pendingReconnect).toBe(false);
  h.failures.save = undefined;

  // Post-save remote.load() failure -> Retry resumes pending reconnectNow() without re-calling saveRemote
  let loadCalls = 0;
  const origLoad = h.view.refresh.bind(h.view);
  h.view.refresh = async () => {
    loadCalls++;
    if (loadCalls === 1) throw new Error("reload failed");
    return origLoad();
  };
  h.calls.length = 0;
  h.view.submitManual(h.cx);
  await h.settle();
  expect(h.calls).toEqual(["load", "save:prod"]);
  expect(h.view.pendingReconnect).toBe(true);
  expect(h.sharedStore["remote.pendingReconnect"]).toBe(true);
  expect(h.view.loadError).toContain("reload failed");

  h.calls.length = 0;
  h.view.retryRefresh(h.cx);
  await h.settle();
  expect(h.calls).toEqual(["load", "reconnectNow"]);
  expect(h.view.pendingReconnect).toBe(false);
  expect(h.sharedStore["remote.pendingReconnect"]).toBe(false);
  expect(h.view.loadError).toBeNull();

  // Post-save reconnectNow() failure -> Retry reconnect calls reconnectNow without re-calling saveRemote
  h.view.targetInput.set_value("alice@10.0.0.6");
  h.view.targetInput.emit("change", h.cx);
  h.view.keyInput.set_value("/keys/id_ed25519");
  h.view.keyInput.emit("change", h.cx);
  h.view.nameInput.set_value("prod2");
  h.view.nameInput.emit("change", h.cx);
  h.failures.reconnect = "connection refused";
  h.calls.length = 0;
  h.view.submitManual(h.cx);
  await h.settle();
  expect(h.calls).toEqual(["load", "save:prod2", "load", "reconnectNow"]);
  expect(h.view.reconnectError).toContain("connection refused");
  expect(h.sharedStore["remote.reconnectError"]).toContain("connection refused");

  h.failures.reconnect = undefined;
  h.calls.length = 0;
  h.view.retryReconnect(h.cx);
  await h.settle();
  expect(h.calls).toEqual(["reconnectNow"]);
  expect(h.view.reconnectError).toBeNull();
  expect(h.sharedStore["remote.reconnectError"]).toBeNull();

  // Esc dismiss returns to Settings > Remote
  h.view.onKey({ key: "escape" }, h.cx);
  expect(h.closed).toEqual(["remote-add"]);
  expect(h.commands).toEqual([["app.settings", { section: "remote" }]]);
});

test("RemoteAdd imports shared pendingReconnect/reconnectError on entry and preserves errors across failed subsequent adds", async () => {
  // 1. Opening RemoteAdd with shared pendingReconnect automatically resumes reconnectNow after refresh
  const resumed = createHarness({ initialShared: { "remote.pendingReconnect": true } });
  await resumed.settle();
  expect(resumed.calls).toEqual(["load", "reconnectNow"]);
  expect(resumed.view.pendingReconnect).toBe(false);
  expect(resumed.sharedStore["remote.pendingReconnect"]).toBe(false);

  // 2. Opening RemoteAdd with shared reconnectError displays it immediately, and a failed subsequent add preserves it
  const withErr = createHarness({
    initialRemotes: [{ name: "taken", host: "10.0.0.9", port: 22, user: "z", key: "~/.ssh/z" }],
    initialShared: { "remote.reconnectError": "Saved, but reconnect failed: prior timeout" },
    sshConfig: "Host taken\n  HostName 10.0.0.9\n  User z\n  IdentityFile ~/.ssh/z\n",
  });
  await withErr.settle();
  expect(withErr.view.reconnectError).toContain("prior timeout");

  // Failed manual duplicate add preserves reconnectError
  withErr.view.targetInput.set_value("alice@10.0.0.8");
  withErr.view.targetInput.emit("change", withErr.cx);
  withErr.view.keyInput.set_value("~/.ssh/id");
  withErr.view.keyInput.emit("change", withErr.cx);
  withErr.view.nameInput.set_value("taken");
  withErr.view.nameInput.emit("change", withErr.cx);
  withErr.view.submitManual(withErr.cx);
  await withErr.settle();
  expect(withErr.view.formError).toContain("already exists");
  expect(withErr.view.reconnectError).toContain("prior timeout");

  // Failed manual save preserves reconnectError
  withErr.view.nameInput.set_value("fresh");
  withErr.view.nameInput.emit("change", withErr.cx);
  withErr.failures.save = "write denied";
  withErr.view.submitManual(withErr.cx);
  await withErr.settle();
  expect(withErr.view.formError).toContain("write denied");
  expect(withErr.view.reconnectError).toContain("prior timeout");

  // Failed SSH config save preserves reconnectError
  withErr.view.selectHost({ alias: "freshssh", host: "10.0.0.7", user: "alice", port: 22, identityFiles: ["~/.ssh/id"] }, withErr.cx);
  await withErr.settle();
  expect(withErr.view.hostState.freshssh).toContain("write denied");
  expect(withErr.view.reconnectError).toContain("prior timeout");
});
