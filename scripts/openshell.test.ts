import { expect, test } from "bun:test";
import { readFile } from "node:fs/promises";

const os = await import("../defaults/mods/openshell/openshell.js");
const source = await readFile(new URL("../defaults/mods/openshell/main.js", import.meta.url), "utf8");
const preset = (id: string) => os.PRESETS.find((r: any) => r.id === id);
const [opencode, claude, codex, custom] = ["opencode", "claude", "codex", "custom"].map(preset);
const yaml = (text: string) => Bun.YAML.parse(text) as any;

// Network groups the tests use: nothing in them is about one agent.
const models = { name: "models", host: "host.openshell.internal", port: 11435, access: "read-write", binaries: ["/usr/local/bin/opencode"] };
const github = { name: "github", host: "api.github.com", port: 443, access: "read-only", binaries: ["/usr/bin/gh", "/usr/bin/git"] };
const DEV = { id: "dev", name: "Dev", rules: [models] };
const DOCS = { id: "docs", name: "Docs", rules: [github] };

test("presets are valid roles, except the images people choose, and carry no network rules", () => {
  expect(os.PRESETS.map((r: any) => r.name)).toEqual(["OpenCode", "Claude Code", "Codex", "Any agent"]);
  expect(os.roleProblems(opencode)).toEqual([]);
  expect(os.roleProblems(custom)).toEqual([]);
  for (const role of [claude, codex]) {
    expect(os.roleProblems(role)).toEqual(["Choose the image the sandbox starts from, e.g. ghcr.io/anomalyco/opencode:latest."]);
    expect(os.roleProblems({ ...role, image: "registry.example/agents:1" })).toEqual([]);
  }
  for (const role of os.PRESETS) expect(role.network).toBeUndefined();
});

test("the policy always lets programs open terminals and keeps OpenShell's defaults", () => {
  const text = os.policyYaml({ ...opencode, readOnly: ["/opt/tools/"], readWrite: ["/data", "/tmp"] }, "box", os.NONE);
  expect(text).toContain("version: 1\n");
  expect(text).toContain('  read_write:\n    - "/tmp"\n    - "/dev/null"\n    - "/dev/pts"\n    - "/data"\n');
  expect(text).toContain('    - "/var/log"\n    - "/opt/tools"\n');
  expect(text).toContain('compatibility: "hard_requirement"');
  expect(text).toContain("network_policies: {}");
  expect(os.policyYaml({ ...opencode, strict: false }, "box", os.NONE)).toContain('compatibility: "best_effort"');
});

test("a sandbox's policy gets its network group's rules, never its role's old ones", () => {
  const text = os.policyYaml({ ...opencode, network: [github] }, "box", DEV);
  expect(text).toStartWith("# Written by Herdr for the OpenShell sandbox box (role: OpenCode, network: Dev).\n");
  expect(text).toContain(
    '  models:\n    name: "models"\n    endpoints:\n      - host: "host.openshell.internal"\n        port: 11435\n' +
    '        protocol: "rest"\n        enforcement: "enforce"\n        access: "read-write"\n    binaries:\n' +
    '      - path: "/usr/local/bin/opencode"\n');
  expect(text).not.toContain("api.github.com");
  expect(yaml(text).network_policies).toEqual(os.networkPolicies(DEV.rules));
});

test("the Roles tab's preview shows only what the role decides", () => {
  const text = os.policyYaml(opencode, "<name>");
  expect(yaml(text)).toEqual(os.startupPolicy(opencode));
  expect(text).toContain("# network_policies: from the network rule picked for each sandbox");
});

test("a role or group name can't break out of the policy's comment", () => {
  const text = os.policyYaml({ ...opencode, name: "a\nversion: 2" }, "box", { ...DEV, name: "b\nnetwork_policies: {}" });
  expect(text.split("\n").filter((l: string) => l.startsWith("version"))).toEqual(["version: 1"]);
  expect(yaml(text).network_policies).toEqual(os.networkPolicies(DEV.rules));
});

test("the YAML Herdr writes reads back as the same policy, whatever its strings", () => {
  // As `openshell policy get --base -o json` gives them (0.1.8), with odd strings added.
  const policies = [
    {
      version: 1,
      filesystem_policy: { include_workdir: true, read_only: ["/bin", "/usr"], read_write: ["/tmp", "/dev/pts"] },
      landlock: { compatibility: "hard_requirement" },
      process: null,
      network_policies: {},
    },
    {
      version: 1,
      filesystem_policy: { include_workdir: false, read_only: [], read_write: ["/a b", "/quote\"d", "/colon: x", "/#hash", "/ünï", "/yes", "/null", "/123"] },
      process: { run_as_user: "sandbox", run_as_group: "sandbox" },
      future_section: { nested: [[1, 2], [], {}], "key with space": "v", true: "keyword key", "123": 4.5, flag: false },
      network_policies: os.networkPolicies([{ ...github, binaries: ["/usr/bin/x", "/usr/lib/*/bin/y"] }]),
    },
  ];
  for (const p of policies) expect(yaml(os.toYaml(p))).toEqual(p);
  expect(yaml(os.toYaml({ s: "line\nbreak\u0001" })).s).toBe("line\nbreak\u0001");
});

for (const [what, change, problem] of [
  ["a secret in the environment", { env: [["ANTHROPIC_API_KEY", "sk"]] }, "looks like a secret"],
  ["a relative folder", { readOnly: ["opt"] }, "absolute path"],
  ["a folder with ..", { readWrite: ["/sandbox/../etc"] }, "absolute path"],
  ["the whole filesystem writable", { readWrite: ["/"] }, "can't be writable"],
  ["an image with a space", { image: "a b" }, "Choose the image"],
] as const) {
  test(`roles refuse ${what}`, () => {
    const problems = os.roleProblems({ ...opencode, ...change });
    expect(problems.length).toBe(1);
    expect(problems[0]).toContain(problem);
  });
}

test("a role's old network rules don't make it invalid: network groups replaced them", () => {
  expect(os.roleProblems({ ...opencode, network: [{ name: "BAD", host: "a b" }] })).toEqual([]);
});

const rule = (change: object) => ({ name: "x", host: "a.b", port: 443, access: "full", binaries: ["/bin/x"], ...change });
for (const [what, group, problem] of [
  ["a bad host", { rules: [rule({ host: "a b" })] }, "not a host name"],
  ["a wildcard for a whole domain", { rules: [rule({ host: "*.com" })] }, "at least two names"],
  ["a bad port", { rules: [rule({ port: 0 })] }, "port"],
  ["a port that isn't a number", { rules: [rule({ port: Number("443x") })] }, "port"],
  ["an unknown access", { rules: [rule({ access: "all" })] }, "access is one of"],
  ["a rule for every program", { rules: [rule({ binaries: [] })] }, "name the programs"],
  ["a relative program", { rules: [rule({ binaries: ["claude"] })] }, "absolute path"],
  ["OpenShell's provider rule names", { rules: [rule({ name: "_provider_x" })] }, "name it with"],
  ["two rules with one name", { rules: [rule({}), rule({ host: "c.d" })] }, "two rules"],
  ["no name", { name: " " }, "needs a name"],
  ["the name of the built-in group", { name: "no network access" }, "Another network rule"],
  ["another group's name", { name: "docs" }, "Another network rule"],
  ["the built-in group's id", { id: "none" }, "needs an id"],
] as const) {
  test(`network groups refuse ${what}`, () => {
    const problems = os.networkProblems({ id: "g", name: "G", rules: [], ...group }, [DEV, DOCS]);
    expect(problems.length).toBe(1);
    expect(problems[0]).toContain(problem);
  });
}

test("network groups allow no hosts, wildcards with a domain, and the same name when it's themselves", () => {
  expect(os.networkProblems({ id: "g", name: "Offline", rules: [] })).toEqual([]);
  expect(os.networkProblems({ id: "g", name: "W", rules: [rule({ host: "*.example.com" })] })).toEqual([]);
  expect(os.networkProblems(DEV, [DEV, DOCS])).toEqual([]);
  expect(os.groupById([DEV], "none")).toBe(os.NONE);
  expect(os.groupById([DEV], "dev")).toBe(DEV);
  expect(os.groupById([DEV], "gone")).toBeNull();
  expect([os.NONE, DEV, { rules: [models, github] }].map(os.hosts)).toEqual(["deny all", "1 host", "2 hosts"]);
});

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

