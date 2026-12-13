import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { exec, home, readTextFile, theme, checking, window, props, shared, setShared, openOverlay, closeOverlay } from "herdr";
import { join } from "path";

// Account usage in the bottom bar, like Orca's: "58% 5h · 41% wk" for the account each agent uses.
// The accounts are the agent's (its accounts.json, `/accounts` in an agent); clicking one lists them
// all with their usage and switches through the agent itself, so its locks and the copies it keeps
// for Claude Code and Codex stay right. Without an agent, the Claude Code and Codex logins show.
// Tokens are read on every refresh and never kept; shared("mm.usage") holds only percentages.
const EVERY = 5 * 60 * 1000;
const WEEK = 6 * 24 * 60 * 60; // a window under 6 days is the session one, else weekly
const KEY = "mm.usage";
const PROVIDERS = [
  { id: "anthropic", name: "Claude", icon: "icons/claude.svg", color: "#D97757", usage: claudeUsage, cli: claudeCli },
  { id: "openai-codex", name: "Codex", icon: "mods/mm-usage/codex.svg", usage: codexUsage, cli: codexCli },
];
const win = () => window()?.platform === "windows";

async function env(name) {
  const r = await (win() ? exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `[Console]::Write($env:${name})`]) : exec("printenv", [name])).catch(() => null);
  return r?.code === 0 ? r.stdout.trim() : "";
}

const readJson = async (path) => { const t = await readTextFile(path).catch(() => null); return t ? JSON.parse(t.replace(/^\uFEFF/, "")) : null; };

// The agent's account bucket: { active: {provider: name}, accounts: {provider: {name: credential}} }.
async function bucket() {
  const set = await env("PI_CODING_AGENT_DIR");
  for (const dir of set ? [set] : [join(home(), ".agent"), join(home(), ".pi", "agent")]) {
    const b = await readJson(join(dir, "accounts.json")).catch(() => null);
    if (b?.accounts) return b;
  }
  return null;
}

async function claudeUsage(token) {
  const r = await fetch("https://api.anthropic.com/api/oauth/usage", {
    headers: { Authorization: "Bearer " + token, "anthropic-beta": "oauth-2025-04-20", "User-Agent": "claude-code/2.1.0" },
  });
  if (!r.ok) return { error: r.status === 401 ? "expired" : `unavailable (${r.status})` };
  const d = await r.json();
  const w = (x) => x && Number.isFinite(x.utilization) ? { used: x.utilization, resets: Date.parse(x.resets_at) || null } : null;
  // No five-hour window means no session has started yet: nothing used.
  return { session: w(d.five_hour) ?? { used: 0, resets: null }, weekly: w(d.seven_day) };
}

async function codexUsage(token, accountId) {
  const r = await fetch("https://chatgpt.com/backend-api/wham/usage", {
    headers: { Authorization: "Bearer " + token, ...(accountId && { "ChatGPT-Account-Id": accountId }), "User-Agent": "codex_cli_rs" },
  });
  if (!r.ok) return { error: r.status === 401 ? "expired" : `unavailable (${r.status})` };
  const d = await r.json();
  const out = {};
  for (const w of [d.rate_limit?.primary_window, d.rate_limit?.secondary_window]) {
    if (w && Number.isFinite(w.used_percent)) out[(w.limit_window_seconds ?? 0) < WEEK ? "session" : "weekly"] = { used: w.used_percent, resets: w.reset_at ? w.reset_at * 1000 : null };
  }
  return out;
}

// The logins Claude Code and Codex use: also the agent's active account, freshest when it renewed there.
async function claudeCli() {
  if (window()?.platform === "macos") {
    const r = await exec("security", ["find-generic-password", "-s", "Claude Code-credentials", "-w"], { timeout: 5000 }).catch(() => null);
    const token = r?.code === 0 && JSON.parse(r.stdout).claudeAiOauth?.accessToken;
    if (token) return { token };
  }
  const token = (await readJson(join(home(), ".claude", ".credentials.json")).catch(() => null))?.claudeAiOauth?.accessToken;
  return token ? { token } : null;
}

