// The local mm client, path rules and personal projects. Each mod is its own module root, so
// mm-onboard, mm-projects and mm-new-space keep byte-identical copies of this file.
import { exec, home, appHome, readTextFile, writeTextFile, window } from "herdr";
import { join } from "path";

export const SITE = "https://megamind.ogtecnologia.com.br";
export const UNAVAILABLE = "Not available on this hub yet.";
export const PERSONAL = { slug: "pessoal", name: "Personal" };

// Windows paths compare with / and without case, as its file system does.
export const norm = (p) => { const s = (p || "").replace(/\\/g, "/").replace(/\/+$/, ""); return /^[a-z]:\//i.test(s) ? s.toLowerCase() : s; };
export const inside = (cwd, folder) => { const c = norm(cwd), f = norm(folder); return Boolean(c && f) && (c === f || c.startsWith(f + "/")); };

// mm's paths.Resolve: an absolute MEGAMIND_HOME, else ~/.config/megamind (USERPROFILE on Windows).
let root;
export async function mmApi() {
  if (!root) {
    const win = window()?.platform === "windows";
    const env = await (win ? exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "[Console]::Write($env:MEGAMIND_HOME)"]) : exec("printenv", ["MEGAMIND_HOME"]));
    if (env.code !== 0 && (win || env.code !== 1)) throw Error("Could not find mm.");
    const dir = env.stdout.trim();
    if (dir && !(win ? /^(?:[a-z]:[\\/]|\\\\)/i : /^\//).test(dir)) throw Error("MEGAMIND_HOME must be an absolute path.");
    root = dir || join(home(), ".config", "megamind");
  }
  const text = await readTextFile(join(root, "mm", "api.json")).catch(() => null);
  if (!text) return null;
  const api = JSON.parse(text);
  if (!/^http:\/\/127\.0\.0\.1:\d+$/.test(api.url) || !api.token) throw Error("Invalid local mm address.");
  return api;
}

export async function mmCall(api, method, path, body, account) {
  const headers = { Authorization: "Bearer " + api.token, "Content-Type": "application/json", ...(account && { "Megamind-Account": account }) };
  const r = await fetch(api.url + path, { method, headers, body: body && JSON.stringify(body) });
  if (!r.ok) {
    // status and mm's error code let callers tell "mm refused" from "mm is not answering" (no status).
    const e = Error(r.status === 501 ? UNAVAILABLE : r.status === 409 ? "The account or the plan changed. Refresh and try again." : `mm could not finish ${path} (${r.status}).`);
    e.status = r.status;
    e.code = (await r.json().catch(() => null))?.error ?? "";
    throw e;
  }
  return r.status === 204 ? null : r.json();
}

// Folders outside any company, kept by the app in data/mm-personal.json (mm does not know them).
const file = () => join(appHome(), "data", "mm-personal.json");
export async function personalProjects() {
  try { return JSON.parse(await readTextFile(file()) || "[]").filter((p) => p?.folder); } catch { return []; }
}

export async function addPersonal(folder) {
  const before = await readTextFile(file());
  let list;
  try { list = JSON.parse(before ?? "[]"); } catch {}
  if (!Array.isArray(list) || !list.every((p) => typeof p?.folder === "string" && p.folder)) {
    throw Error("Could not read mm-personal.json. Your file was preserved.");
  }
  let p = list.find((x) => norm(x.folder) === norm(folder));
  if (!p) {
    p = { id: "local-" + Date.now().toString(36), title: folder.split(/[\\/]/).filter(Boolean).pop() || folder, folder, personal: true };
    await writeTextFile(file(), JSON.stringify([...list, p], null, 2) + "\n", before);
  }
  return p;
}
