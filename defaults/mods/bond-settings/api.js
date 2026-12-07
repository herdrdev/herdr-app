// bond-app API client for the bond-* mods (same file in each mod: mods cannot import
// from another mod's folder). It reads the D13 token from its file, never stores it on
// disk, and calls the orchestrator's local API with `Authorization: Bearer`.
import { readTextFile, home, hc, window as win, language } from "herdr";
import { CONFIG } from "./config.js";

let token = null;

function tokenPath() {
  return CONFIG.tokenFile || `${home()}/.bond-app/token`;
}

async function getToken() {
  if (token) return token;
  const path = tokenPath();
  const text = await readTextFile(path);
  if (!text || !text.trim()) {
    throw new Error(`no hay token en ${path}: ¿está arrancado el orquestador (npm start)?`);
  }
  token = text.trim();
  return token;
}

/** Call the API: `api("/tickets")`, `api("/runs", { method: "POST", body: {...} })`. */
export async function api(path, opts = {}) {
  const auth = await getToken();
  // The orchestrator answers its messages in Bond's language.
  const headers = { Authorization: `Bearer ${auth}`, "Accept-Language": language() };
  const init = { method: opts.method || "GET", headers };
  if (opts.body !== undefined) {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(opts.body);
  }
  const res = await fetch(`${CONFIG.api}${path}`, init);
  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = null;
  }
  if (!res.ok) {
    // A rotated token (orchestrator data dir recreated): read it again next time.
    if (res.status === 401) token = null;
    throw new Error((data && data.error) || `HTTP ${res.status}`);
  }
  return data;
}

/** `hc get <address> --json` -> { state, status } of a run's agent terminal. */
export async function hcGet(address) {
  const r = await hc(["get", address, "--json"]);
  if (r.code !== 0) throw new Error(r.stderr || `hc get ${address} failed`);
  const info = JSON.parse(r.stdout);
  // hc 0.1.20 reports the agent status as {app, state}; older cores as a string.
  const st = info.status;
  const status = typeof st === "string" ? st : st && typeof st.state === "string" ? st.state : null;
  return { state: info.state ?? null, status };
}

/** P6: is the orchestrator up? GET /health needs no token, so a token problem is not «down». */
export async function health() {
  const res = await fetch(`${CONFIG.api}/health`);
  if (!res.ok) throw new Error(`HTTP ${res.status}`);
  return true;
}

/** Forget the cached token, so the next call reads its file again (Ajustes «Reconectar»). */
export function resetToken() {
  token = null;
}

/**
 * Why the mods can or cannot talk to the orchestrator, for Ajustes: { state, detail }.
 * state: "ok", "down" (no /health), "no-token" (no token file), "bad-token" (the file's
 * token is not this orchestrator's: usually another --data-dir) or "error".
 */
export async function diagnose() {
  try {
    await health();
  } catch {
    return { state: "down", detail: `${CONFIG.api} no responde` };
  }
  token = null;
  try {
    await api("/setup");
    return { state: "ok", detail: CONFIG.api };
  } catch (e) {
    const msg = String(e?.message ?? e);
    if (msg.startsWith("no hay token")) return { state: "no-token", detail: msg };
    if (/unauthorized|HTTP 401/i.test(msg)) {
      return { state: "bad-token", detail: `el token de ${tokenPath()} no es el de este orquestador (¿arrancado con otro --data-dir?)` };
    }
    return { state: "error", detail: msg };
  }
}

/** The command that starts this orchestrator (written by app:install), or a default. */
export function startCommand() {
  return Array.isArray(CONFIG.start) && CONFIG.start.length ? CONFIG.start : ["bond-orchestrator", "start"];
}

/**
 * `bond-app update` with the same bond-app that starts the orchestrator (CONFIG.start up to
 * «start»), in a shell that stays open so the person reads how it went.
 */
export function updateCommand() {
  return bondAppCommand(["update"], "bond-orchestrator update ha terminado: ya puedes cerrar esta pestaña.");
}

/**
 * `bond-app diagnose` (with --issue: it shows what it will send and asks before opening the
 * issue), with the same data dir the orchestrator uses.
 */
export function diagnoseCommand(issue = false) {
  const start = startCommand();
  const d = start.indexOf("--data-dir");
  const dataDir = d >= 0 && start[d + 1] ? ["--data-dir", start[d + 1]] : [];
  return bondAppCommand(["diagnose", ...dataDir, ...(issue ? ["--issue"] : [])], "Listo: ya puedes cerrar esta pestaña.");
}

/** A bond-app subcommand with the bond-app that starts the orchestrator, in a shell that stays open. */
function bondAppCommand(args, done) {
  const start = startCommand();
  const i = start.indexOf("start");
  const cmd = [...(i > 0 ? start.slice(0, i) : ["bond-orchestrator"]), ...args];
  if (typeof win === "function" && win()?.platform === "windows") {
    const q = (s) => `'${String(s).replace(/'/g, "''")}'`;
    const ps = `& ${cmd.map(q).join(" ")}; Write-Host ''; Write-Host ${q(done)}`;
    return ["powershell", "-NoProfile", "-NoExit", "-Command", ps];
  }
  return ["sh", "-c", `"$@"; echo; echo "${done}"; exec sh`, `bond-orchestrator-${args[0]}`, ...cmd];
}

/** The API's base URL, for messages. */
export function apiUrl() {
  return CONFIG.api;
}