test("sandbox list and what each phase allows: network rules on any running sandbox", () => {
  const out = JSON.stringify({ sandboxes: [{ name: "box", id: "2adf", phase: "Ready", current_policy_version: 2, labels: { "herdr-app": "true", "herdr-app-role": "claude" }, created_at: "now" }] });
  expect(os.parseSandboxes(out)).toEqual([{ name: "box", phase: "Ready", role: "claude", created: "now", id: "2adf", version: 2 }]);
  expect(os.parseSandboxes("not json")).toBeNull();
  expect(os.actions("Ready", "connected")).toEqual(["open", "network", "stop", "delete"]);
  expect(os.actions("Ready", undefined)).toEqual(["connect", "network", "stop", "delete"]);
  expect(os.actions("Stopped", "unreachable")).toEqual(["start", "delete"]);
  expect(os.actions("Provisioning", null)).toEqual([]);
  expect(os.actions("Error", null)).toEqual(["delete"]);
});

// A base policy as OpenShell 0.1.8 has one, with sections Herdr never writes.
const live = () => ({
  version: 1,
  filesystem_policy: { include_workdir: true, read_only: ["/bin", "/usr", "/opt/openshell-only"], read_write: ["/tmp", "/dev/pts", "/data"] },
  landlock: { compatibility: "best_effort" },
  process: { run_as_user: "sandbox", run_as_group: "sandbox" },
  future_section: { kept: [1, { deep: true }] },
  network_policies: os.networkPolicies([github]),
});

test("a group's rules replace only the network rules, and nothing else of the policy", () => {
  const base = live();
  const next = os.withNetworkRules(base, DEV.rules);
  const { network_policies, ...rest } = next;
  const { network_policies: _old, ...before } = base;
  expect(rest).toEqual(before);
  for (const k of Object.keys(before)) expect((rest as any)[k]).toBe((before as any)[k]);
  expect(Object.keys(next)).toEqual(Object.keys(base));
  expect(network_policies).toEqual(os.networkPolicies(DEV.rules));
  expect(base).toEqual(live());
  expect(os.withNetworkRules(base, []).network_policies).toEqual({});
});

test("rules OpenShell keeps for providers stay, whatever the group", () => {
  const provider = { name: "gh", endpoints: [{ host: "github.com", port: 443 }], binaries: [{ path: "/usr/bin/git" }] };
  const base = { ...live(), network_policies: { _provider_gh: provider, mine: os.networkPolicies([github]).github } };
  expect(os.withNetworkRules(base, DEV.rules).network_policies).toEqual({ _provider_gh: provider, ...os.networkPolicies(DEV.rules) });
  // In the effective policy and not in the base: providers'.
  const full = { network_policies: { ...base.network_policies, composed: provider } };
  expect(os.providerRules(full, { network_policies: { mine: {} } })).toEqual({ _provider_gh: provider, composed: provider });
  expect(os.providerRules({}, base)).toEqual({});
});

test("comparing network rules ignores order and providers, and sees any change in what they allow", () => {
  const ours = os.networkPolicies([models, github]);
  const reordered = Object.fromEntries(Object.entries(ours).reverse().map(([k, v]: any) => [k, { binaries: [...v.binaries].reverse(), endpoints: v.endpoints, name: v.name }]));
  expect(os.sameNetwork(reordered, [models, github])).toBe(true);
  expect(os.sameNetwork({ ...ours, _provider_x: {} }, [models, github])).toBe(true);
  expect(os.sameNetwork(ours, [models])).toBe(false);
  expect(os.sameNetwork(ours, [models, { ...github, access: "full" }])).toBe(false);
  expect(os.sameNetwork(ours, [models, { ...github, port: 8443 }])).toBe(false);
  expect(os.sameNetwork(ours, [models, { ...github, binaries: ["/usr/bin/gh"] }])).toBe(false);
  expect(os.sameNetwork({}, [])).toBe(true);
  expect(os.sameRules([github], [{ ...github }])).toBe(true);
  expect(os.sameSettings(live(), { ...live(), network_policies: {} })).toBe(true);
  expect(os.sameSettings({ ...live(), process: null }, (({ process, ...p }) => p)(live()))).toBe(true);
  expect(os.sameSettings(live(), (({ process, ...p }) => p)(live()))).toBe(false);
  expect(os.sameSettings({ a: null }, {})).toBe(true);
  expect(os.sameSettings(live(), { ...live(), landlock: { compatibility: "hard_requirement" } })).toBe(false);
});

test("policies and revisions as OpenShell 0.1.8 prints them", () => {
  const got = JSON.stringify({ active_version: 2, config_revision: 5041573595209586992, hash: "d93b", policy: live(), policy_source: "sandbox", status: "effective", version: 2 });
  expect(os.parsePolicy(got)).toEqual({ version: 2, hash: "d93b", status: "effective", loaded: false, error: "", policy: live() });
  expect(os.parsePolicy("{}")).toBeNull();
  expect(os.parsePolicy("Error: × sandbox not found")).toBeNull();
  const list = JSON.stringify({ next_page_token: "", revisions: [
    { created_at_ms: 1, hash: "11d3", loaded_at_ms: 2, sandbox: "box", scope: "sandbox", status: "superseded", version: 1 },
    { created_at_ms: 3, hash: "aa", sandbox: "box", scope: "sandbox", status: "failed", version: 3, load_error: "landlock cannot change" },
    { created_at_ms: 2, hash: "d93b", loaded_at_ms: 4, sandbox: "box", scope: "sandbox", status: "loaded", version: 2 },
  ] });
  expect(os.parseRevisions(list)).toEqual([
    { version: 3, status: "failed", error: "landlock cannot change" },
    { version: 2, status: "loaded", error: "" },
    { version: 1, status: "superseded", error: "" },
  ]);
  expect(os.parseRevisions("nope")).toBeNull();
  expect(os.applyArgs("box", "/h/p.yaml")).toEqual(["policy", "set", "box", "--policy", "/h/p.yaml", "--wait", "--timeout", "60"]);
});

test("the rules roles used to carry become groups, and sandboxes keep the rules they have", () => {
  const roles = [
    { ...claude, id: "claude-code", name: "Claude Code", network: [models] },
    { ...opencode, network: [] },
    { ...codex, name: "Codex", network: [models] }, // the same rules: one group
  ];
  const made = {
    a: { ...roles[0] },
    b: { ...opencode, network: [] },
    c: { ...custom, name: "Old", network: [github] }, // rules no saved role has any more
    d: { ...custom },
  };
  const { groups, assigned } = os.migrateNetworks(roles, made);
  expect(groups).toEqual([
    { id: "claude-code-network", name: "Claude Code network", rules: [models] },
    { id: "old-network", name: "Old network", rules: [github] },
  ]);
  expect(assigned).toEqual({
    a: { id: "claude-code-network", name: "Claude Code network", rules: [models] },
    b: { id: "none", name: "No network access", rules: [] },
    c: { id: "old-network", name: "Old network", rules: [github] },
    d: { id: "none", name: "No network access", rules: [] },
  });
  expect(os.migrateNetworks(undefined, undefined)).toEqual({ groups: [], assigned: {} });
  // Same names get a number, ids never clash with the built-in group.
  const twice = os.migrateNetworks([{ name: "X", network: [models] }, { name: "X", network: [github] }], {});
  expect(twice.groups.map((g: any) => [g.id, g.name])).toEqual([["x-network", "X network"], ["x-network-2", "X network 2"]]);
});

test("a sandbox's row says which group it has, and when that isn't what runs", () => {
  const a = { id: "dev", name: "Dev", rules: [models], version: 3 };
  expect(os.networkNote(a, [DEV], 3)).toEqual({ text: "Network: Dev", warn: false });
  expect(os.networkNote(a, [{ ...DEV, name: "Renamed" }], 3)).toEqual({ text: "Network: Renamed", warn: false });
  expect(os.networkNote(a, [{ ...DEV, rules: [github] }], 3)).toEqual({ text: "Network: Dev (edited since applied)", warn: true });
  expect(os.networkNote(a, [], 3)).toEqual({ text: "Network: Dev (rule deleted)", warn: true });
  expect(os.networkNote(a, [DEV], 5)).toEqual({ text: "Network: Dev (policy changed outside Herdr: v5)", warn: true });
  expect(os.networkNote({ ...a, version: undefined }, [DEV], 5).warn).toBe(false);
  expect(os.networkNote({ id: "none", name: "No network access", rules: [] }, [], 1)).toEqual({ text: "Network: No network access", warn: false });
  expect(os.networkNote({ ...a, pending: { ...DOCS, since: 3 } }, [DEV], 3)).toEqual({ text: "Network: waiting for OpenShell to load Docs", warn: true });
  expect(os.networkNote(undefined, [DEV], 3)).toEqual({ text: "Network: not set by Herdr", warn: false });
});

