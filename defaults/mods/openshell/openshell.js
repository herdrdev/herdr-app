// NVIDIA OpenShell sandboxes as Herdr machines: the parts that decide, without IO.
// A role says what a sandbox is made from (image, agent, providers, env) and the
// folders and Landlock its policy allows: OpenShell fixes those when the sandbox
// starts. A network group says which hosts it may reach: that part of the policy
// changes on a running sandbox. main.js runs the commands built here.

// On every sandbox this mod makes: `openshell sandbox list --selector` finds them.
export const LABEL = "herdr-app";
export const ROLE_LABEL = "herdr-app-role";
// Where OpenShell starts programs; also HOME there, so hc installs below it.
export const WORKDIR = "/sandbox";
// OpenShell's own default policy, plus /dev/pts: without it nothing gets a terminal.
export const BASE_READ_ONLY = ["/bin", "/usr", "/lib", "/proc", "/dev/urandom", "/etc", "/var/log"];
export const BASE_READ_WRITE = ["/tmp", "/dev/null", "/dev/pts"];
export const ACCESS = ["read-only", "read-write", "full"];
// OpenShell keeps rule names starting with this for the rules providers add.
export const PROVIDER_PREFIX = "_provider_";
// Seconds `openshell policy set --wait` waits for the sandbox to load a revision.
export const APPLY_WAIT = 60;

// Starting points: people edit them in the Roles tab. An empty agent opens a
// shell; the + menu then lists the agents installed in the image. No network
// rules here: those are network groups, picked per sandbox.
export const PRESETS = [
  {
    id: "opencode", name: "OpenCode", agent: "opencode", image: "ghcr.io/anomalyco/opencode:latest",
    providers: [], env: [], readOnly: [], readWrite: [], strict: true,
  },
  {
    id: "claude", name: "Claude Code", agent: "claude", image: "",
    providers: [], env: [], readOnly: [], readWrite: [], strict: true,
  },
  {
    id: "codex", name: "Codex", agent: "codex", image: "",
    providers: [], env: [], readOnly: [], readWrite: [], strict: true,
  },
  {
    id: "custom", name: "Any agent", agent: "", image: "nvcr.io/nvidia/base/ubuntu:24.04",
    providers: [], env: [], readOnly: [], readWrite: [], strict: true,
  },
];

// Always there, never stored: a sandbox that reaches no host at all.
export const NONE = Object.freeze({ id: "none", name: "No network access", rules: Object.freeze([]) });

export const lines = (text) => String(text ?? "").split("\n").map((l) => l.trim()).filter(Boolean);
export const words = (text) => String(text ?? "").split(/[\s,]+/).filter(Boolean);
export const oneLine = (text) => String(text ?? "").replace(/\s+/g, " ").trim();
export function parseEnv(text) {
  return lines(text).map((l) => {
    const i = l.indexOf("=");
    return i < 0 ? [l, ""] : [l.slice(0, i).trim(), l.slice(i + 1)];
  });
}

// An id for a new role or group, from its name, that no other one has.
export function slug(name, taken, fallback = "item") {
  const base = String(name ?? "").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 28) || fallback;
  let id = base;
  for (let n = 2; taken.includes(id); n++) id = `${base}-${n}`;
  return id;
}

const SLUG = /^[a-z0-9][a-z0-9-]{0,31}$/;
const SECRET = /(TOKEN|SECRET|PASSWORD|PASSWD|CREDENTIAL|API_?KEY|PRIVATE_?KEY)/i;
// Limits, not secrets: CLAUDE_CODE_MAX_OUTPUT_TOKENS, MAX_THINKING_TOKENS.
const TOKEN_LIMIT = /^([A-Z]+_)*MAX_([A-Z]+_)*TOKENS$/;

// OpenShell refuses sandbox names over 19 characters ("name exceeds maximum length").
const SANDBOX_NAME = /^[a-z0-9][a-z0-9-]{0,18}$/;

