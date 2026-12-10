import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

const os = await import("../defaults/mods/openshell/openshell.js");
const source = await readFile(new URL("../defaults/mods/openshell/main.js", import.meta.url), "utf8");
const [opencode, claude, custom] = os.PRESETS;

test("presets are valid roles, except Claude Code's image, which people choose", () => {
  expect(os.roleProblems(opencode)).toEqual([]);
  expect(os.roleProblems(custom)).toEqual([]);
  expect(os.roleProblems(claude)).toEqual(["Choose the image the sandbox starts from, e.g. ghcr.io/anomalyco/opencode:latest."]);
  expect(os.roleProblems({ ...claude, image: "registry.example/claude:1" })).toEqual([]);
});

test("the policy always lets programs open terminals and keeps OpenShell's defaults", () => {
  const yaml = os.policyYaml({ ...opencode, readOnly: ["/opt/tools/"], readWrite: ["/data", "/tmp"] }, "box");
  expect(yaml).toContain("version: 1\n");
  expect(yaml).toContain('  read_write:\n    - "/tmp"\n    - "/dev/null"\n    - "/dev/pts"\n    - "/data"\n');
  expect(yaml).toContain('    - "/var/log"\n    - "/opt/tools"\n');
  expect(yaml).toContain("compatibility: hard_requirement");
  expect(yaml).toContain("network_policies: {}");
  expect(os.policyYaml({ ...opencode, strict: false }, "box")).toContain("compatibility: best_effort");
});

test("network rules name their host, port, access and programs", () => {
  const yaml = os.policyYaml({ ...claude, image: "x" }, "box");
  expect(yaml).toContain(
    '  anthropic:\n    name: "anthropic"\n    endpoints:\n      - host: "api.anthropic.com"\n        port: 443\n' +
    '        protocol: rest\n        enforcement: enforce\n        access: full\n    binaries:\n' +
    '      - path: "/usr/bin/claude"\n      - path: "/usr/local/bin/claude"\n');
});

test("a role name can't break out of the policy's comment", () => {
  expect(os.policyYaml({ ...opencode, name: "a\nversion: 2" }, "box").split("\n").filter((l) => l.startsWith("version"))).toEqual(["version: 1"]);
});

for (const [what, change, problem] of [
  ["a secret in the environment", { env: [["ANTHROPIC_API_KEY", "sk"]] }, "looks like a secret"],
  ["a relative folder", { readOnly: ["opt"] }, "absolute path"],
  ["a folder with ..", { readWrite: ["/sandbox/../etc"] }, "absolute path"],
  ["the whole filesystem writable", { readWrite: ["/"] }, "can't be writable"],
  ["a bad host", { network: [{ name: "x", host: "a b", port: 443, access: "full", binaries: ["/bin/x"] }] }, "not a host name"],
  ["a bad port", { network: [{ name: "x", host: "a.b", port: 0, access: "full", binaries: ["/bin/x"] }] }, "port"],
  ["an unknown access", { network: [{ name: "x", host: "a.b", port: 443, access: "all", binaries: ["/bin/x"] }] }, "access is one of"],
  ["a rule for every program", { network: [{ name: "x", host: "a.b", port: 443, access: "full", binaries: [] }] }, "name the programs"],
  ["OpenShell's provider rule names", { network: [{ name: "_provider_x", host: "a.b", port: 443, access: "full", binaries: ["/bin/x"] }] }, "name it with"],
  ["two rules with one name", { network: [1, 2].map(() => ({ name: "x", host: "a.b", port: 443, access: "full", binaries: ["/bin/x"] })) }, "two rules"],
  ["an image with a space", { image: "a b" }, "Choose the image"],
] as const) {
  test(`roles refuse ${what}`, () => {
    const problems = os.roleProblems({ ...opencode, ...change });
    expect(problems.length).toBe(1);
    expect(problems[0]).toContain(problem);
  });
}

test("roles allow token limits in the environment, not tokens", () => {
  const refused = (name: string) => os.roleProblems({ ...opencode, env: [[name, "8000"]] }).length > 0;
  expect(["CLAUDE_CODE_MAX_OUTPUT_TOKENS", "MAX_THINKING_TOKENS"].map(refused)).toEqual([false, false]);
  expect(["ANTHROPIC_AUTH_TOKEN", "GITHUB_TOKENS", "MAX_TOKENS_API_KEY"].map(refused)).toEqual([true, true, true]);
});