// The dialog, with Herdr stubbed and a gateway that keeps each sandbox's
// policy and revisions as OpenShell does: `policy set` loads a whole policy,
// and a running sandbox refuses one whose startup sections differ.
type Box = { id: string; version: number; base: any; revisions: any[] };
// As OpenShell 0.1.8: a revision's hash is of its content (the same policy sent
// twice gets two versions, one hash), and `policy set` names the revision it made
// on stderr before waiting.
const hashOf = (policy: any) => new Bun.CryptoHasher("sha256").update(os.canonical(policy)).digest("hex");
const submitted = (version: number, policy: any) => `✓ Policy version ${version} submitted (hash: ${hashOf(policy).slice(0, 12)})`;
const revisionInfo = ({ policy, loaded_at_ms, ...r }: any) => ({
  ...r, sandbox: "box", scope: "sandbox", hash: r.hash ?? hashOf(policy),
  loaded_at_ms: loaded_at_ms !== undefined ? loaded_at_ms : ["loaded", "superseded"].includes(r.status) ? 1 : null,
});
function dialog(opts: {
  phases?: string[]; agents?: any[]; openshell?: (args: string[]) => any; noticed?: number; checking?: boolean;
  store?: Record<string, unknown>; providers?: Record<string, unknown>; set?: (box: Box, sent: any) => any;
  herd?: any[];
} = {}) {
  const calls: any[] = [];
  const files = new Map<string, string>();
  const store = new Map<string, unknown>(Object.entries(opts.store ?? {}));
  const phases = [...(opts.phases ?? ["Provisioning", "Ready"])];
  const boxes = new Map<string, Box>();
  let ids = 0;
  let sandboxes: any[] = [];
  let machines: any[] = [];
  let spaceList: any[] = [];
  // A core with a herd lists its devices too: name~key when an SSH machine has the name.
  const listed = () => [...machines, ...(opts.herd ?? []).map((d) => ({
    ...d, network: true, name: machines.some((m) => m.name === d.name) ? `${d.name}~${d.key.slice(0, 4)}` : d.name,
  }))];
  // The app notices a machine only some time after hc added it, then loads its layout.
  let ticks = 0;
  const appMachines = () => [{ name: null, layout: "ready" }, ...(ticks < (opts.noticed ?? 2) - 1 ? [] : listed().map((m) => ({ name: m.name, layout: ticks < (opts.noticed ?? 2) ? "loading" : "ready" })))];
  const tasks: Promise<unknown>[] = [];
  const filesAtAdd: string[] = []; // what was written before hc connects
  const ok = (stdout = "") => ({ code: 0, stdout, stderr: "" });
  const refused = (code: number, kind: string, message: string) => ({ code, stdout: "", stderr: JSON.stringify({ error: { kind, message } }) });
  // Core's `machine add` and `machine rm` with a herd: a device's name is taken, and rm
  // takes a device out of the herd by its name or key, unless --ssh says SSH machines only.
  const herdCore = (args: string[], herd: any[]) => {
    const name = args[1] === "add" ? args[3] : args.at(-1)!;
    if (args[1] === "add") {
      if (listed().some((m) => m.name === name)) return refused(1, "name_taken", `"${name}" is already a machine here`);
      machines = [...machines, { name, state: "connected" }];
      ticks = 0;
    }
    if (args[1] === "rm") {
      const own = machines.some((m) => m.name === name);
      const device = args.includes("--ssh") ? undefined : herd.find((d) => d.name === name || d.key === name);
      if (own && device) return refused(6, "invalid_params", `"${name}" matches both an SSH machine and a network device`);
      if (!own && !device) return refused(4, "machine_unknown", `unknown machine "${name}"`);
      if (own) machines = machines.filter((m) => m.name !== name);
      else herd.splice(herd.indexOf(device), 1);
    }
    return ok(JSON.stringify({ machines: listed() }));
  };
  const STARTUP = ["version", "filesystem_policy", "landlock", "process"];
  const policyCommand = (args: string[]) => {
    const box = boxes.get(args[2]);
    if (!box) return { code: 1, stdout: "", stderr: `Error: × sandbox ${args[2]} not found` };
    if (args[1] === "get" && args.includes("--rev")) {
      const rev = box.revisions.find((r) => r.version === Number(args[args.indexOf("--rev") + 1]));
      if (!rev) return { code: 1, stdout: "", stderr: "Error: × revision not found" };
      return ok(JSON.stringify({ ...revisionInfo(rev), active_version: box.version, policy: rev.policy }));
    }
    if (args[1] === "get") {
      const policy = args.includes("--full") ? { ...box.base, network_policies: { ...box.base.network_policies, ...opts.providers } } : box.base;
      return ok(JSON.stringify({ active_version: box.version, version: box.version, hash: hashOf(box.base), policy, status: "effective", policy_source: "sandbox" }));
    }
    if (args[1] === "list") return ok(JSON.stringify({ next_page_token: "", revisions: [...box.revisions].reverse().map(revisionInfo) }));
    if (args[1] === "set") {
      const sent = yaml(files.get(args[args.indexOf("--policy") + 1])!);
      const answer = opts.set?.(box, sent);
      if (answer) return answer;
      const version = box.revisions.length + 1;
      // OpenShell 0.1.8 refuses a changed startup section at once, before any revision.
      if (STARTUP.some((k) => !Bun.deepEquals(sent[k] ?? null, box.base[k] ?? null))) {
        return { code: 1, stdout: "", stderr: `Error: × code: 'Client specified an invalid argument', message: "filesystem_policy can't change on a running sandbox"` };
      }
      for (const r of box.revisions) if (r.status === "loaded") r.status = "superseded";
      box.revisions.push({ version, status: "loaded", loaded_at_ms: 1, policy: sent });
      Object.assign(box, { version, base: sent });
      return { code: 0, stdout: `✓ Policy version ${version} loaded (active version: ${version})`, stderr: submitted(version, sent) };
    }
    return null;
  };
  const state = () => ({ on() {}, focus() {}, set_value() {}, release() {}, value: () => "" });
  const values = {
    View: class {}, div() {}, svg() {}, v_flex() {}, h_flex() {}, TextView: {},
    InputState: { new: (o: any) => ({ ...state(), v: o?.value ?? "", value() { return this.v; }, set_value(v: string) { this.v = v; } }) },
    TextareaState: { new: (o: any) => ({ ...state(), value: () => o?.value ?? "" }) }, Input: {}, Textarea: {},
    appHome: () => "/h", theme: () => ({}), props: () => ({ overlay: "o1" }), checking: () => opts.checking ?? false,
    closeOverlay: (id: string) => calls.push(["closeOverlay", id]),
    notify: (n: any) => calls.push(["notify", n.title]),
    run: (name: string, args: any) => {
      const ready = name !== "space.new" || appMachines().some((m) => m.name === args.machine && m.layout === "ready");
      calls.push(ready ? ["run", name, args] : ["failed", name, args]);
    },
    machines: appMachines,
    spaces: () => spaceList,
    // Herdr's shared() is null, never undefined, for a key nobody set.
    shared: (k: string) => store.get(k) ?? null, setShared: (k: string, v: unknown) => store.set(k, v),
    readTextFile: async (p: string) => files.get(p) ?? null,
    writeTextFile: async (p: string, text: string) => { files.set(p, text); return null; },
    knownAgents: async () => opts.agents ?? [{ key: "opencode", run: ["opencode"], installed: true }],
    exec: async (cmd: string, args: string[]) => {
      calls.push([cmd, ...args]);
      if (cmd !== "openshell") return ok();
      const answer = opts.openshell?.(args);
      if (answer) return answer;
      if (args[0] === "status") return ok("Status: Connected\nVersion: 0.1.8\n");
      if (args[0] === "policy") return policyCommand(args) ?? ok();
      if (args[1] === "create") {
        const policy = yaml(files.get(args[args.indexOf("--policy") + 1])!);
        boxes.set(args[3], { id: `sb-${++ids}`, version: 1, base: policy, revisions: [{ version: 1, status: "loaded", policy }] });
        sandboxes = [...sandboxes.filter((s) => s.name !== args[3]), { name: args[3], phase: phases.shift() ?? "Ready", labels: { "herdr-app-role": "opencode" } }];
        return ok();
      }
      if (args[1] === "list") {
        if (sandboxes.length && phases.length) sandboxes.at(-1).phase = phases.shift();
        return ok(JSON.stringify({ sandboxes: sandboxes.map((s) => ({ ...s, id: boxes.get(s.name)?.id, current_policy_version: boxes.get(s.name)?.version })) }));
      }
      if (args[1] === "ssh-config") return ok(`Host openshell-${args[2]}.default\n  User sandbox\n`);
      if (args[1] === "delete") { sandboxes = sandboxes.filter((s) => s.name !== args[2]); boxes.delete(args[2]); return ok(); }
      return ok();
    },
    hc: async (args: string[]) => {
      calls.push(["hc", ...args]);
      if (args[1] === "add") filesAtAdd.push(...files.keys());
      if (opts.herd) return herdCore(args, opts.herd);
      // Released cores (0.1.23) have no herd, and refuse an option they don't know.
      if (args.includes("--ssh")) return refused(2, "usage", "unexpected argument '--ssh' found tip: to pass '--ssh' as a value, use '-- --ssh'");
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
  const make = async (name = "box") => {
    await settle();
    view.nameInput.set_value(name);
    view.create(cx);
    await settle();
    expect(view.createError).toBeNull();
  };
  return { view, cx, calls, files, filesAtAdd, store, boxes, settle, make, hc: (...args: string[]) => values.hc(args), setSpaces: (s: any[]) => { spaceList = s; } };
}

const groups = { "openshell.networks": [DEV, DOCS] };

test("create writes the policy, makes the sandbox, connects Herdr and opens the agent", async () => {
  const d = dialog();
  await d.make();
  expect(d.files.get("/h/openshell/box/policy.yaml")).toContain('- "/dev/pts"');
  expect(d.files.get("/h/openshell/box/ssh_config")).toContain("Host openshell-box.default");
  expect(d.calls).toContainEqual(["openshell", ...os.createArgs("box", opencode, "/h/openshell/box/policy.yaml")]);
  expect(d.files.get("/h/openshell/box/connect")).toBe(os.connectScript("/h/openshell/box/ssh_config", "openshell-box.default"));
  expect(d.filesAtAdd).toEqual(["/h/openshell/box/policy.yaml", "/h/openshell/box/ssh_config", "/h/openshell/box/connect"]);
  expect(d.calls).toContainEqual(["hc", "machine", "add", "--name", "box", "--install", "--via", "sh /h/openshell/box/connect", "--json"]);
  expect(d.calls).toContainEqual(["run", "space.new", { name: "box", machine: "box", folder: "/sandbox", argv: ["opencode"] }]);
  expect((d.store.get("openshell.sandboxes") as any).box.id).toBe("opencode");
});

test("a new sandbox reaches no host until someone picks a group", async () => {
  const d = dialog({ store: groups });
  expect(d.view.networkId).toBe("none");
  await d.make();
  expect(yaml(d.files.get("/h/openshell/box/policy.yaml")!).network_policies).toEqual({});
  expect((d.store.get("openshell.sandbox-networks") as any).box).toEqual({ id: "none", name: "No network access", rules: [], version: 1 });
});

test("create uses the network group picked in its list, with the role's folders", async () => {
  const d = dialog({ store: { ...groups, "openshell.roles": [{ ...opencode, readWrite: ["/data"] }, custom] } });
  d.view.networkId = "dev";
  await d.make();
  const policy = yaml(d.files.get("/h/openshell/box/policy.yaml")!);
  expect(policy.network_policies).toEqual(os.networkPolicies(DEV.rules));
  expect(policy.filesystem_policy.read_write).toContain("/data");
  expect(d.calls).toContainEqual(["openshell", ...os.createArgs("box", { ...opencode, readWrite: ["/data"] }, "/h/openshell/box/policy.yaml")]);
  expect((d.store.get("openshell.sandbox-networks") as any).box).toEqual({ id: "dev", name: "Dev", rules: [models], version: 1 });
  // The same group, on another sandbox made from another role.
  d.view.roleId = "custom";
  await d.make("box2");
  expect(yaml(d.files.get("/h/openshell/box2/policy.yaml")!).network_policies).toEqual(os.networkPolicies(DEV.rules));
  expect((d.store.get("openshell.sandbox-networks") as any).box2.id).toBe("dev");
});

test("an invalid network group stops create before anything runs", async () => {
  const d = dialog({ store: { "openshell.networks": [{ id: "bad", name: "Bad", rules: [rule({ host: "a b" })] }] } });
  await d.settle();
  const before = d.calls.length;
  d.view.networkId = "bad";
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  expect(d.view.createError).toContain("Network Bad: Network x: a b is not a host name.");
  await d.settle();
  expect(d.calls.slice(before).some((c) => c[0] === "openshell" && c[2] === "create")).toBe(false);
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
  await d.make();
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
  const opened = async (noticed?: number) => {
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
  const d = await opened();
  expect(d.calls).toContainEqual(["run", "space.new", { name: "box", machine: "box", folder: "/sandbox", argv: ["opencode"] }]);
  expect(d.calls).toContainEqual(["closeOverlay", "o1"]);
  const stuck = await opened(Infinity);
  expect(stuck.calls.some((c) => c[1] === "space.new" || c[0] === "closeOverlay")).toBe(false);
  expect(stuck.view.errors.box).toContain("still loading box");
});

// Closing the dialog ends its tasks, while a program it started runs on:
// what Herdr needs later has to be done before the slow ones.
const never = new Promise(() => {});

test("closing the dialog while OpenShell makes the sandbox keeps its role and network group", async () => {
  const d = dialog({ store: groups, openshell: (args) => args[1] === "create" ? never : null });
  d.view.networkId = "docs";
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  while (!d.calls.some((c) => c[2] === "create")) await Promise.resolve();
  expect((d.store.get("openshell.sandboxes") as any)?.box?.id).toBe("opencode");
  expect((d.store.get("openshell.sandbox-networks") as any)?.box?.id).toBe("docs");
});

test("a sandbox OpenShell refuses to make leaves no role or network group behind", async () => {
  const d = dialog({ openshell: (args) => args[1] === "create" ? { code: 1, stdout: "", stderr: "Error: × already exists" } : null });
  await d.settle();
  d.view.nameInput.set_value("box");
  d.view.create(d.cx);
  await d.settle();
  expect(d.view.createError).toBe("OpenShell didn't create box: already exists");
  expect(d.store.get("openshell.sandboxes")).toEqual({});
  expect(d.store.get("openshell.sandbox-networks")).toEqual({});
});

test("closing the dialog while OpenShell deletes the sandbox leaves no machine", async () => {
  const d = dialog({ openshell: (args) => args[1] === "delete" ? never : null });
  await d.make();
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
  await d.make();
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

test("delete asks once, then removes the spaces, sandbox, machine, files and network group record", async () => {
  const d = dialog();
  await d.make();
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
  expect((d.store.get("openshell.sandbox-networks") as any).box).toBeUndefined();
});

// A sandbox and a device in the person's herd, both named box. A connected sandbox
// has its own machine in Herdr; Core then lists the device as box~ab12.
const DEVICE = { name: "box", key: "ab12cd34", state: "connected" };
async function twins(connected: boolean, device = DEVICE) {
  const herd: any[] = [];
  const d = dialog({ herd });
  await d.make();
  if (!connected) await d.hc("machine", "rm", "--ssh", "box");
  herd.push(device);
  await d.view.refresh();
  d.calls.length = 0;
  const press = async (what: string) => { d.view.act("box", what, d.cx); await d.settle(); };
  return { ...d, herd, press };
}

for (const connected of [false, true]) {
  test(`deleting a sandbox leaves a herd device of its name, ${connected ? "and takes only its own machine" : "also when the sandbox isn't connected"}`, async () => {
    const d = await twins(connected);
    d.setSpaces([{ id: "on-device", machine: connected ? "box~ab12" : "box" }, ...(connected ? [{ id: "on-sandbox", machine: "box" }] : [])]);
    await d.press("delete");
    await d.press("delete");
    expect(d.view.errors.box).toBeUndefined();
    expect(d.boxes.has("box")).toBe(false);
    expect(d.herd).toEqual([DEVICE]);
    expect(d.view.machines).toEqual([{ ...DEVICE, network: true }]);
    expect(d.calls.filter((c) => c[1] === "space.close").map((c) => c[2].id)).toEqual(connected ? ["on-sandbox"] : []);
  });
}

test("deleting a sandbox never removes the herd device that got its machine's name meanwhile", async () => {
  const d = await twins(true);
  await d.hc("machine", "rm", "--ssh", "box"); // elsewhere, since the dialog last looked
  await d.press("delete");
  await d.press("delete");
  expect(d.boxes.has("box")).toBe(false);
  expect(d.herd).toEqual([DEVICE]);
});

test("a sandbox is never shown, opened or connected as the herd device of its name", async () => {
  for (const state of ["connected", "unreachable"]) {
    const device = { ...DEVICE, state };
    const d = await twins(false, device);
    expect(os.actions("Ready", d.view.machine("box")?.state ?? null)).toContain("connect");
    await d.press("connect");
    expect(d.view.errors.box).toBe('Herdr couldn\'t reach box: "box" is already a machine here');
    expect(d.herd).toEqual([device]);
    expect(os.nameProblem("box", [], d.view.machines)).toBe("Herdr already has a machine named box.");
  }
});

test("Connect keeps a sandbox's machine when a herd device would take its name", async () => {
  const d = await twins(true);
  await d.press("connect");
  expect(d.view.machine("box")).toEqual({ name: "box", state: "connected" });
  expect(d.herd).toEqual([DEVICE]);
});

test("removing the herd device itself works as before, and leaves the sandbox, its machine and its records", async () => {
  const d = await twins(true);
  const records = JSON.stringify([...d.store]);
  expect((await d.hc("machine", "rm", DEVICE.key)).code).toBe(0); // as Settings does
  await d.view.refresh();
  expect(d.herd).toEqual([]);
  expect(d.boxes.has("box")).toBe(true);
  expect(d.view.machines).toEqual([{ name: "box", state: "connected" }]);
  expect(JSON.stringify([...d.store])).toBe(records);
  await d.press("delete");
  await d.press("delete");
  expect(d.boxes.has("box")).toBe(false);
  expect(d.view.machines).toEqual([]);
});

test("saving a role checks it and keeps it for every mod copy, without network rules", async () => {
  const d = dialog();
  await d.settle();
  d.view.editRole(null, d.cx);
  d.view.form.name.set_value("Reviewer");
  d.view.form.image.set_value("ghcr.io/example/agents:1");
  d.view.saveRole(d.cx);
  const saved = (d.store.get("openshell.roles") as any[]).at(-1);
  expect(saved).toMatchObject({ id: "reviewer", name: "Reviewer", image: "ghcr.io/example/agents:1" });
  expect(saved.network).toBeUndefined();
  d.view.editRole(null, d.cx);
  d.view.saveRole(d.cx);
  expect(d.view.formErrors).toContain("The role needs a name.");
  expect((d.store.get("openshell.roles") as any[]).length).toBe(os.PRESETS.length + 1);
});

// The Network rules tab's form, filled as a person would.
function fill(d: ReturnType<typeof dialog>, name: string, rules: any[]) {
  d.view.net.name.set_value(name);
  for (const r of d.view.net.rules) d.view.releaseRule(r);
  d.view.net.rules = rules.map((r) => {
    const row = d.view.rule({});
    row.name.set_value(r.name); row.host.set_value(r.host); row.port.set_value(String(r.port)); row.binaries.set_value(r.binaries.join(" "));
    row.access = r.access;
    return row;
  });
}

test("network groups are made, edited and kept for every mod copy", async () => {
  const d = dialog();
  await d.settle();
  expect(d.store.get("openshell.networks")).toEqual([]);
  d.view.editNetwork(null, d.cx);
  fill(d, "Model APIs", [models, github]);
  d.view.saveNetwork(d.cx);
  expect(d.view.netErrors).toEqual([]);
  expect(d.store.get("openshell.networks")).toEqual([{ id: "model-apis", name: "Model APIs", rules: [models, github] }]);
  // Editing keeps its id, so sandboxes using it still point at it.
  fill(d, "Models only", [models]);
  d.view.saveNetwork(d.cx);
  expect(d.store.get("openshell.networks")).toEqual([{ id: "model-apis", name: "Models only", rules: [models] }]);
  // A second group, and an id that never is the built-in one's.
  d.view.editNetwork(null, d.cx);
  fill(d, "None", []);
  d.view.saveNetwork(d.cx);
  expect((d.store.get("openshell.networks") as any[]).map((g) => g.id)).toEqual(["model-apis", "none-2"]);
});

test("an invalid network group is not saved and says why", async () => {
  const d = dialog({ store: groups });
  await d.settle();
  d.view.editNetwork(null, d.cx);
  fill(d, "Dev", [{ ...models, port: "x" }, { ...github, host: "*.com" }]);
  d.view.saveNetwork(d.cx);
  expect(d.view.netErrors).toEqual([
    "Another network rule is called Dev.",
    "Network models: the port must be 1-65535.",
    "Network github: a wildcard needs at least two names after it, like *.example.com.",
  ]);
  expect(d.store.get("openshell.networks")).toEqual([DEV, DOCS]);
});

test("deleting a group sandboxes use asks first, and they keep their rules", async () => {
  const d = dialog({ store: groups });
  d.view.networkId = "dev";
  await d.make();
  d.view.editNetwork(DEV, d.cx);
  d.view.deleteNetwork(d.cx);
  expect(d.view.netConfirm).toBe(true);
  expect(d.store.get("openshell.networks")).toEqual([DEV, DOCS]);
  d.view.deleteNetwork(d.cx);
  expect(d.store.get("openshell.networks")).toEqual([DOCS]);
  expect(d.view.networkId).toBe("none");
  expect(d.view.net.id).toBe("docs");
  const a = (d.store.get("openshell.sandbox-networks") as any).box;
  expect(a).toMatchObject({ id: "dev", rules: [models] });
  expect(os.networkNote(a, [DOCS], 1)).toEqual({ text: "Network: Dev (rule deleted)", warn: true });
  // One nobody uses goes at once.
  d.view.deleteNetwork(d.cx);
  expect(d.store.get("openshell.networks")).toEqual([]);
});

// What may run while a running sandbox gets another network group: OpenShell's
// policy commands, and the dialog's refresh. Nothing that makes, removes,
// restarts or reconnects a sandbox.
const reprovisions = (c: any[]) =>
  (c[0] === "openshell" && c[1] === "sandbox" && c[2] !== "list") ||
  (c[0] === "openshell" && c[1] === "policy" && c.includes("--global")) ||
  (c[0] === "hc" && c[1] === "machine" && c[2] !== "ls") ||
  c[0] === "run";

async function applied(d: ReturnType<typeof dialog>, group: string, name = "box") {
  if (d.view.picking !== name) d.view.act(name, "network", d.cx);
  expect(d.view.picking).toBe(name);
  d.view.netPick[name] = group;
  d.calls.length = 0;
  d.view.act(name, "apply", d.cx);
  await d.settle();
  return d.calls;
}

test("Apply network rules shows the groups with the sandbox's own one picked", async () => {
  const d = dialog({ store: groups });
  d.view.networkId = "docs";
  await d.make();
  d.view.act("box", "network", d.cx);
  expect(d.view.picking).toBe("box");
  expect(d.view.netPick.box).toBe("docs");
  d.view.act("box", "network", d.cx);
  expect(d.view.picking).toBeNull();
});

test("a running sandbox gets another network group without being recreated", async () => {
  const d = dialog({ store: groups });
  d.view.networkId = "docs";
  await d.make();
  const box = d.boxes.get("box")!;
  const calls = await applied(d, "dev");
  expect(d.view.errors.box).toBeUndefined();
  expect(d.view.notes.box).toEqual({ text: "Dev is loaded on box (policy v2). Folders, Landlock, providers' rules and the running sandbox are unchanged.", warn: false });
  expect(calls.filter(reprovisions)).toEqual([]);
  expect(calls).toContainEqual(["openshell", "policy", "get", "box", "--base", "-o", "json"]);
  expect(calls).toContainEqual(["openshell", ...os.applyArgs("box", "/h/openshell/box/network-policy.yaml")]);
  expect(d.boxes.get("box")).toBe(box);
  expect(box).toMatchObject({ id: "sb-1", version: 2 });
  expect(box.base.network_policies).toEqual(os.networkPolicies(DEV.rules));
  expect((d.store.get("openshell.sandbox-networks") as any).box).toEqual({ id: "dev", name: "Dev", rules: [models], version: 2 });
  expect(d.view.picking).toBeNull();
  // And back, as often as people like.
  await applied(d, "none");
  expect(box).toMatchObject({ id: "sb-1", version: 3 });
  expect(box.base.network_policies).toEqual({});
});

test("only network_policies change: OpenShell's folders, Landlock, process and other sections stay", async () => {
  const d = dialog({ store: groups });
  await d.make();
  const box = d.boxes.get("box")!;
  // What OpenShell has, not what Herdr wrote: a role edited since, sections Herdr never writes.
  box.base = { ...live(), network_policies: {} };
  d.store.set("openshell.roles", [{ ...opencode, readWrite: ["/changed"], strict: true }, custom]);
  await applied(d, "dev");
  expect(d.view.errors.box).toBeUndefined();
  const sent = yaml(d.files.get("/h/openshell/box/network-policy.yaml")!);
  expect(sent).toEqual({ ...live(), network_policies: os.networkPolicies(DEV.rules) });
  expect(JSON.stringify(sent)).not.toContain("/changed");
  expect(box.base).toEqual(sent);
});

test("the rules providers add are never sent, and are still there afterwards", async () => {
  const provider = { name: "github", endpoints: [{ host: "github.com", port: 443, access: "full" }], binaries: [{ path: "/usr/bin/git" }] };
  const d = dialog({ store: groups, providers: { _provider_github: provider } });
  await d.make();
  const calls = await applied(d, "dev");
  expect(calls).toContainEqual(["openshell", "policy", "get", "box", "--full", "-o", "json"]);
  expect(d.files.get("/h/openshell/box/network-policy.yaml")).not.toContain("_provider_");
  expect(d.view.notes.box.warn).toBe(false);
});

test("a group the sandbox already runs loads nothing", async () => {
  const d = dialog({ store: groups });
  d.view.networkId = "dev";
  await d.make();
  const calls = await applied(d, "dev");
  expect(calls.some((c) => c[2] === "set")).toBe(false);
  expect(d.view.notes.box.text).toBe("box already has Dev's rules (policy v1): nothing to load.");
  expect(d.boxes.get("box")!.version).toBe(1);
});

test("a policy OpenShell refuses says why, and the sandbox keeps its group", async () => {
  const d = dialog({ store: groups, set: (box, sent) => {
    box.revisions.push({ version: 2, status: "failed", load_error: "network_policies.models: binary path not found", policy: sent });
    return { code: 1, stdout: "", stderr: "Error: × revision 2 was rejected" };
  } });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  expect(d.view.errors.box).toBe("OpenShell refused Dev (policy v2): network_policies.models: binary path not found. box keeps its previous rules.");
  expect(d.view.notes.box).toBeUndefined();
  expect((d.store.get("openshell.sandbox-networks") as any).box.id).toBe("docs");
  expect(d.boxes.get("box")!.base.network_policies).toEqual(os.networkPolicies(DOCS.rules));
});

test("an OpenShell that would refuse a changed startup section never sees one", async () => {
  // The gateway refuses any change outside network_policies, as a running sandbox does.
  const d = dialog({ store: groups });
  await d.make();
  d.boxes.get("box")!.base.landlock = { compatibility: "best_effort" };
  await applied(d, "dev");
  expect(d.view.errors.box).toBeUndefined();
  expect(d.boxes.get("box")!.revisions.map((r) => r.status)).toEqual(["superseded", "loaded"]);
});

test("a command that fails before any revision says what OpenShell said", async () => {
  const d = dialog({ store: groups, set: () => ({ code: 2, stdout: "", stderr: "Error: × policy is locked by a global policy" }) });
  await d.make();
  await applied(d, "dev");
  expect(d.view.errors.box).toBe("OpenShell refused Dev: policy is locked by a global policy. box keeps its previous rules.");
});

test("without OpenShell's current policy, nothing is sent", async () => {
  const d = dialog({ store: groups, openshell: (args) => args[0] === "policy" && args[1] === "get" ? { code: 1, stdout: "", stderr: "Error: × permission denied" } : null });
  await d.make();
  const calls = await applied(d, "dev");
  expect(d.view.errors.box).toBe("OpenShell didn't give box's current policy, so nothing changed: permission denied");
  expect(calls.some((c) => c[2] === "set")).toBe(false);
  const hangs = dialog({ store: groups, openshell: (args) => args[0] === "policy" && args[3] === "--base" ? Promise.reject(new Error("`herdr.exec`: openshell took longer than 30 s and was stopped")) : null });
  await hangs.make();
  expect((await applied(hangs, "dev")).some((c) => c[2] === "set")).toBe(false);
  expect(hangs.view.errors.box).toContain("so nothing changed: openshell took longer than 30 s");
});

test("success is what the sandbox runs afterwards, not what OpenShell answered", async () => {
  const d = dialog({ store: groups, set: () => ({ code: 0, stdout: "", stderr: "" }) });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  expect(d.view.errors.box).toContain("doesn't have Dev's rules");
  expect((d.store.get("openshell.sandbox-networks") as any).box.id).toBe("docs");
});

test("a wait that runs out keeps the old group until OpenShell loads the new one", async () => {
  let late: any;
  const d = dialog({ store: groups, set: (box, sent) => { late = () => { box.revisions.push({ version: 2, status: "loaded", policy: sent }); Object.assign(box, { version: 2, base: sent }); }; return { code: 124, stdout: "", stderr: "Error: × timed out waiting for the sandbox" }; } });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  expect(d.view.errors.box).toBeUndefined();
  expect(d.view.notes.box).toMatchObject({ warn: true });
  expect(d.view.notes.box.text).toContain("hasn't loaded Dev on box within 60 s");
  const a = (d.store.get("openshell.sandbox-networks") as any).box;
  expect(a).toMatchObject({ id: "docs", pending: { id: "dev", since: 1 } });
  expect(os.networkNote(a, [DEV, DOCS], 1).text).toBe("Network: waiting for OpenShell to load Dev");
  await d.view.refresh(); // still nothing
  expect((d.store.get("openshell.sandbox-networks") as any).box.pending).toBeDefined();
  late();
  await d.view.refresh();
  expect((d.store.get("openshell.sandbox-networks") as any).box).toEqual({ id: "dev", name: "Dev", rules: [models], version: 2 });
  expect(d.view.notes.box).toEqual({ text: "Dev is loaded on box (policy v2).", warn: false });
});

test("a revision that fails after the wait ran out is reported, and the old group stays", async () => {
  let late: any;
  const d = dialog({ store: groups, set: (box, sent) => { late = () => box.revisions.push({ version: 2, status: "failed", load_error: "bad rule", policy: sent }); return { code: 124, stdout: "", stderr: "" }; } });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  late();
  await d.view.refresh();
  expect((d.store.get("openshell.sandbox-networks") as any).box).toEqual({ id: "docs", name: "Docs", rules: [github], version: 1 });
  expect(d.view.errors.box).toBe("OpenShell refused Dev (policy v2): bad rule. box keeps its previous rules.");
});

test("Herdr giving up on a slow `policy set` is a wait that ran out too", async () => {
  const d = dialog({ store: groups, openshell: (args) => args[1] === "set" ? Promise.reject(new Error("`herdr.exec`: openshell took longer than 90 s and was stopped")) : null });
  await d.make();
  await applied(d, "dev");
  expect(d.view.errors.box).toBeUndefined();
  expect((d.store.get("openshell.sandbox-networks") as any).box.pending.id).toBe("dev");
});

test("anything else that changed with the rules is reported", async () => {
  const d = dialog({ store: groups, set: (box, sent) => {
    const changed = { ...sent, landlock: { compatibility: "best_effort" } };
    box.revisions.push({ version: 2, status: "loaded", policy: changed });
    Object.assign(box, { version: 2, base: changed });
    return { code: 0, stdout: "", stderr: "" };
  } });
  await d.make();
  await applied(d, "dev");
  expect(d.view.notes.box).toEqual({ text: "Dev is loaded (policy v2), but its other settings changed too: `openshell policy get box --full` shows the policy.", warn: true });
});

test("a sandbox that was recreated meanwhile is reported", async () => {
  const d = dialog({ store: groups, set: (box, sent) => {
    Object.assign(box, { id: "sb-new", version: 2, base: sent });
    box.revisions.push({ version: 2, status: "loaded", policy: sent });
    return { code: 0, stdout: "", stderr: "" };
  } });
  await d.make();
  await applied(d, "dev");
  expect(d.view.notes.box.text).toContain("but the sandbox itself changed too");
});

test("invalid groups, deleted groups and stopped sandboxes stop before OpenShell is asked", async () => {
  const d = dialog({ store: { "openshell.networks": [DEV, { id: "bad", name: "Bad", rules: [rule({ port: 70000 })] }] } });
  await d.make();
  const policyCalls = async (group: string) => (await applied(d, group)).filter((c) => c[1] === "policy");
  expect(await policyCalls("bad")).toEqual([]);
  expect(d.view.errors.box).toBe("Network Bad: Network x: the port must be 1-65535. Fix it in Network rules; nothing changed.");
  expect(await policyCalls("gone")).toEqual([]);
  expect(d.view.errors.box).toBe("That network rule no longer exists: pick another.");
  d.view.sandboxes[0].phase = "Stopped";
  d.calls.length = 0;
  d.view.netPick.box = "dev";
  d.view.act("box", "apply", d.cx);
  await d.settle();
  expect(d.calls.filter((c) => c[1] === "policy")).toEqual([]);
  expect(d.view.errors.box).toBe("box isn't running: start it, then apply network rules.");
});

test("rules from before network groups become groups once, and sandboxes keep them", async () => {
  const old = { ...opencode, network: [models] };
  const store = { "openshell.roles": [old, custom], "openshell.sandboxes": { box: old, quiet: { ...custom, network: [] } } };
  const d = dialog({ store });
  expect(d.store.get("openshell.networks")).toEqual([{ id: "opencode-network", name: "OpenCode network", rules: [models] }]);
  expect(d.store.get("openshell.sandbox-networks")).toEqual({
    box: { id: "opencode-network", name: "OpenCode network", rules: [models] },
    quiet: { id: "none", name: "No network access", rules: [] },
  });
  expect(d.view.net.id).toBe("opencode-network");
  // Done once: a group deleted afterwards stays deleted.
  const again = dialog({ store: { ...store, "openshell.networks": [] } });
  expect(again.store.get("openshell.networks")).toEqual([]);
  // A check writes nothing.
  const check = dialog({ store, checking: true });
  expect(check.store.get("openshell.networks")).toBeUndefined();
});

test("an older refused revision is never reported as this one's reason", async () => {
  let fail = false;
  const d = dialog({ store: groups, set: (box, sent) => {
    if (!fail) {
      box.revisions.push({ version: box.revisions.length + 1, status: "failed", load_error: "an old reason", policy: sent });
      return { code: 1, stdout: "", stderr: "" };
    }
    return { code: 2, stdout: "", stderr: "Error: × gateway unavailable" };
  } });
  await d.make();
  await applied(d, "dev");
  expect(d.view.errors.box).toContain("an old reason");
  fail = true;
  await applied(d, "docs");
  expect(d.view.errors.box).toBe("OpenShell refused Docs: gateway unavailable. box keeps its previous rules.");
  // A wait that runs out after it waits for revisions newer than the refused one.
  const late = dialog({ store: groups, set: (box, sent) => {
    if (box.revisions.length === 1) { box.revisions.push({ version: 2, status: "failed", load_error: "old", policy: sent }); return { code: 1, stdout: "", stderr: "" }; }
    return { code: 124, stdout: "", stderr: "" };
  } });
  await late.make();
  await applied(late, "dev");
  await applied(late, "docs");
  expect((late.store.get("openshell.sandbox-networks") as any).box.pending).toMatchObject({ id: "docs", since: 2 });
  await late.view.refresh();
  expect(late.view.errors.box).toBeUndefined();
  expect((late.store.get("openshell.sandbox-networks") as any).box.pending).toBeDefined();
});

test("a gateway refusal shows OpenShell's message, as 0.1.8 prints it", async () => {
  // A startup section changed by hand: 0.1.8 refuses it at once, with no revision.
  const stderr = "Error:   × code: 'Client specified an invalid argument', message: \"landlock policy\n  │ cannot be changed on a live sandbox (applied at startup)\"";
  const d = dialog({ store: groups, set: () => ({ code: 1, stdout: "", stderr }) });
  await d.make();
  await applied(d, "dev");
  expect(d.view.errors.box).toBe("OpenShell refused Dev: landlock policy cannot be changed on a live sandbox (applied at startup). box keeps its previous rules.");
});

test("the revision `policy set` made, as 0.1.8 prints it, and whether a revision is it", () => {
  expect(os.parseSubmitted("✓ Policy version 5 submitted (hash: e8428fefeda5)\n✗ Timeout waiting for policy version 5 to load")).toEqual({ version: 5, hash: "e8428fefeda5" });
  expect(os.parseSubmitted("Error: × gateway unavailable")).toBeNull();
  const policy = { ...live(), network_policies: os.networkPolicies([models]) };
  const rev = os.parsePolicy(JSON.stringify({ version: 5, status: "superseded", hash: "e8428fefeda5c0ffee", loaded_at_ms: null, policy }));
  expect(rev).toMatchObject({ version: 5, status: "superseded", loaded: false });
  expect(os.isOurs(rev, { version: 5, hash: "e8428fefeda5" }, [models])).toBe(true);
  // The same content sent again is another revision: same hash, another version.
  expect(os.isOurs(rev, { version: 6, hash: "e8428fefeda5" }, [models])).toBe(false);
  expect(os.isOurs(rev, { version: 5, hash: "000000000000" }, [models])).toBe(false);
  expect(os.isOurs(rev, { version: 5, hash: "" }, [models])).toBe(false);
  expect(os.isOurs(rev, { version: 5, hash: "e8428fefeda5" }, [github])).toBe(false);
  expect(os.isOurs(rev, null, [models])).toBe(true);
  expect(os.isOurs(null, null, [models])).toBe(false);
});

test("hosts OpenShell would load but no connection can match are refused", () => {
  // OpenShell 0.1.8 loads all of these: Herdr is what stops them.
  const bad = ["-x.example.com", "x-.example.com", "a..b.example.com", "1.2.3", "999.1.1.1", "10.0.0.256", "01.2.3.4", "example.123",
    `${"a".repeat(64)}.example.com`, `${"a.".repeat(127)}com`, "example.com.", "x_y.example.com", "*.10.0.0.1", "*.*.example.com", "*.", "*", "", "a b"];
  const good = ["api.anthropic.com", "EXAMPLE.com", "localhost", "host.openshell.internal", "10.0.0.1", "255.255.255.255", "0.0.0.0",
    "*.example.com", "xn--bcher-kva.example", `${"a".repeat(63)}.example.com`, "1password.com", "123.example.com"];
  expect(bad.filter((h) => os.validHost(h))).toEqual([]);
  expect(good.filter((h) => !os.validHost(h))).toEqual([]);
  expect(os.ruleProblems([rule({ host: "1.2.3" })])).toEqual(["Network x: 1.2.3 is not a host name."]);
  expect(os.ruleProblems([rule({ host: "*.example" })])).toEqual(["Network x: a wildcard needs at least two names after it, like *.example.com."]);
});

test("the migration runs against Herdr's real shared state, and never replaces rules people made", () => {
  const old = { ...opencode, network: [models] };
  // Nothing set yet (null in Herdr): the old rules become network rules; the roles keep theirs.
  const fresh = dialog({ store: { "openshell.roles": [old, custom], "openshell.sandboxes": { box: old } } });
  expect(fresh.store.get("openshell.networks")).toEqual([{ id: "opencode-network", name: "OpenCode network", rules: [models] }]);
  expect(fresh.store.get("openshell.roles")).toEqual([old, custom]);
  // Rules people already have: left exactly as they are, and so is what each sandbox has.
  const mine = [{ id: "mine", name: "Mine", rules: [github] }];
  const has = { box: { id: "mine", name: "Mine", rules: [github], version: 4 } };
  const kept = dialog({ store: { "openshell.roles": [old, custom], "openshell.sandboxes": { box: old }, "openshell.networks": mine, "openshell.sandbox-networks": has } });
  expect(kept.store.get("openshell.networks")).toBe(mine);
  expect(kept.store.get("openshell.sandbox-networks")).toBe(has);
  expect(kept.store.get("openshell.roles")).toEqual([old, custom]);
});

test("saving a role keeps the network rules it carried from before, unused", () => {
  const old = { ...opencode, network: [models] };
  const d = dialog({ store: { "openshell.roles": [old, custom], "openshell.networks": [] } });
  d.view.editRole(old, d.cx);
  d.view.form.image.set_value("ghcr.io/example/opencode:2");
  d.view.saveRole(d.cx);
  expect((d.store.get("openshell.roles") as any[])[0]).toEqual({ ...old, image: "ghcr.io/example/opencode:2" });
  // A role without them gets none, and a new role none either.
  d.view.editRole(custom, d.cx);
  d.view.saveRole(d.cx);
  expect("network" in (d.store.get("openshell.roles") as any[])[1]).toBe(false);
  // The policy still never has them: network rules come from the sandbox's network rule.
  expect(os.policyYaml((d.store.get("openshell.roles") as any[])[0], "box")).not.toContain("models");
});

const net = (d: ReturnType<typeof dialog>) => (d.store.get("openshell.sandbox-networks") as any).box;
// A `policy set` whose wait runs out, as 0.1.8 says it: the revision it made, then the timeout.
const timesOut = (box: Box, sent: any) => {
  const version = box.revisions.length + 1;
  box.revisions.push({ version, status: "pending", loaded_at_ms: null, policy: sent });
  return { code: 124, stdout: "", stderr: `${submitted(version, sent)}\n✗ Timeout waiting for policy version ${version} to load` };
};
// Someone else loads a policy with these network rules on the box.
const loadOther = (box: Box, rules: any[]) => {
  const policy = { ...box.base, network_policies: os.networkPolicies(rules) };
  for (const r of box.revisions) if (["loaded", "pending"].includes(r.status)) r.status = "superseded";
  const version = box.revisions.length + 1;
  box.revisions.push({ version, status: "loaded", loaded_at_ms: 3, policy });
  Object.assign(box, { version, base: policy });
};

test("a pending revision that loads later is recorded by the version and hash OpenShell printed", async () => {
  const d = dialog({ store: groups, set: timesOut });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  expect(net(d)).toMatchObject({ id: "docs", pending: { id: "dev", since: 1, revision: 2, hash: hashOf(d.boxes.get("box")!.revisions[1].policy).slice(0, 12) } });
  await d.view.refresh(); // still pending
  expect(net(d).pending).toBeDefined();
  const box = d.boxes.get("box")!;
  Object.assign(box.revisions[1], { status: "loaded", loaded_at_ms: 2 });
  box.revisions[0].status = "superseded";
  Object.assign(box, { version: 2, base: box.revisions[1].policy });
  await d.view.refresh();
  expect(net(d)).toEqual({ id: "dev", name: "Dev", rules: [models], version: 2 });
  expect(d.view.notes.box).toEqual({ text: "Dev is loaded on box (policy v2).", warn: false });
});

test("a pending revision replaced before it loaded settles, and the sandbox keeps its rule", async () => {
  const d = dialog({ store: groups, set: timesOut });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  loadOther(d.boxes.get("box")!, [github, models]);
  await d.view.refresh();
  expect(net(d)).toEqual({ id: "docs", name: "Docs", rules: [github], version: 1 });
  expect(d.view.notes.box).toEqual({ text: "OpenShell replaced Dev (policy v2) with a newer policy before loading it: box runs that one.", warn: true });
  expect(os.networkNote(net(d), [DEV, DOCS], 3)).toEqual({ text: "Network: Docs (policy changed outside Herdr: v3)", warn: true });
});

test("only the revision Herdr sent counts: a newer one with the same rules is someone else's", async () => {
  const d = dialog({ store: groups, set: timesOut });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  loadOther(d.boxes.get("box")!, [models]); // the same rules as Dev, sent by someone else
  await d.view.refresh();
  expect(net(d)).toEqual({ id: "docs", name: "Docs", rules: [github], version: 1 });
  expect(d.view.notes.box.text).toBe("OpenShell replaced Dev (policy v2) with a newer policy before loading it: box runs that one.");
});

test("a pending revision that loaded and was replaced since is recorded, with a warning", async () => {
  const d = dialog({ store: groups, set: timesOut });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  const box = d.boxes.get("box")!;
  Object.assign(box.revisions[1], { status: "loaded", loaded_at_ms: 2 });
  loadOther(box, [github]);
  await d.view.refresh();
  expect(net(d)).toEqual({ id: "dev", name: "Dev", rules: [models], version: 2 });
  expect(d.view.notes.box).toEqual({ text: "Dev loaded on box (policy v2), but a newer policy has replaced it since.", warn: true });
  expect(os.networkNote(net(d), [DEV, DOCS], 3).text).toBe("Network: Dev (policy changed outside Herdr: v3)");
});

test("a success is recorded only for the revision Herdr sent, by version and hash", async () => {
  // Someone else's revision with the same rules is what runs by the time OpenShell answers.
  const overtaken = dialog({ store: groups, set: (box, sent) => {
    for (const r of box.revisions) r.status = "superseded";
    box.revisions.push({ version: 2, status: "loaded", loaded_at_ms: 2, policy: sent });
    loadOther(box, [models]);
    return { code: 0, stdout: "✓ Policy version 2 loaded (active version: 2)", stderr: submitted(2, sent) };
  } });
  overtaken.view.networkId = "docs";
  await overtaken.make();
  await applied(overtaken, "dev");
  expect(overtaken.view.errors.box).toBe("OpenShell answered, but box's policy (v3) isn't the revision Herdr sent (v2). `openshell policy list box` shows its revisions.");
  expect(net(overtaken).id).toBe("docs");
  // A hash that isn't the revision's.
  const other = dialog({ store: groups, set: (box, sent) => {
    for (const r of box.revisions) r.status = "superseded";
    box.revisions.push({ version: 2, status: "loaded", loaded_at_ms: 2, policy: sent });
    Object.assign(box, { version: 2, base: sent });
    return { code: 0, stdout: "", stderr: "✓ Policy version 2 submitted (hash: 0123456789ab)" };
  } });
  other.view.networkId = "docs";
  await other.make();
  await applied(other, "dev");
  expect(other.view.errors.box).toContain("isn't the revision Herdr sent (v2)");
  expect(net(other).id).toBe("docs");
});

test("a success OpenShell can't show yet is checked again, not recorded", async () => {
  let hide = true;
  const d = dialog({ store: groups, openshell: (args) => hide && args.includes("--rev") ? { code: 1, stdout: "", stderr: "Error: × unavailable" } : null });
  d.view.networkId = "docs";
  await d.make();
  await applied(d, "dev");
  expect(d.view.notes.box).toEqual({ text: "OpenShell didn't show box's new policy revision: Herdr checks again, and keeps the previous rule meanwhile.", warn: true });
  expect(net(d)).toMatchObject({ id: "docs", pending: { id: "dev", revision: 2 } });
  hide = false;
  await d.view.refresh();
  expect(net(d)).toEqual({ id: "dev", name: "Dev", rules: [models], version: 2 });
});

test("the shipped mods register OpenShell once: one mod, one palette entry, and Add machine opens that same mod", async () => {
  const { readdir } = await import("node:fs/promises");
  const root = new URL("../defaults/mods/", import.meta.url);
  const mods = await readdir(root);
  expect(mods.filter((m) => /openshell/i.test(m))).toEqual(["openshell"]);
  const entries: any[] = [];
  for (const mod of mods) {
    const text = await readFile(new URL(`${mod}/mod.json`, root), "utf8").catch(() => null);
    for (const p of (text ? JSON.parse(text).palette : null) ?? []) {
      if (/openshell/i.test(`${p.title} ${p.words ?? ""} ${p.args?.name ?? ""}`)) entries.push({ mod, title: p.title, command: p.command, args: p.args });
    }
  }
  expect(entries).toEqual([{ mod: "openshell", title: "OpenShell", command: "mod.open", args: { name: "openshell" } }]);
  const add = await readFile(new URL("machine-add/main.js", root), "utf8");
  expect([...add.matchAll(/run\("mod\.open", \{ name: "([^"]+)" \}\)/g)].map((m) => m[1]).filter((n) => /openshell/i.test(n))).toEqual(["openshell"]);
  expect(JSON.parse(await readFile(new URL("openshell/mod.json", root), "utf8")).title).toBe("OpenShell");
});

test("the dialog says rule, never group: every string in its source, and the labels people click", async () => {
  const ts = (await import("typescript")).default;
  const texts: string[] = [];
  for (const file of ["main.js", "openshell.js"]) {
    const text = await readFile(new URL(`../defaults/mods/openshell/${file}`, import.meta.url), "utf8");
    const walk = (n: any) => {
      if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n) || ts.isTemplateHead(n) || ts.isTemplateMiddle(n) || ts.isTemplateTail(n)) texts.push(n.text);
      ts.forEachChild(n, walk);
    };
    walk(ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS));
  }
  expect(texts.length).toBeGreaterThan(100);
  expect(texts.filter((t) => /\bgroups?\b/i.test(t))).toEqual([]);
  for (const label of ["Delete rule", "Rule name, e.g. Model APIs", "Network rule", "Edit network rules", "No sandbox uses this rule yet.", "New rule", "Save rule"]) {
    expect(texts).toContain(label);
  }
});
