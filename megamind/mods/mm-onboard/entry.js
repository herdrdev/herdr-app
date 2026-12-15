// First run and recovery: what the local mm says about itself, the sign-in and each team, and when
// to ask it to sync. No host imports, so dev/entry.test.mjs runs it under Node. mm-onboard and
// mm-projects keep byte-identical copies of this file (each mod is its own module root).

export const SITE = "https://megamind.ogtecnologia.com.br";

// Site pages a person may need. The browser has to be signed in as the account mm uses.
export const PAGES = { home: "/app#convites", download: "/baixar", team: (slug) => "/companies/" + encodeURIComponent(slug) };

// mm's own site (status.site) when it is a plain https origin (http only on this computer, for
// development), else the release default. Paths never carry codes, tokens or emails.
export function siteUrl(status, path = "/") {
  let origin = SITE;
  try {
    const u = new URL(status?.site ?? "");
    const local = u.protocol === "http:" && (u.hostname === "127.0.0.1" || u.hostname === "localhost");
    if ((u.protocol === "https:" || local) && !u.username && !u.password) origin = u.origin;
  } catch {}
  return origin + (path.startsWith("/") ? path : "/" + path);
}

// A technical message, safe and short enough to show: no tokens, long ids, or URL paths and queries.
export function scrub(text, max = 160) {
  const s = String(text ?? "")
    .replace(/https?:\/\/[^\s"'<>]+/gi, (u) => { try { return new URL(u).host; } catch { return "…"; } })
    .replace(/\b(bearer|token|secret|password|assertion)(["'\s:=]+)[^\s"',;&]+/gi, "$1$2…")
    .replace(/[A-Za-z0-9_\-+/=.]{32,}/g, "…")
    .replace(/\s+/g, " ").trim();
  return s.length > max ? s.slice(0, max - 1) + "…" : s;
}

// One team as this computer sees it. directory_state (newer mm) says where the site is with the
// membership; enrolled says this computer has a device on the team's hub; sync_error is mm's last
// failure. Older mm sends no directory_state: then only enrolled and sync_error count.
export const TEAM = {
  ready: { label: "Connected", tone: "done", detail: "" },
  connecting: { label: "Connecting", tone: "working", detail: "Megamind is connecting this computer to the team. This updates on its own." },
  pending: { label: "Joining", tone: "working", detail: "Invite accepted. The team's server hasn't added you yet; this updates on its own." },
  link_required: { label: "Needs review", tone: "blocked", detail: "The team's server already has an earlier profile for you. A team admin has to review the link before you can join." },
  failed: { label: "Not connected", tone: "blocked", detail: "The team's server couldn't add you. Check again later, or ask a team admin." },
  error: { label: "Not connected", tone: "blocked", detail: "Megamind couldn't connect this computer to the team yet. It keeps retrying." },
};

export function teamState(c) {
  const ds = c?.directory_state, error = c?.sync_error ? scrub(c.sync_error) : "";
  // The directory's word wins when it blocks; a device that works stays usable while a later
  // membership change is still on its way ("pending" with enrolled). Unknown values are ignored.
  const state = ds === "link_required" || ds === "failed" ? ds
    : c?.stream === "denied" ? "error"
    : c?.enrolled ? "ready"
      : ds === "pending" ? "pending"
        : error ? "error" : "connecting";
  // Enrollment alone does not prove that live updates have connected.
  const live = state === "ready" && c?.stream === "sse";
  const display = state === "ready" && !live
    ? { label: "Registered", tone: "working", detail: "This computer is registered. Live updates are not confirmed yet." }
    : TEAM[state];
  return { live, slug: c?.slug ?? "", name: c?.name || c?.slug || "Team", role: c?.role ?? "", state, usable: state === "ready",
    error: state === "ready" ? "" : error, ...display };
}

// What stands between the person and their teams, in the order they can fix it.
//   checking | missing | stopped | starting | api_error | signed_out | login_pending | login_failed | signed_in
export function diagnose({ api, apiError, status, statusError, installed, starting = false }) {
  if (apiError) return { kind: "api_error", detail: scrub(apiError.message ?? apiError) };
  if (statusError) {
    // An HTTP answer means mm runs and refused; no answer means the address in api.json is stale.
    if (statusError.status) return { kind: "api_error", detail: scrub(statusError.message ?? statusError) };
    return { kind: starting ? "starting" : installed === false ? "missing" : "stopped" };
  }
  if (!api) return { kind: starting ? "starting" : installed === true ? "stopped" : installed === false ? "missing" : "checking" };
  if (!status) return { kind: "checking" };
  if (status.signed_in) return { kind: "signed_in", email: status.account?.email ?? "", account: status.account?.id ?? "" };
  const login = status.login ?? {};
  if (login.state === "pending") return { kind: "login_pending" };
  if (login.state === "failed") return { kind: "login_failed", detail: scrub(login.error) || "Sign-in failed. Try again." };
  return { kind: "signed_out", email: status.account?.email ?? "" };
}

// POST /v1/sync asks mm to read the site again; GET /v1/companies only reads what mm knows.
// Syncs are spaced across mods by a shared timestamp (last/mark): automatic ones by SYNC_GAP, a
// click by MANUAL_GAP. Within the gap, or with an older mm that has no /v1/sync, it only reads.
export const SYNC_GAP = 15000;
export const MANUAL_GAP = 4000;

export class TeamSync {
  constructor({ call, now = () => Date.now(), last = () => 0, mark = () => {} }) {
    this.call = call;
    this.now = now;
    this.last = last;
    this.mark = mark;
    this.running = null;
  }

  read() { return this.call("GET", "/v1/companies"); }

  // { companies, synced, error }: error is a sync that failed while the read still worked (some
  // team failed, or the site is unreachable); the per-team causes are in each sync_error.
  refresh({ manual = false } = {}) {
    if (this.running) return this.running;
    const t = this.now(), last = Number(this.last()) || 0;
    const due = last > t || t - last >= (manual ? MANUAL_GAP : SYNC_GAP); // a clock set back never blocks
    this.running = (async () => {
      if (!due) return { companies: await this.read(), synced: false };
      this.mark(t);
      try {
        return { companies: await this.call("POST", "/v1/sync", {}), synced: true };
      } catch (e) {
        if (e?.status === 404 || e?.status === 405) return { companies: await this.read(), synced: false }; // older mm
        if (!e?.status || e.status >= 500 || e.status === 409) return { companies: await this.read(), synced: true, error: e };
        throw e;
      }
    })().finally(() => { this.running = null; });
    return this.running;
  }
}

// After the person goes to the browser (an invite, the team page): check again when the window
// comes back, and on a widening schedule meanwhile, then leave it to mm's own one-minute loop.
export const FOLLOW_UP = [5000, 10000, 20000, 40000, 80000, 160000, 300000];

export class FollowUp {
  constructor(now = () => Date.now()) { this.now = now; this.next = null; }
  start() { this.step = 0; this.away = false; this.next = this.now() + FOLLOW_UP[0]; }
  stop() { this.next = null; }
  get active() { return this.next !== null; }
  // "manual" when the window is back (the person is looking), "auto" on schedule, else null.
  tick(windowActive) {
    if (this.next === null) return null;
    if (windowActive === false) { this.away = true; }
    else if (this.away) { this.away = false; return "manual"; }
    if (this.now() < this.next) return null;
    this.step++;
    this.next = this.step < FOLLOW_UP.length ? this.now() + FOLLOW_UP[this.step] : null;
    return "auto";
  }
}

// The sync failed but no team explains it: the site (or the network) did not answer.
export function syncNote(error, teams) {
  if (!error) return "";
  if (teams.some((t) => t.error || !t.usable)) return "";
  return "Couldn't reach the Megamind site just now. Showing what this computer knew last.";
}

// Technical fallback only; the main path is the download page.
export function installCommand(platform, status) {
  return platform === "windows" ? `irm ${siteUrl(status, "/install.ps1")} | iex` : `curl -fsSL ${siteUrl(status, "/install.sh")} | sh`;
}