async function codexCli() {
  const t = (await readJson(join(home(), ".codex", "auth.json")).catch(() => null))?.tokens;
  return t?.access_token ? { token: t.access_token, accountId: t.account_id } : null;
}

async function load() {
  const b = await bucket().catch(() => null);
  return Promise.all(PROVIDERS.map(async (p) => {
    const names = Object.keys(b?.accounts?.[p.id] ?? {});
    const cli = await p.cli().catch(() => null);
    const read = async (token, accountId) => token ? p.usage(token, accountId).catch(() => ({ error: "unavailable" })) : { error: "signed out" };
    let accounts = await Promise.all(names.map(async (name) => {
      const cred = b.accounts[p.id][name];
      const active = b.active?.[p.id] === name;
      let u = await read(cred.access, cred.accountId);
      if (u.error === "expired" && active && cli) u = await read(cli.token, cli.accountId);
      return { name, active, switchable: true, ...u };
    }));
    if (!accounts.length && cli) accounts = [{ name: p.name + " login", active: true, switchable: false, ...await read(cli.token, cli.accountId) }];
    return { id: p.id, accounts };
  })).then((list) => list.filter((p) => p.accounts.length));
}

// Switches through the agent's own `/accounts use`, in RPC mode so its answer comes back.
async function use(provider, name) {
  if (!/^[\w.@+-]+$/.test(name) || !/^[\w-]+$/.test(provider)) throw Error("This account name can't be switched from here.");
  const line = JSON.stringify({ type: "prompt", message: `/accounts use ${provider} ${name}` });
  const r = win()
    ? await exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", `'${line.replace(/'/g, "''")}' | agent --mode rpc --no-session`], { timeout: 60000 })
    : await exec("sh", ["-c", 'printf "%s\\n" "$1" | agent --mode rpc --no-session', "sh", line], { timeout: 60000 });
  const notes = r.stdout.split("\n").map((l) => { try { return JSON.parse(l); } catch { return null; } }).filter((e) => e?.method === "notify");
  const failed = notes.find((e) => e.notifyType === "error");
  if (failed || !notes.length) throw Error(failed?.message ?? (r.stderr.trim() || "The agent did not answer."));
}

const pct = (w) => Math.round(Math.max(0, Math.min(100, w.used)));
const label = (a) => a.error ?? ([a.session && `${pct(a.session)}% 5h`, a.weekly && `${pct(a.weekly)}% wk`].filter(Boolean).join(" · ") || "no limits");
const tightest = (a) => [a.session, a.weekly].filter(Boolean).sort((x, y) => y.used - x.used)[0];
const when = (ms) => {
  const d = new Date(ms), time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === new Date().toDateString() ? time : d.toLocaleDateString([], { weekday: "short" }) + " " + time;
};
const resets = (a) => [a.session?.resets && `5h resets ${when(a.session.resets)}`, a.weekly?.resets && `week resets ${when(a.weekly.resets)}`].filter(Boolean).join(" · ");

function bar(a, t, width) {
  const b = tightest(a);
  const fill = b && pct(b) >= 90 ? t.blocked : b && pct(b) >= 75 ? t.working : t.muted;
  return div().w(width).h(4).flex_none().rounded(2).bg(t.hover).overflow_hidden()
    .when(Boolean(b), (el) => el.child(div().h_full().w(Math.max(2, width * pct(b) / 100)).rounded(2).bg(fill)));
}

export default class MegamindUsage extends View {
  init(_props, cx) {
    this.menu = props()?.menu ?? null; // a provider id in the account popup
    if (checking() || this.menu) return;
    cx.timer.after(0, (cx) => this.refresh(cx));
    cx.timer.every(EVERY, (cx) => this.refresh(cx));
  }

