// Sessions that other sessions opened, as mm sees them (GET /v1/local/sessions, mm >= 0.4.0):
// who opened each one, whether it runs in a terminal or in the background (headless), and its
// state. Terminals the Desktop already lists need nothing from here; this covers the background
// ones, which only mm can close or bring to a tab. Without that mm, the list stays empty.
import { exec, home, readTextFile, run, window as appWindow } from "herdr";
import { join } from "path";

let root;
async function endpoint() {
  if (!root) {
    const win = appWindow()?.platform === "windows";
    const env = await (win ? exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "[Console]::Write($env:MEGAMIND_HOME)"]) : exec("printenv", ["MEGAMIND_HOME"]));
    if (env.code !== 0 && (win || env.code !== 1)) return null;
    const dir = env.stdout.trim();
    if (dir && !(win ? /^(?:[a-z]:[\\/]|\\\\)/i : /^\//).test(dir)) return null;
    root = dir || join(home(), ".config", "megamind");
  }
  const ep = JSON.parse((await readTextFile(join(root, "mm", "api.json"))) || "null");
  return ep && /^http:\/\/127\.0\.0\.1:\d+$/.test(ep.url) && ep.token ? ep : null;
}

async function call(path, method = "GET") {
  const ep = await endpoint();
  if (!ep) throw Error("The local mm is not available.");
  const r = await fetch(ep.url + path, { method, headers: { Authorization: "Bearer " + ep.token } });
  const body = await r.json().catch(() => null);
  if (!r.ok) throw Error(body?.message || body?.error || `mm answered ${r.status}`);
  return body;
}

const uuid = /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

export class MmSessions {
  constructor(cx) {
    this.items = [];
    this.busy = new Set();
    // Off the first render: the list is only for background sessions, never urgent.
    cx.timer.after(1500, cx => this.refresh(cx));
    cx.timer.every(10000, cx => { if (appWindow()?.visible) this.refresh(cx); });
  }

  refresh(cx) {
    if (this.loading) return;
    this.loading = true;
    cx.spawn(async cx => {
      try {
        const list = await call("/v1/local/sessions");
        const items = Array.isArray(list?.items) ? list.items.filter(s => uuid.test(s?.session_id ?? "")) : [];
        if (JSON.stringify(items) !== JSON.stringify(this.items)) { this.items = items; cx.notify(); }
      } catch {
        if (this.items.length) { this.items = []; cx.notify(); }
      } finally { this.loading = false; }
    });
  }

  // Background (headless) sessions: only mm sees them.
  background() { return this.items.filter(s => s.visibility === "background"); }

  terminalOf(id) { return this.items.find(s => s.session_id === id)?.terminal ?? null; }

  // The name mm knows for a terminal's session (the opener's title).
  labelOf(address) { return this.items.find(s => s.terminal === address)?.label ?? null; }

  status(s) {
    return s.activity === "working" ? "working" : s.activity === "done" ? "done" : "idle";
  }

  // Close: mm ends the headless Agent; the history stays (pi --session <id>).
  close(s, cx) { this.act(s, cx, "close"); }

  // Bring to a tab: mm stops the headless Agent and the session resumes in a normal tab.
  surface(s, cx) {
    this.act(s, cx, "surface", out => {
      if (Array.isArray(out?.argv) && out.argv.length) run("tab.new", { name: s.label?.slice(0, 60), folder: out.cwd || s.cwd, argv: out.argv, focus: true });
    });
  }

  act(s, cx, what, then) {
    if (this.busy.has(s.session_id)) return;
    this.busy.add(s.session_id);
    cx.notify();
    cx.spawn(async cx => {
      try { then?.(await call(`/v1/local/sessions/${s.session_id}/${what}`, "POST")); }
      catch (e) { console.warn(`mm session ${what}`, e); }
      finally {
        this.busy.delete(s.session_id);
        this.refresh(cx);
        cx.notify();
      }
    });
  }
}
