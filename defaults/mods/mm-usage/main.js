import { View, div, svg } from "gpui-kit";
import { h_flex } from "gpui-base";
import { exec, home, readTextFile, theme, checking, window } from "herdr";
import { join } from "path";

// Usage of the Claude and Codex accounts signed in on this computer, like Orca's status bar:
// "58% 5h · 41% wk" with one bar for the tighter window. Tokens are read from each CLI's own login on every refresh and never kept.
const EVERY = 5 * 60 * 1000;
const MIN = 60, WEEK = 6 * 24 * 60 * 60; // a window under 6 days is the session one, else weekly

async function claudeToken() {
  if (window()?.platform === "macos") {
    const r = await exec("security", ["find-generic-password", "-s", "Claude Code-credentials", "-w"], { timeout: 5000 }).catch(() => null);
    const token = r?.code === 0 && JSON.parse(r.stdout).claudeAiOauth?.accessToken;
    if (token) return token;
  }
  const file = await readTextFile(join(home(), ".claude", ".credentials.json")).catch(() => null);
  return file ? JSON.parse(file).claudeAiOauth?.accessToken : null;
}

async function claude() {
  const token = await claudeToken().catch(() => null);
  if (!token) return null;
  const r = await fetch("https://api.anthropic.com/api/oauth/usage", {
    headers: { Authorization: "Bearer " + token, "anthropic-beta": "oauth-2025-04-20", "User-Agent": "claude-code/2.1.0" },
  });
  if (!r.ok) return { error: r.status === 401 ? "Sign in again in Claude Code" : `Usage unavailable (${r.status})` };
  const d = await r.json();
  const win = (w) => w && Number.isFinite(w.utilization) ? { used: w.utilization, resets: Date.parse(w.resets_at) || null } : null;
  // No five-hour window means no session has started yet: nothing used.
  return { session: win(d.five_hour) ?? { used: 0, resets: null }, weekly: win(d.seven_day) };
}

async function codex() {
  const file = await readTextFile(join(home(), ".codex", "auth.json")).catch(() => null);
  const tokens = file && JSON.parse(file).tokens;
  if (!tokens?.access_token) return null;
  const r = await fetch("https://chatgpt.com/backend-api/wham/usage", {
    headers: { Authorization: "Bearer " + tokens.access_token, ...(tokens.account_id && { "ChatGPT-Account-Id": tokens.account_id }), "User-Agent": "codex_cli_rs" },
  });
  if (!r.ok) return { error: r.status === 401 ? "Sign in again in Codex" : `Usage unavailable (${r.status})` };
  const d = await r.json();
  const out = {};
  for (const w of [d.rate_limit?.primary_window, d.rate_limit?.secondary_window]) {
    if (!w || !Number.isFinite(w.used_percent)) continue;
    out[(w.limit_window_seconds ?? 0) < WEEK ? "session" : "weekly"] = { used: w.used_percent, resets: w.reset_at ? w.reset_at * 1000 : null };
  }
  return out;
}

const PROVIDERS = [
  { id: "claude", name: "Claude", icon: "icons/claude.svg", color: "#D97757", read: claude },
  { id: "codex", name: "Codex", icon: "mods/mm-usage/codex.svg", read: codex },
];

const pct = (w) => Math.round(Math.max(0, Math.min(100, w.used)));
const when = (ms) => {
  const d = new Date(ms), today = d.toDateString() === new Date().toDateString();
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return today ? time : d.toLocaleDateString([], { weekday: "short" }) + " " + time;
};

export default class MegamindUsage extends View {
  init(_props, cx) {
    this.usage = {}; // provider id -> { session, weekly } | { error }
    if (checking()) return;
    this.refresh(cx);
    cx.timer.every(EVERY, (cx) => this.refresh(cx));
  }

  refresh(cx) {
    if (this.busy) return;
    this.busy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      const got = await Promise.all(PROVIDERS.map((p) => p.read().catch(() => ({ error: "Usage unavailable" }))));
      this.usage = Object.fromEntries(PROVIDERS.map((p, i) => [p.id, got[i]]).filter(([, u]) => u));
      this.busy = false;
      cx.notify();
    });
  }

  render() {
    const t = theme();
    const shown = PROVIDERS.filter((p) => this.usage[p.id]);
    if (!shown.length) return div().size_full();
    const item = (p) => {
      const u = this.usage[p.id];
      const parts = [u.session && `${pct(u.session)}% 5h`, u.weekly && `${pct(u.weekly)}% wk`].filter(Boolean);
      // One bar per account, for whichever window is closest to its limit.
      const bar = [u.session, u.weekly].filter(Boolean).sort((a, b) => b.used - a.used)[0];
      const fill = bar && pct(bar) >= 90 ? t.blocked : bar && pct(bar) >= 75 ? t.working : t.muted;
      const tip = u.error ? `${p.name}: ${u.error}` : [p.name, u.session?.resets && `5h resets ${when(u.session.resets)}`, u.weekly?.resets && `week resets ${when(u.weekly.resets)}`].filter(Boolean).join(" · ");
      return h_flex().id("usage-" + p.id).gap(6).items_center().tooltip(tip)
        .child(svg(p.icon).size(12).flex_none().text_color(p.color ?? t.foreground))
        .when(Boolean(bar), (el) => el.child(div().w(44).h(4).rounded(2).bg(t.hover).overflow_hidden()
          .child(div().h_full().w(Math.max(2, 44 * pct(bar) / 100)).rounded(2).bg(fill))))
        .child(div().text_size(11).text_color(t.muted).child(u.error ? "sign in" : parts.join(" · ") || "no limits"));
    };
    return h_flex().size_full().px(12).gap(16).items_center().justify_end()
      .children(shown.map(item))
      .child(div().id("usage-refresh").p(3).rounded(4).cursor_pointer().hover((s) => s.bg(t.hover)).tooltip("Refresh usage")
        .on_click((_e, cx) => this.refresh(cx))
        .child(this.busy
          ? svg("mods/workspace-chrome/spinner.svg").size(11).text_color(t.muted).spin(900)
          : svg("mods/mm-usage/refresh.svg").size(11).text_color(t.muted)));
  }
}