  refresh(cx) {
    if (this.busy) return;
    this.busy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      const providers = await load().catch(() => null);
      if (providers) setShared(KEY, { at: Date.now(), providers });
      this.busy = false;
      cx.notify();
    });
  }

  switchTo(provider, name, cx) {
    this.switching = name;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await use(provider, name);
        setShared(KEY, { at: Date.now(), providers: await load() });
        closeOverlay(props().overlay);
      } catch (e) {
        this.error = e.message;
      }
      this.switching = null;
      cx.notify();
    });
  }

  render() {
    const t = theme();
    const providers = shared(KEY)?.providers ?? [];
    return this.menu ? this.renderMenu(t, providers.find((p) => p.id === this.menu)) : this.renderBar(t, providers);
  }

  renderBar(t, providers) {
    if (!providers.length) return div().size_full();
    const item = (p) => {
      const meta = PROVIDERS.find((x) => x.id === p.id);
      const a = p.accounts.find((x) => x.active) ?? p.accounts[0];
      const more = p.accounts.length > 1 ? ` · ${p.accounts.length} accounts, click to switch` : "";
      return h_flex().id("usage-" + p.id).gap(6).items_center().px(6).py(3).rounded(5).cursor_pointer().hover((s) => s.bg(t.hover))
        .tooltip([`${meta.name}: ${a.name}`, resets(a)].filter(Boolean).join(" · ") + more)
        .on_click(() => openOverlay({ mod: "mm-usage", kind: "popup", width: 300, height: 64 + 30 * p.accounts.length, props: { menu: p.id } }))
        .child(svg(meta.icon).size(12).flex_none().text_color(meta.color ?? t.foreground))
        .child(bar(a, t, 44))
        .child(div().text_size(11).text_color(t.muted).child(label(a)));
    };
    return h_flex().size_full().px(8).gap(8).items_center().justify_end()
      .children(providers.map(item))
      .child(div().id("usage-refresh").p(3).rounded(4).cursor_pointer().hover((s) => s.bg(t.hover)).tooltip("Refresh usage")
        .on_click((_e, cx) => this.refresh(cx))
        .child(this.busy
          ? svg("mods/workspace-chrome/spinner.svg").size(11).text_color(t.muted).spin(900)
          : svg("mods/mm-usage/refresh.svg").size(11).text_color(t.muted)));
  }

  renderMenu(t, p) {
    const meta = PROVIDERS.find((x) => x.id === this.menu);
    const row = (a) => h_flex().id("acct-" + a.name).gap(8).items_center().px(8).h(30).rounded(5)
      .when(a.switchable && !a.active && !this.switching, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click((_e, cx) => this.switchTo(p.id, a.name, cx)))
      .tooltip(a.error === "expired" ? "Its sign-in renews when an agent uses it." : resets(a) || a.name)
      .child(div().w(12).flex_none().child(this.switching === a.name
        ? svg("mods/workspace-chrome/spinner.svg").size(11).text_color(t.muted).spin(900)
        : a.active ? svg("mods/workspace-chrome/check.svg").size(12).text_color(t.foreground) : div()))
      .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(a.active ? t.foreground : t.muted).child(a.name))
      .child(bar(a, t, 36))
      .child(div().flex_none().text_size(11).text_color(t.muted).child(label(a)));
    return v_flex().size_full().p(6).gap(2)
      .child(div().px(8).pt(2).pb(4).text_size(11).text_color(t.muted).child(`${meta.name} accounts`))
      .children((p?.accounts ?? []).map(row))
      .child(div().px(8).pt(4).text_size(11).text_color(this.error ? t.blocked : t.dim ?? t.muted)
        .child(this.error ?? (p?.accounts.some((a) => a.switchable) ? "Agents use the new account from their next request." : "Sign in with /login in an agent, then /accounts save.")));
  }
}
