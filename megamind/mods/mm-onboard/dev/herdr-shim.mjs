// The herdr host module, driven by tests through `host`. Every program run goes through host.exec.
import { readFile } from "node:fs/promises";
export const host = {
  platform: "macos", active: true, home: "/nonexistent-home", appHome: "/nonexistent-app", shared: {}, overlays: [], closed: [], runs: [],
  execs: [], props: { overlay: "o1" }, files: {},
  // (program, args) -> { code, stdout } ; tests replace it
  exec: () => ({ code: 127, stdout: "", stderr: "" }),
};
export const exec = async (program, args = [], options = {}) => {
  host.execs.push([program, ...args]);
  if (program === "printenv") return { code: 0, stdout: process.env.MEGAMIND_HOME ?? "", stderr: "" };
  return host.exec(program, args, options);
};
export const home = () => host.home;
export const appHome = () => host.appHome;
export const checking = () => false;
export const readTextFile = async (p) => p in host.files ? host.files[p] : readFile(p, "utf8").catch(() => null);
export const writeTextFile = async (p, text) => { host.files[p] = text; return null; };
export const window = () => ({ platform: host.platform, active: host.active, visible: true });
export const theme = () => new Proxy({}, { get: (_, k) => "#" + String(k) });
export const shared = (k) => host.shared[k] ?? null;
export const setShared = (k, v) => { host.shared[k] = v; return null; };
export const openOverlay = (spec) => { host.overlays.push(spec); return "o" + host.overlays.length; };
export const closeOverlay = (id) => { host.closed.push(id); return null; };
export const props = () => host.props;
export const run = (name, args) => { host.runs.push([name, args]); return null; };
export const layout = () => host.layout ?? ({ id: "root", children: [{ id: "megamind", size: { weight: 1 } }] });
export const spaces = () => host.spaces ?? [];
export const machines = () => [];
export const layoutOptions = () => ({});
export const hc = async () => ({ code: 1 });
export const watchFolder = () => {};
export const notify = (n) => { (host.notes ??= []).push(n); return "n" + host.notes.length; };
export const agents = () => [];
export const panes = () => [];
export const pickFolder = async () => null;
export const keys = () => [];
export const updates = () => ({});
export const terminals = () => [];
export const focused = () => null;
export const setAgentOrder = () => {};

export async function launchWorkspace(args, record) {
  host.workspace = record;
  host.spaces.push({ id: "added", ...args });
  run("space.new", args);
  return "added";
}
