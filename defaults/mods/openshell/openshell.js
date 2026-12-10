// NVIDIA OpenShell sandboxes as Herdr machines: the parts that decide, without IO.
// A role says what a sandbox is made from (image, agent, providers, env) and what
// its policy allows (folders, network). main.js runs the commands built here.

// On every sandbox this mod makes: `openshell sandbox list --selector` finds them.
export const LABEL = "herdr-app";
export const ROLE_LABEL = "herdr-app-role";
// Where OpenShell starts programs; also HOME there, so hc installs below it.
export const WORKDIR = "/sandbox";
// OpenShell's own default policy, plus /dev/pts: without it nothing gets a terminal.
export const BASE_READ_ONLY = ["/bin", "/usr", "/lib", "/proc", "/dev/urandom", "/etc", "/var/log"];
export const BASE_READ_WRITE = ["/tmp", "/dev/null", "/dev/pts"];
export const ACCESS = ["read-only", "read-write", "full"];

// Starting points: people edit them in the Roles tab. An empty agent opens a
// shell; the + menu then lists the agents installed in the image.
export const PRESETS = [
  {
    id: "opencode", name: "OpenCode", agent: "opencode", image: "ghcr.io/anomalyco/opencode:latest",
    providers: [], env: [], readOnly: [], readWrite: [], strict: true, network: [],
  },
  {
    id: "claude", name: "Claude Code", agent: "claude", image: "",
    providers: [], env: [], readOnly: [], readWrite: [], strict: true,
    network: [{ name: "anthropic", host: "api.anthropic.com", port: 443, access: "full", binaries: ["/usr/bin/claude", "/usr/local/bin/claude"] }],
  },
  {
    id: "custom", name: "Any agent", agent: "", image: "nvcr.io/nvidia/base/ubuntu:24.04",
    providers: [], env: [], readOnly: [], readWrite: [], strict: true, network: [],
  },
];

export const lines = (text) => String(text ?? "").split("\n").map((l) => l.trim()).filter(Boolean);
export const words = (text) => String(text ?? "").split(/[\s,]+/).filter(Boolean);
export function parseEnv(text) {
  return lines(text).map((l) => {
    const i = l.indexOf("=");
    return i < 0 ? [l, ""] : [l.slice(0, i).trim(), l.slice(i + 1)];
  });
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
  const names = new Set();
  for (const r of role.network ?? []) {
    const label = r.name || r.host || "a rule";
    if (!/^[a-z0-9][a-z0-9_-]{0,63}$/.test(r.name ?? "") || r.name.startsWith("_")) out.push(`Network ${label}: name it with lowercase letters, digits, - and _.`);
    else if (names.has(r.name)) out.push(`Network ${r.name}: two rules have this name.`);
    names.add(r.name);
    if (!/^(\*\.)?[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*$/.test(r.host ?? "")) out.push(`Network ${label}: ${r.host || "the host"} is not a host name.`);
    if (!(Number.isInteger(r.port) && r.port > 0 && r.port < 65536)) out.push(`Network ${label}: the port must be 1-65535.`);
    if (!ACCESS.includes(r.access)) out.push(`Network ${label}: access is one of ${ACCESS.join(", ")}.`);
    if (!r.binaries?.length) out.push(`Network ${label}: name the programs allowed to use it, e.g. /usr/bin/claude.`);
    out.push(...pathProblems(r.binaries ?? [], `Network ${label}`, false));
  }
  return out;
}

const q = (s) => JSON.stringify(String(s)); // a JSON string is a YAML string
const list = (indent, items) => (items.length ? items.map((i) => `\n${indent}- ${q(i)}`).join("") : " []");
const unique = (items) => [...new Set(items.map((p) => (p.length > 1 ? p.replace(/\/+$/, "") : p)))];

// The OpenShell policy (schema version 1) for a role. Filesystem and Landlock
// apply when the sandbox is created; network rules can change while it runs.
export function policyYaml(role, sandbox) {
  const net = (role.network ?? []).map((r) =>
    `\n  ${r.name}:\n    name: ${q(r.name)}\n    endpoints:\n      - host: ${q(r.host)}\n        port: ${r.port}\n` +
    `        protocol: rest\n        enforcement: enforce\n        access: ${r.access}\n    binaries:` +
    r.binaries.map((b) => `\n      - path: ${q(b)}`).join(""));
  return `# Written by Herdr for the OpenShell sandbox ${sandbox} (role: ${String(role.name).replace(/\s+/g, " ")}).
version: 1

filesystem_policy:
  include_workdir: true
  read_only:${list("    ", unique([...BASE_READ_ONLY, ...(role.readOnly ?? [])]))}
  read_write:${list("    ", unique([...BASE_READ_WRITE, ...(role.readWrite ?? [])]))}

landlock:
  compatibility: ${role.strict === false ? "best_effort" : "hard_requirement"}

network_policies:${net.length ? net.join("") : " {}"}
`;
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

// `openshell sandbox list -o json`, as rows this mod shows.
export function parseSandboxes(stdout) {
  let d;
  try { d = JSON.parse(stdout); } catch { return null; }
  return (d?.sandboxes ?? []).map((s) => ({
    name: s.name, phase: s.phase ?? "Unknown", role: s.labels?.[ROLE_LABEL] ?? null, created: s.created_at ?? "",
  }));
}

// What a sandbox in this phase can do next.
export function actions(phase, machine) {
  if (phase === "Ready") return machine === "connected" ? ["open", "network", "stop", "delete"] : ["connect", "stop", "delete"];
  if (phase === "Stopped") return ["start", "delete"];
  if (["Provisioning", "Starting", "Stopping", "Deleting"].includes(phase)) return [];
  return ["delete"];
}

// The role a sandbox was made with, with today's network rules from the role
// of the same id: only those change on a running sandbox.
export const withNetwork = (made, current) => ({ ...made, network: current?.network ?? made.network });