test("sandbox names work as machine names and ssh hosts", () => {
  expect(os.nameProblem("my-box")).toBeNull();
  expect(os.nameProblem("My_Box")).toContain("lowercase");
  expect(os.nameProblem("t7")).toContain("terminal id");
  // OpenShell's own limit: a 20-character name passes hc but fails `openshell sandbox create`.
  expect(os.nameProblem("nineteen-characters")).toBeNull();
  expect(os.nameProblem("nineteen-characters2")).toContain("1-19");
  expect(os.nameProblem("box", [{ name: "box" }])).toContain("sandbox named box");
  expect(os.nameProblem("box", [], [{ name: "box" }])).toContain("machine named box");
});

test("create starts a labelled, detached sandbox that stays up", () => {
  const role = { ...opencode, providers: ["my-or"], env: [["OPENCODE_DISABLE_AUTOUPDATE", "1"]] };
  expect(os.createArgs("box", role, "/h/openshell/box/policy.yaml")).toEqual([
    "sandbox", "create", "--name", "box", "--from", "ghcr.io/anomalyco/opencode:latest", "--policy", "/h/openshell/box/policy.yaml",
    "--detach", "--no-tty", "--no-auto-providers", "--label", "herdr-app=true", "--label", "herdr-app-role=opencode",
    "--provider", "my-or", "--env", "OPENCODE_DISABLE_AUTOUPDATE=1", "--", "sleep", "infinity",
  ]);
});

test("hc reaches the sandbox through a script that runs ssh with OpenShell's entry, quoted for sh", () => {
  const config = "Host openshell-box.default\n    User sandbox\n    ProxyCommand /usr/bin/openshell ssh-proxy --name box\n";
  expect(os.sshHost(config)).toBe("openshell-box.default");
  expect(os.sshHost("")).toBeNull();
  expect(os.via("/home/me/.config/herdr-app/openshell/box/connect")).toBe("sh /home/me/.config/herdr-app/openshell/box/connect");
  expect(os.via("/Users/me/App Support/box/connect")).toBe("sh '/Users/me/App Support/box/connect'");
  expect(os.connectScript("/h/openshell/box/ssh_config", "openshell-box.default")).toContain("\nexec ssh -F /h/openshell/box/ssh_config openshell-box.default '");
  expect(os.connectScript("/Users/me/App Support/box/ssh_config", "h")).toContain("exec ssh -F '/Users/me/App Support/box/ssh_config' h ");
});