// A sandbox name is also the machine's name (hc: 1-32 of a-z 0-9 - _ .,
// not shaped like a terminal id) and part of an ssh host name.
export function nameProblem(name, sandboxes = [], machines = []) {
  if (!SANDBOX_NAME.test(name)) return "Use 1-19 lowercase letters, digits and dashes, starting with a letter or digit.";
  if (/^t[1-9][0-9a-z]*$/.test(name)) return `${name} looks like a terminal id: pick another name.`;
  if (sandboxes.some((s) => s.name === name)) return `An OpenShell sandbox named ${name} already exists.`;
  if (machines.some((m) => m.name === name)) return `Herdr already has a machine named ${name}.`;
  return null;
}

function pathProblems(paths, what, writable) {
  const out = [];
  for (const p of paths) {
    if (!p.startsWith("/") || /[\0-\x1f"\\]/.test(p) || p.split("/").includes("..")) out.push(`${what}: ${p} must be an absolute path without .. or quotes.`);
    else if (writable && p.replace(/\/+$/, "") === "") out.push(`${what}: the whole filesystem can't be writable.`);
  }
  return out;
}

// Everything wrong with a role, for people: empty when it can make a sandbox.
// A role's old `network` field is ignored: network groups replaced it.
export function roleProblems(role) {
  const out = [];
  if (!SLUG.test(role.id ?? "")) out.push("The role needs an id of lowercase letters, digits and dashes.");
  if (!String(role.name ?? "").trim()) out.push("The role needs a name.");
  if (!/^[^\s"'\\]+$/.test(role.image ?? "")) out.push("Choose the image the sandbox starts from, e.g. ghcr.io/anomalyco/opencode:latest.");
  if (role.agent && !/^[A-Za-z0-9._-]+$/.test(role.agent)) out.push(`Agent ${role.agent}: use its name from programs.json, like claude or opencode.`);
  for (const p of role.providers ?? []) if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(p)) out.push(`Provider ${p}: use the name \`openshell provider list\` shows.`);
  for (const [k, v] of role.env ?? []) {
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(k)) out.push(`Environment: ${k} is not a variable name.`);
    else if (SECRET.test(k) && !TOKEN_LIMIT.test(k)) out.push(`Environment: ${k} looks like a secret. Attach an OpenShell provider instead: sandboxes get a placeholder, never the value.`);
    if (/[\n\r]/.test(v) || v.length > 8192) out.push(`Environment: ${k} must be one line of at most 8 KiB.`);
  }
  out.push(...pathProblems(role.readOnly ?? [], "Read-only", false), ...pathProblems(role.readWrite ?? [], "Writable", true));
  return out;
}

// OpenShell 0.1.8 loads hosts no connection can match (`-x.example.com`,
// `1.2.3`): Herdr is what refuses them. A host is an IPv4 address, or DNS labels
// of 1-63 letters, digits and inner dashes (253 at most), not ending in a
// number, optionally after `*.`.
const IPV4 = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
const DNS_LABEL = /^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$/;
export function validHost(host) {
  const h = String(host ?? "");
  if (IPV4.test(h)) return true;
  const name = h.startsWith("*.") ? h.slice(2) : h;
  const labels = name.split(".");
  return name.length <= 253 && labels.every((l) => DNS_LABEL.test(l)) && !/^\d+$/.test(labels.at(-1));
}

// Everything wrong with a list of network rules, for people.
export function ruleProblems(rules) {
  const out = [];
  const names = new Set();
  for (const r of rules ?? []) {
    const label = r.name || r.host || "a rule";
    // Rule names starting with _ are OpenShell's (`_provider_…`): never Herdr's.
    if (!/^[a-z0-9][a-z0-9_-]{0,63}$/.test(r.name ?? "")) out.push(`Network ${label}: name it with lowercase letters, digits, - and _.`);
    else if (names.has(r.name)) out.push(`Network ${r.name}: two rules have this name.`);
    names.add(r.name);
    if (!validHost(r.host)) out.push(`Network ${label}: ${r.host || "the host"} is not a host name.`);
    // OpenShell refuses wildcards that cover a whole top-level domain.
    else if (r.host.startsWith("*.") && r.host.split(".").length < 3) out.push(`Network ${label}: a wildcard needs at least two names after it, like *.example.com.`);
    if (!(Number.isInteger(r.port) && r.port > 0 && r.port < 65536)) out.push(`Network ${label}: the port must be 1-65535.`);
    if (!ACCESS.includes(r.access)) out.push(`Network ${label}: access is one of ${ACCESS.join(", ")}.`);
    if (!r.binaries?.length) out.push(`Network ${label}: name the programs allowed to use it, e.g. /usr/bin/claude.`);
    out.push(...pathProblems(r.binaries ?? [], `Network ${label}`, false));
  }
  return out;
}

// Everything wrong with a network group, for people: empty when sandboxes can use it.
export function networkProblems(group, groups = []) {
  const out = [];
  if (!SLUG.test(group.id ?? "") || group.id === NONE.id) out.push("The rule needs an id of lowercase letters, digits and dashes.");
  const name = oneLine(group.name);
  const same = (other) => oneLine(other).toLowerCase() === name.toLowerCase();
  if (!name) out.push("The rule needs a name.");
  else if (same(NONE.name) || groups.some((g) => g.id !== group.id && same(g.name))) out.push(`Another network rule is called ${name}.`);
  out.push(...ruleProblems(group.rules));
  return out;
}

export const groupById = (groups, id) => (id === NONE.id ? NONE : (groups ?? []).find((g) => g.id === id) ?? null);
export const hosts = (group) => {
  const n = group?.rules?.length ?? 0;
  return n ? `${n} host${n === 1 ? "" : "s"}` : "deny all";
};

// YAML for OpenShell. Strings are written as JSON strings, which are YAML
// strings, so no name or path can break out of its line.
const isMap = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
const fields = (m) => Object.entries(m).filter(([, v]) => v !== undefined);
const empty = (v) => (Array.isArray(v) ? v.length === 0 : isMap(v) && fields(v).length === 0);
const yamlKey = (k) => (/^[A-Za-z_][A-Za-z0-9_-]*$/.test(k) && !/^(true|false|null|yes|no|on|off|y|n)$/i.test(k) ? k : JSON.stringify(k));
function scalar(v) {
  if (Array.isArray(v)) return "[]";
  if (isMap(v)) return "{}";
  if (typeof v === "number") return Number.isFinite(v) ? String(v) : "null";
  if (typeof v === "boolean") return String(v);
  if (v === null || v === undefined) return "null";
  return JSON.stringify(String(v));
}
function block(v, pad) {
  const out = [];
  const nested = (x) => (isMap(x) || Array.isArray(x)) && !empty(x);
  if (Array.isArray(v)) {
    for (const item of v) {
      if (isMap(item) && nested(item)) {
        const inner = block(item, pad + "  ");
        out.push(`${pad}- ${inner[0].slice(pad.length + 2)}`, ...inner.slice(1));
      } else if (nested(item)) out.push(`${pad}-`, ...block(item, pad + "  "));
      else out.push(`${pad}- ${scalar(item)}`);
    }
  } else {
    for (const [k, x] of fields(v)) {
      if (nested(x)) out.push(`${pad}${yamlKey(k)}:`, ...block(x, pad + "  "));
      else out.push(`${pad}${yamlKey(k)}: ${scalar(x)}`);
    }
  }
  return out;
}
export const toYaml = (value) => block(value, "").join("\n") + "\n";

const unique = (items) => [...new Set(items.map((p) => (p.length > 1 ? p.replace(/\/+$/, "") : p)))];

// What OpenShell fixes when it starts a sandbox: folders and Landlock.
export const startupPolicy = (role) => ({
  version: 1,
  filesystem_policy: {
    include_workdir: true,
    read_only: unique([...BASE_READ_ONLY, ...(role.readOnly ?? [])]),
    read_write: unique([...BASE_READ_WRITE, ...(role.readWrite ?? [])]),
  },
  landlock: { compatibility: role.strict === false ? "best_effort" : "hard_requirement" },
});

// A group's rules as OpenShell's `network_policies`.
export const networkPolicies = (rules) => Object.fromEntries((rules ?? []).map((r) => [r.name, {
  name: r.name,
  endpoints: [{ host: r.host, port: r.port, protocol: "rest", enforcement: "enforce", access: r.access }],
  binaries: (r.binaries ?? []).map((path) => ({ path })),
}]));

export const networkYaml = (group) => toYaml({ network_policies: networkPolicies(group?.rules) });

// The policy (schema version 1) a sandbox is made with: its role's folders and
// Landlock, and its network group's rules. Without a group (the Roles tab's
// preview), only what the role decides.
export function policyYaml(role, sandbox, group) {
  const head = `# Written by Herdr for the OpenShell sandbox ${oneLine(sandbox)} (role: ${oneLine(role.name)}${group ? `, network: ${oneLine(group.name)}` : ""}).\n`;
  if (!group) return head + toYaml(startupPolicy(role)) + "# network_policies: from the network rule picked for each sandbox\n";
  return head + toYaml({ ...startupPolicy(role), network_policies: networkPolicies(group.rules) });
}

// `openshell sandbox create`: detached, with a main process that keeps it up;
// Herdr's core in the sandbox owns the terminals.
export function createArgs(name, role, policyPath) {
  return [
    "sandbox", "create", "--name", name, "--from", role.image, "--policy", policyPath,
    "--detach", "--no-tty", "--no-auto-providers",
    "--label", `${LABEL}=true`, "--label", `${ROLE_LABEL}=${role.id}`,
    ...(role.providers ?? []).flatMap((p) => ["--provider", p]),
    ...(role.env ?? []).flatMap(([k, v]) => ["--env", `${k}=${v}`]),
    "--", "sleep", "infinity",
  ];
}

// The Host line of `openshell sandbox ssh-config` (`openshell-<name>.<workspace>`).
export const sshHost = (config) => /^Host\s+(\S+)/m.exec(config ?? "")?.[1] ?? null;

export const shellArg = (s) => (/^[A-Za-z0-9_@%+=:,./-]+$/.test(s) ? s : "'" + s.replace(/'/g, "'\\''") + "'");

// Run in the sandbox before every connection. OpenShell gives its ssh sessions
// the sandbox's environment: the CA of its TLS proxy (without it HTTPS fails with
// "self signed certificate in certificate chain"), the role's variables and the
// providers' placeholders. hc's core drops all of it when it starts by itself
// (an install, a crash), and programs get the core's environment. So start a
// stopped core from this session, and hand a running one that lost OpenShell's
// marker this session's environment; its programs keep running.
export const KEEP_ENV = `
p=$(command -v herdr-core) || p=$HOME/.local/bin/herdr-core
if [ -x "$p" ]; then
  "$p" server start
  [ -z "$OPENSHELL_SANDBOX" ] || "$p" exec sh -c "[ -n \\"\\$OPENSHELL_SANDBOX\\" ]" || "$p" server restart --fresh
fi </dev/null >/dev/null 2>&1
`;

// How hc reaches it: ssh with OpenShell's entry. Not `openshell sandbox exec`:
// that ends after 4 MiB of input, and a connection sends more over time.
// A file, so machine lists show its path and not the whole command.
export const connectScript = (configPath, host) => `# Written by Herdr: hc runs this with a command for the sandbox.
exec ssh -F ${shellArg(configPath)} ${shellArg(host)} ${shellArg(KEEP_ENV)} "$1"
`;
export const via = (scriptPath) => `sh ${shellArg(scriptPath)}`;

// `openshell sandbox list -o json`, as rows this mod shows. The id tells a
// sandbox from a new one of the same name; the version is its policy's.
export function parseSandboxes(stdout) {
  let d;
  try { d = JSON.parse(stdout); } catch { return null; }
  return (d?.sandboxes ?? []).map((s) => ({
    name: s.name, phase: s.phase ?? "Unknown", role: s.labels?.[ROLE_LABEL] ?? null, created: s.created_at ?? "",
    id: s.id ?? null, version: s.current_policy_version ?? null,
  }));
}

// What a sandbox in this phase can do next. Network rules change on any
// running sandbox, connected to Herdr or not: they are OpenShell's.
export function actions(phase, machine) {
  if (phase === "Ready") return [machine === "connected" ? "open" : "connect", "network", "stop", "delete"];
  if (phase === "Stopped") return ["start", "delete"];
  if (["Provisioning", "Starting", "Stopping", "Deleting"].includes(phase)) return [];
  return ["delete"];
}

// Changing the network of a running sandbox. OpenShell's `policy set` replaces
// the whole policy, and its folders, Landlock and process settings are fixed
// once the sandbox runs: so start from OpenShell's own copy (`policy get --base`,
// without the rules providers add) and replace only `network_policies`.

// `openshell policy get <name> [--rev <n>] --base|--full -o json`: the policy, its
// version and OpenShell's hash of it; for a revision (`--rev`), also its status
// and whether it ever loaded (a revision superseded before loading never did).
export function parsePolicy(stdout) {
  let d;
  try { d = JSON.parse(stdout); } catch { return null; }
  if (!isMap(d?.policy)) return null;
  return {
    version: Number(d.version ?? d.active_version) || null, hash: String(d.hash ?? ""),
    status: String(d.status ?? "").toLowerCase(), loaded: d.loaded_at_ms != null, error: String(d.load_error || d.error || ""),
    policy: d.policy,
  };
}

// The revision `openshell policy set` made, as it says before waiting (on stderr
// when not a terminal): "✓ Policy version 5 submitted (hash: e8428fefeda5)".
export function parseSubmitted(output) {
  const m = /Policy version (\d+) submitted \(hash: ([0-9a-f]+)\)/i.exec(output ?? "");
  return m ? { version: Number(m[1]), hash: m[2].toLowerCase() } : null;
}

// `openshell policy list <name> -o json`, newest first.
export function parseRevisions(stdout) {
  let d;
  try { d = JSON.parse(stdout); } catch { return null; }
  if (!Array.isArray(d?.revisions)) return null;
  return d.revisions
    .map((r) => ({ version: Number(r.version), status: String(r.status ?? "").toLowerCase(), error: String(r.load_error || r.error || "") }))
    .sort((a, b) => b.version - a.version);
}

// The sandbox's policy with a group's rules: every other section exactly as it
// was, and rules OpenShell keeps for providers (should the base have any) kept.
export function withNetworkRules(base, rules) {
  const kept = Object.fromEntries(Object.entries(base?.network_policies ?? {}).filter(([k]) => k.startsWith(PROVIDER_PREFIX)));
  return { ...base, network_policies: { ...kept, ...networkPolicies(rules) } };
}

// The rules providers add: in the effective policy (`--full`), not in the base.
export function providerRules(full, base) {
  const own = base?.network_policies ?? {};
  return Object.fromEntries(Object.entries(full?.network_policies ?? {})
    .filter(([k]) => k.startsWith(PROVIDER_PREFIX) || !Object.prototype.hasOwnProperty.call(own, k)));
}

// Order doesn't matter to OpenShell, nor here; a missing field is a null one.
export const canonical = (v) => Array.isArray(v)
  ? `[${v.map(canonical).join(",")}]`
  : isMap(v)
    ? `{${Object.keys(v).filter((k) => v[k] !== undefined && v[k] !== null).sort().map((k) => `${JSON.stringify(k)}:${canonical(v[k])}`).join(",")}}`
    : JSON.stringify(v ?? null);

// Everything but the network rules.
export const sameSettings = (a, b) => canonical({ ...a, network_policies: null }) === canonical({ ...b, network_policies: null });

// What a rule allows: who reaches which endpoint, how.
const shape = (policies) => Object.entries(policies ?? {})
  .filter(([k]) => !k.startsWith(PROVIDER_PREFIX))
  .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
  .map(([k, p]) => ({
    key: k,
    endpoints: (p?.endpoints ?? []).map((e) => ({ host: e.host, port: e.port, ports: e.ports, access: e.access, protocol: e.protocol, enforcement: e.enforcement })),
    binaries: (p?.binaries ?? []).map((b) => b?.path).sort(),
  }));

// Whether a sandbox's network_policies are exactly these rules (providers' aside).
export const sameNetwork = (policies, rules) => canonical(shape(policies)) === canonical(shape(networkPolicies(rules)));
export const sameRules = (a, b) => sameNetwork(networkPolicies(a), b);

// `openshell policy set`: loads the whole file, and waits for the sandbox to
// load it. Exits 1 when the sandbox refuses it, 124 when the wait runs out.
export const applyArgs = (name, path, wait = APPLY_WAIT) => ["policy", "set", name, "--policy", path, "--wait", "--timeout", String(wait)];

// Whether a revision (parsePolicy of `policy get --rev <n> --base`) is the one
// Herdr sent: the version and hash `policy set` printed for it, when it did, and
// these network rules in it. The hash is of the content: a revision with the
// same rules sent again later has the same hash and another version.
export const isOurs = (rev, sent, rules) => Boolean(rev?.policy)
  && (!sent || (rev.version === sent.version && Boolean(sent.hash) && rev.hash.toLowerCase().startsWith(sent.hash)))
  && sameNetwork(rev.policy.network_policies, rules);

// Before network groups, each role carried its own network rules and each
// sandbox kept the role it was made with. Every distinct set of rules becomes
// a group named after its role, and each sandbox points at the rules it has.
export function migrateNetworks(roles, made) {
  const groups = [];
  const groupFor = (rules, role) => {
    if (!Array.isArray(rules) || !rules.length) return NONE;
    const same = groups.find((g) => sameRules(g.rules, rules));
    if (same) return same;
    const base = `${oneLine(role?.name) || role?.id || "Role"} network`;
    let name = base;
    for (let n = 2; groups.some((g) => g.name === name); n++) name = `${base} ${n}`;
    const group = { id: slug(name, [NONE.id, ...groups.map((g) => g.id)], "network"), name, rules: rules.map((r) => ({ ...r, binaries: [...(r.binaries ?? [])] })) };
    groups.push(group);
    return group;
  };
  for (const role of roles ?? []) groupFor(role?.network, role);
  const assigned = {};
  for (const [sandbox, role] of Object.entries(made ?? {})) {
    const group = groupFor(role?.network, role);
    assigned[sandbox] = { id: group.id, name: group.name, rules: [...group.rules] };
  }
  return { groups, assigned };
}

// What a sandbox's row says about its network: the group it has, and whether
// that is still what the group says and what OpenShell runs.
export function networkNote(assigned, groups, version) {
  if (!assigned) return { text: "Network: not set by Herdr", warn: false };
  if (assigned.pending) return { text: `Network: waiting for OpenShell to load ${assigned.pending.name}`, warn: true };
  const group = groupById(groups, assigned.id);
  const text = `Network: ${group?.name ?? assigned.name}`;
  if (!group) return { text: `${text} (rule deleted)`, warn: true };
  if (!sameRules(group.rules, assigned.rules ?? [])) return { text: `${text} (edited since applied)`, warn: true };
  if (assigned.version && version && version !== assigned.version) return { text: `${text} (policy changed outside Herdr: v${version})`, warn: true };
  return { text, warn: false };
}