// The script for real, with an ssh that runs the command here as OpenShell's
// would (arguments joined, its own environment) and a core that logs its calls.
async function connection(opts: { core?: boolean; kept?: boolean; marker?: boolean } = {}) {
  const { mkdtemp, mkdir, writeFile, readFile: read, readdir, rm, symlink } = await import("node:fs/promises");
  const root = await mkdtemp(`${(await import("node:os")).tmpdir()}/herdr openshell-`);
  try {
    const home = `${root}/home`, path = process.env.PATH ?? "/usr/bin:/bin";
    await mkdir(`${home}/.local/bin`, { recursive: true });
    await mkdir(`${root}/bin`);
    // Only these programs there: the script looks for herdr-core on PATH first,
    // and must never find (and start or restart) this computer's.
    await mkdir(`${root}/tools`);
    for (const tool of ["sh", "cat"]) await symlink(Bun.which(tool)!, `${root}/tools/${tool}`);
    const marker = opts.marker === false ? "" : "OPENSHELL_SANDBOX=1";
    await writeFile(`${root}/bin/ssh`, `#!/bin/sh\nprintf '%s\\n' "$1 $2 $3" > "${root}/ssh-args"\nshift 3\nexec env -i HOME="${home}" PATH="${root}/tools" ${marker} "${root}/tools/sh" -c "$*"\n`, { mode: 0o755 });
    if (opts.core !== false) {
      await writeFile(`${home}/.local/bin/herdr-core`,
        `#!/bin/sh\necho "$*" >> "$HOME/calls"\ncat > /dev/null\necho noise; echo noise >&2\n[ "$1" != exec ] || exit ${opts.kept ? 0 : 1}\n`, { mode: 0o755 });
    }
    await writeFile(`${root}/connect`, os.connectScript(`${root}/ssh_config`, "openshell-box.default"));
    // As hc runs a --via command: the line is its last argument.
    const r = Bun.spawnSync(["sh", "-c", `${os.via(`${root}/connect`)} "$1"`, "sh", `sh -c 'cat; echo "it'"'"'s $HOME"; exit 7'`],
      { env: { PATH: `${root}/bin:${path}` }, stdin: Buffer.from("bytes for hc\n") });
    const calls = (await read(`${home}/calls`, "utf8").catch(() => "")).split("\n").filter(Boolean).map((l) => l.split(" ").slice(0, 3).join(" "));
    return {
      code: r.exitCode, stdout: r.stdout.toString().replaceAll(home, "~"), stderr: r.stderr.toString(), calls,
      ssh: (await read(`${root}/ssh-args`, "utf8")).replaceAll(root, "~"), files: (await readdir(home)).filter((f) => f !== "calls"),
    };
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

test("a connection starts the core from OpenShell's session and leaves one that has its environment alone", async () => {
  const r = await connection({ kept: true });
  expect(r.calls).toEqual(["server start", "exec sh -c"]);
  expect(r.ssh).toBe("-F ~/ssh_config openshell-box.default\n");
  // Only hc's own bytes and exit code travel, and nothing is written to the login files.
  expect(r).toMatchObject({ code: 7, stdout: "bytes for hc\nit's ~\n", stderr: "", files: [".local"] });
});

test("a connection gives a core that lost OpenShell's environment this session's, keeping its programs", async () => {
  const r = await connection({ kept: false });
  expect(r.calls).toEqual(["server start", "exec sh -c", "server restart --fresh"]);
  expect(r).toMatchObject({ code: 7, stdout: "bytes for hc\nit's ~\n", stderr: "" });
});

test("a connection works before hc is installed, and never restarts a core without OpenShell's marker", async () => {
  expect(await connection({ core: false })).toMatchObject({ code: 7, stdout: "bytes for hc\nit's ~\n", stderr: "", calls: [] });
  expect(await connection({ marker: false })).toMatchObject({ code: 7, calls: ["server start"] });
});

test("sandbox list and what each phase allows", () => {
  const out = JSON.stringify({ sandboxes: [{ name: "box", phase: "Ready", labels: { "herdr-app": "true", "herdr-app-role": "claude" }, created_at: "now" }] });
  expect(os.parseSandboxes(out)).toEqual([{ name: "box", phase: "Ready", role: "claude", created: "now" }]);
  expect(os.parseSandboxes("not json")).toBeNull();
  expect(os.actions("Ready", "connected")).toEqual(["open", "network", "stop", "delete"]);
  expect(os.actions("Ready", undefined)).toEqual(["connect", "stop", "delete"]);
  expect(os.actions("Stopped", "unreachable")).toEqual(["start", "delete"]);
  expect(os.actions("Provisioning", null)).toEqual([]);
  expect(os.actions("Error", null)).toEqual(["delete"]);
});

test("applying network rules keeps the folders a sandbox was made with", () => {
  const was = { ...opencode, readWrite: ["/data"] };
  const now = { ...opencode, readWrite: ["/elsewhere"], network: claude.network };
  expect(os.withNetwork(was, now)).toEqual({ ...was, network: claude.network });
  expect(os.withNetwork(was, undefined)).toEqual(was);
});

// The dialog, with Herdr and the programs it runs stubbed.
function dialog(opts: { phases?: string[]; agents?: any[]; openshell?: (args: string[]) => any; noticed?: number } = {}) {
  const calls: any[] = [];
  const files = new Map<string, string>();
  const store = new Map<string, unknown>();
  const phases = [...(opts.phases ?? ["Provisioning", "Ready"])];
  let sandboxes: any[] = [];
  let machines: any[] = [];
  let spaceList: any[] = [];
  // The app notices a machine only some time after hc added it, then loads its layout.
  let ticks = 0;
  const appMachines = () => [{ name: null, layout: "ready" }, ...(ticks < (opts.noticed ?? 2) - 1 ? [] : machines.map((m) => ({ name: m.name, layout: ticks < (opts.noticed ?? 2) ? "loading" : "ready" })))];
  const tasks: Promise<unknown>[] = [];
  const filesAtAdd: string[] = []; // what was written before hc connects
  const state = () => ({ on() {}, focus() {}, set_value() {}, release() {}, value: () => "" });
  const values = {
    View: class {}, div() {}, svg() {}, v_flex() {}, h_flex() {}, TextView: {},
    InputState: { new: (o: any) => ({ ...state(), v: o?.value ?? "", value() { return this.v; }, set_value(v: string) { this.v = v; } }) },
    TextareaState: { new: (o: any) => ({ ...state(), value: () => o?.value ?? "" }) }, Input: {}, Textarea: {},
    appHome: () => "/h", theme: () => ({}), props: () => ({ overlay: "o1" }), checking: () => false,
    closeOverlay: (id: string) => calls.push(["closeOverlay", id]),
    notify: (n: any) => calls.push(["notify", n.title]),
    run: (name: string, args: any) => {
      const ready = name !== "space.new" || appMachines().some((m) => m.name === args.machine && m.layout === "ready");
      calls.push(ready ? ["run", name, args] : ["failed", name, args]);
    },
    machines: appMachines,
    spaces: () => spaceList,
    shared: (k: string) => store.get(k), setShared: (k: string, v: unknown) => store.set(k, v),
    readTextFile: async (p: string) => files.get(p) ?? null,
    writeTextFile: async (p: string, text: string) => { files.set(p, text); return null; },
    knownAgents: async () => opts.agents ?? [{ key: "opencode", run: ["opencode"], installed: true }],
    exec: async (cmd: string, args: string[]) => {
      calls.push([cmd, ...args]);
      if (cmd !== "openshell") return { code: 0, stdout: "", stderr: "" };
      const answer = opts.openshell?.(args);
      if (answer) return answer;
      if (args[0] === "status") return { code: 0, stdout: "Status: Connected\nVersion: 0.1.8\n", stderr: "" };
      if (args[1] === "create") { sandboxes = [{ name: args[3], phase: phases.shift(), labels: { "herdr-app-role": "opencode" } }]; return { code: 0, stdout: "", stderr: "" }; }
      if (args[1] === "list") {
        if (sandboxes.length && phases.length) sandboxes[0].phase = phases.shift();
        return { code: 0, stdout: JSON.stringify({ sandboxes }), stderr: "" };
      }
      if (args[1] === "ssh-config") return { code: 0, stdout: `Host openshell-${args[2]}.default\n  User sandbox\n`, stderr: "" };
      if (args[1] === "delete") { sandboxes = []; return { code: 0, stdout: "", stderr: "" }; }
      return { code: 0, stdout: "", stderr: "" };
    },
    hc: async (args: string[]) => {
      calls.push(["hc", ...args]);
      if (args[1] === "add") filesAtAdd.push(...files.keys());
      if (args[1] === "add") { machines = [{ name: args[3], state: "connected" }]; ticks = 0; }
      if (args[1] === "rm") machines = [];
      return { code: 0, stdout: JSON.stringify({ machines }), stderr: "" };
    },
  };
  const body = source.replace(/^import [\s\S]*?;\n/gm, "").replace("export default class OpenShell", "return class OpenShell");
  const imports = { ...values, ...os };
  const OpenShell = new Function(...Object.keys(imports), body)(...Object.values(imports));
  const view = new OpenShell();
  const cx = {
    notify() {}, focus_handle: () => ({ focus() {} }),
    spawn(fn: any) { tasks.push(fn(cx)); },
    timer: { after(_ms: number, fn: any) { ticks++; fn(cx); }, every() {} },
  };
  view.init({}, cx);
  const settle = async () => { while (tasks.length) await tasks.shift(); };
  return { view, cx, calls, files, filesAtAdd, store, settle, setSpaces: (s: any[]) => { spaceList = s; } };
}

test("create writes the policy, makes the sandbox, connects Herdr and opens the agent", async () => {
  const d = dialog();
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  expect(d.view.createError).toBeNull();
  expect(d.files.get("/h/openshell/box/policy.yaml")).toContain('- "/dev/pts"');
  expect(d.files.get("/h/openshell/box/ssh_config")).toContain("Host openshell-box.default");
  expect(d.calls).toContainEqual(["openshell", ...os.createArgs("box", opencode, "/h/openshell/box/policy.yaml")]);
  expect(d.files.get("/h/openshell/box/connect")).toBe(os.connectScript("/h/openshell/box/ssh_config", "openshell-box.default"));
  expect(d.filesAtAdd).toEqual(["/h/openshell/box/policy.yaml", "/h/openshell/box/ssh_config", "/h/openshell/box/connect"]);
  expect(d.calls).toContainEqual(["hc", "machine", "add", "--name", "box", "--install", "--via", "sh /h/openshell/box/connect", "--json"]);
  expect(d.calls).toContainEqual(["run", "space.new", { name: "box", machine: "box", folder: "/sandbox", argv: ["opencode"] }]);
  expect((d.store.get("openshell.sandboxes") as any).box.id).toBe("opencode");
});

test("stop and start only ask OpenShell: the connection brings the environment back", async () => {
  const d = dialog();
  await d.settle();
  const before = d.calls.length;
  d.view.act("box", "stop", d.cx);
  await d.settle();
  d.view.act("box", "start", d.cx);
  await d.settle();
  const changes = d.calls.slice(before).filter((c) => !["status", "sandbox list", "machine ls"].includes(c[1] === "status" ? c[1] : `${c[1]} ${c[2]}`));
  expect(changes).toEqual([["openshell", "sandbox", "stop", "box"], ["openshell", "sandbox", "start", "box"]]);
  expect(d.view.errors.box).toBeUndefined();
});

test("a space opens once Herdr has loaded the new machine's layout, or Create says what to do", async () => {
  const d = dialog({ noticed: 10 });
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  expect(d.calls.filter((c) => c[1] === "space.new").map((c) => c[0])).toEqual(["run"]);
  const stuck = dialog({ noticed: Infinity });
  await stuck.settle();
  stuck.view.nameInput.set_value("box");
  stuck.view.create(stuck.cx);
  await stuck.settle();
  expect(stuck.calls.some((c) => c[1] === "space.new" || c[0] === "closeOverlay")).toBe(false);
  expect(stuck.view.createError).toContain("press Open");
});

test("Open starts another space with the agent, or says that Herdr is still loading the machine", async () => {
  const made = async (noticed?: number) => {
    const d = dialog({ noticed });
    await d.settle();
    d.view.nameInput.set_value("box");
    d.view.create(d.cx);
    await d.settle();
    d.calls.length = 0;
    d.view.act("box", "open", d.cx);
    expect(d.view.busy.box).toBe("Opening");
    await d.settle();
    expect(d.view.busy.box).toBeUndefined();
    return d;
  };
  const d = await made();
  expect(d.calls).toContainEqual(["run", "space.new", { name: "box", machine: "box", folder: "/sandbox", argv: ["opencode"] }]);
  expect(d.calls).toContainEqual(["closeOverlay", "o1"]);
  const stuck = await made(Infinity);
  expect(stuck.calls.some((c) => c[1] === "space.new" || c[0] === "closeOverlay")).toBe(false);
  expect(stuck.view.errors.box).toContain("still loading box");
});

// Closing the dialog ends its tasks, while a program it started runs on:
// what Herdr needs later has to be done before the slow ones.
const never = new Promise(() => {});

test("closing the dialog while OpenShell makes the sandbox keeps its role", async () => {
  const d = dialog({ openshell: (args) => args[1] === "create" ? never : null });
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  while (!d.calls.some((c) => c[2] === "create")) await Promise.resolve();
  expect((d.store.get("openshell.sandboxes") as any)?.box?.id).toBe("opencode");
});

test("a sandbox OpenShell refuses to make leaves no role behind", async () => {
  const d = dialog({ openshell: (args) => args[1] === "create" ? { code: 1, stdout: "", stderr: "Error: × already exists" } : null });
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  expect(d.view.createError).toBe("OpenShell didn't create box: already exists");
  expect(d.store.get("openshell.sandboxes")).toEqual({});
});

test("closing the dialog while OpenShell deletes the sandbox leaves no machine", async () => {
  const d = dialog({ openshell: (args) => args[1] === "delete" ? never : null });
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  d.view.act("box", "delete", d.cx);
  d.view.act("box", "delete", d.cx);
  while (!d.calls.some((c) => c[2] === "delete")) await Promise.resolve();
  expect(d.calls).toContainEqual(["hc", "machine", "rm", "box"]);
});

test("a gateway that hangs isn't a missing openshell command", async () => {
  const error = (message: string) => dialog({ openshell: (args) => args[0] === "status" ? Promise.reject(new Error(message)) : null });
  const hangs = error("`herdr.exec`: openshell took longer than 15 s and was stopped");
  await hangs.settle();
  expect(hangs.view.status).toMatchObject({ ok: false, text: "openshell took longer than 15 s and was stopped" });
  expect(hangs.view.status.missing).toBeFalsy();
  const missing = error("`herdr.exec`: cannot run openshell: No such file or directory (os error 2)");
  await missing.settle();
  expect(missing.view.status.missing).toBe(true);
});

test("an image without the role's agent opens a shell and says so", async () => {
  const d = dialog({ agents: [{ key: "opencode", run: ["opencode"], installed: false }] });
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  expect(d.calls).toContainEqual(["notify", "opencode isn't installed in box"]);
  expect(d.calls).toContainEqual(["run", "space.new", { name: "box", machine: "box", folder: "/sandbox" }]);
});

test("a sandbox that fails to start reports it and connects nothing", async () => {
  const d = dialog({ phases: ["Provisioning", "Error"] });
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  expect(d.view.createError).toContain("box stopped while starting (Error)");
  expect(d.calls.some((c) => c[0] === "hc" && c[2] === "add")).toBe(false);
  expect(d.calls.some((c) => c[0] === "run")).toBe(false);
});

test("bad names and invalid roles stop before anything runs", async () => {
  const d = dialog();
  await d.settle();
  const before = d.calls.length;
  d.view.nameInput.set_value("Bad Name");
  d.view.create(d.cx);
  expect(d.view.createError).toContain("lowercase");
  d.view.nameInput.set_value("box");
  d.view.roleId = "claude";
  d.view.create(d.cx);
  expect(d.view.createError).toContain("Role Claude Code: Choose the image");
  await d.settle();
  expect(d.calls.slice(before).some((c) => c[0] === "openshell" && c[2] === "create")).toBe(false);
});

test("delete asks once, then removes the spaces, sandbox, machine and files", async () => {
  const d = dialog();
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  d.setSpaces([{ id: "s1", machine: "box" }, { id: "s2", machine: null }]);
  d.view.act("box", "delete", d.cx);
  expect(d.view.confirm).toBe("box");
  expect(d.calls.some((c) => c[1] === "sandbox" && c[2] === "delete")).toBe(false);
  d.view.act("box", "delete", d.cx);
  await d.settle();
  expect(d.calls).toContainEqual(["run", "space.close", { id: "s1", confirmed: true }]);
  expect(d.calls).not.toContainEqual(["run", "space.close", { id: "s2", confirmed: true }]);
  expect(d.calls).toContainEqual(["openshell", "sandbox", "delete", "box"]);
  expect(d.calls).toContainEqual(["hc", "machine", "rm", "box"]);
  expect(d.calls).toContainEqual(["rm", "-rf", "--", "/h/openshell/box"]);
  expect((d.store.get("openshell.sandboxes") as any).box).toBeUndefined();
});

test("network rules apply live with the folders the sandbox was made with", async () => {
  const d = dialog();
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  const rule = { name: "models", host: "host.openshell.internal", port: 11435, access: "read-write", binaries: ["/usr/local/bin/opencode"] };
  d.store.set("openshell.roles", [{ ...opencode, readWrite: ["/changed"], network: [rule] }, claude, custom]);
  d.view.act("box", "network", d.cx);
  await d.settle();
  expect(d.view.errors.box).toBeUndefined();
  const policy = d.files.get("/h/openshell/box/policy.yaml")!;
  expect(policy).toContain('host: "host.openshell.internal"');
  expect(policy).not.toContain("/changed");
  expect(d.calls).toContainEqual(["openshell", "policy", "set", "box", "--policy", "/h/openshell/box/policy.yaml", "--wait", "--yes"]);
});

test("saving a role checks it and keeps it for every mod copy", async () => {
  const d = dialog();
  await d.settle();
  d.view.editRole(null, d.cx);
  d.view.form.name.set_value("Reviewer");
  d.view.form.image.set_value("ghcr.io/example/agents:1");
  d.view.saveRole(d.cx);
  const saved = (d.store.get("openshell.roles") as any[]).at(-1);
  expect(saved).toMatchObject({ id: "reviewer", name: "Reviewer", image: "ghcr.io/example/agents:1" });
  d.view.editRole(null, d.cx);
  d.view.saveRole(d.cx);
  expect(d.view.formErrors).toContain("The role needs a name.");
  expect((d.store.get("openshell.roles") as any[]).length).toBe(4);
});
