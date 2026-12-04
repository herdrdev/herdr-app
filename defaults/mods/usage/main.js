// AI token usage, cost and limits across agents, read from the codeburn CLI
// (https://github.com/getagentseal/codeburn), which parses each agent's local sessions.
// One chart: tokens (or cost) per day, with the Pulse mod's daily activity drawn over it.
// ponytail: one exec per refresh; `codeburn serve` (resident stdio server) if startup cost hurts.

import { View, div, PathBuilder } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { exec, theme, settings, checking, shared } from "herdr";

const PERIODS = [["today", "Today"], ["week", "7 Days"], ["30days", "30 Days"], ["month", "This Month"], ["all", "6 Months"], ["lifetime", "Lifetime"]];
const CHART_DAYS = { today: 14, week: 14, "30days": 30, month: 30, all: 90, lifetime: 120 };
const REFRESH = 5 * 60 * 1000;
const ORANGE = "#ff8a3d"; // codeburn's brand color; ANSI has no orange
// Pulse's activity types, as it shares them (shared "pulse.activity").
const EVENTS = [["commits", "commits"], ["opened", "PRs opened"], ["merged", "PRs merged"], ["reviews", "reviews"], ["runs", "workflow runs"], ["comments", "comments"], ["other", "branches & releases"]];
const TABS = [["models", "Models"], ["projects", "Projects"], ["agents", "Agents"], ["activity", "Activity"], ["tools", "Tools"], ["mcp", "MCP"], ["skills", "Skills"], ["workflow", "Workflow"]];

const money = (n) => { n = n ?? 0; return `$${n >= 1 || n === 0 ? n.toFixed(2) : n.toFixed(3)}`; };
const grouped = (n) => String(Math.round(n ?? 0)).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
const short = (n) => {
  n = n ?? 0;
  return n >= 1e9 ? `${(n / 1e9).toFixed(1)}B` : n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}K` : String(Math.round(n));
};
const pct = (r) => (r == null ? "–" : `${(r * 100).toFixed(r === 1 ? 0 : 1)}%`);
const cacheHit = (r) => {
  const all = (r.inputTokens ?? 0) + (r.cacheReadTokens ?? 0) + (r.cacheWriteTokens ?? 0);
  return all ? (r.cacheReadTokens ?? 0) / all : null;
};
const minutes = (ms) => (ms == null ? "–" : ms < 60000 ? `${Math.round(ms / 1000)}s` : `${Math.round(ms / 60000)}m`);
const byCost = (rows) => [...(rows ?? [])].sort((a, b) => (b.cost ?? 0) - (a.cost ?? 0));
const tint = (c, a) => `${(c ?? "#888888").slice(0, 7)}${a}`;
const tokensOf = (r) => (r?.inputTokens ?? 0) + (r?.outputTokens ?? 0) + (r?.cacheReadTokens ?? 0) + (r?.cacheWriteTokens ?? 0);
// Local calendar day, the way codeburn and Pulse key their days.
const dayKey = (ms) => { const d = new Date(ms); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`; };
const dayName = (key) => new Date(`${key}T12:00:00`).toDateString().slice(0, 10);
const until = (iso) => {
  const m = Math.floor((Date.parse(iso) - Date.now()) / 60000);
  if (!(m > 0)) return "now";
  const h = Math.floor(m / 60);
  return h >= 24 ? `${Math.floor(h / 24)}d ${h % 24}h` : h >= 1 ? `${h}h ${m % 60}m` : `${m}m`;
};
const remember = (k, v) => { try { localStorage.setItem(k, v); } catch {} };
const recall = (k, d) => { try { return localStorage.getItem(k) ?? d; } catch { return d; } };

// The last n days, oldest first, with the days codeburn has nothing for as zeros.
function series(daily, n, now = Date.now()) {
  const by = new Map((daily ?? []).map((d) => [d.date, d]));
  return Array.from({ length: n }, (_, i) => {
    const key = dayKey(now - (n - 1 - i) * 86400000), d = by.get(key);
    return { key, cost: d?.cost ?? 0, calls: d?.calls ?? 0, tokens: tokensOf(d) };
  });
}

export default class Usage extends View {
  init(_props, cx) {
    this.period = "today"; this.data = null; this.error = null; this.quota = null; this.pick = null;
    this.metric = recall("usage.metric", "tokens"); this.overlay = recall("usage.overlay", "on") === "on"; this.tab = recall("usage.tab", "models");
    if (checking()) return;
    this.reload(cx);
    cx.timer.every(REFRESH, (cx) => this.reload(cx));
  }

  reload(cx) { this.refresh(cx); this.refreshQuota(cx); }

  refresh(cx) {
    if (this.loading) return;
    this.loading = true;
    const period = this.period;
    cx.spawn(async (cx) => {
      try {
        const r = await exec("codeburn", ["status", "--format", "menubar-json", "--period", period], { timeout: 120000 });
        if (period !== this.period) return;
        if (r.code !== 0) { this.error = r.stderr.trim() || `codeburn exited with ${r.code}`; return; }
        this.data = JSON.parse(r.stdout); this.error = null;
      } catch (e) {
        this.error = /not found|no such file|cannot start|ENOENT/i.test(String(e))
          ? "codeburn is not installed: npm i -g codeburn" : String(e);
      } finally { this.loading = false; cx.notify(); }
    });
  }

  // Each signed-in tool's limit windows. An older codeburn has no quota: the card then says so.
  refreshQuota(cx) {
    if (this.quotaLoading) return;
    this.quotaLoading = true;
    cx.spawn(async (cx) => {
      try {
        const r = await exec("codeburn", ["quota", "--format", "json"], { timeout: 60000 });
        const providers = r.code === 0 ? JSON.parse(r.stdout).providers : null;
        this.quota = Array.isArray(providers) ? providers : null;
      } catch { this.quota = null; } finally { this.quotaLoading = false; cx.notify(); }
    });
  }

  select(period, cx) {
    if (period === this.period) return;
    this.period = period; this.data = null; this.loading = false; this.pick = null;
    this.refresh(cx);
    cx.notify();
  }

  render(cx) {
    const t = theme(), d = this.data, c = d?.current;
    const font = settings().font_family ?? "JetBrains Mono";
    const COST = t.ansi3, DIM = t.dim;
    const ACTIVITY = { coding: t.ansi12, feature: t.ansi2, refactoring: t.ansi3, exploration: t.ansi6, debugging: t.ansi1,
      build: t.ansi2, testing: t.ansi5, brainstorming: t.ansi13, conversation: DIM, general: DIM };
    const activityColor = (r) => ACTIVITY[Object.keys(ACTIVITY).find((k) => (r.rawCategory ?? "").startsWith(k))] ?? t.foreground;

    const header = h_flex().h(36).flex_none().px(14).gap(18).items_center().border_b(1).border_color(t.border)
      .children(PERIODS.map(([p, label]) => {
        const on = p === this.period;
        return div().id(`period-${p}`).cursor_pointer().text_color(on ? ORANGE : DIM).when(on, (e) => e.font_bold())
          .hover((s) => s.text_color(on ? ORANGE : t.foreground))
          .on_click((_e, cx) => this.select(p, cx)).child(on ? `[ ${label} ]` : label);
      }))
      .child(div().flex_1())
      .when(this.loading, (e) => e.child(div().text_color(DIM).child("refreshing…")))
      .child(div().id("refresh").cursor_pointer().text_color(ORANGE).font_bold().hover((s) => s.opacity(0.8))
        .on_click((_e, cx) => { this.reload(cx); cx.notify(); }).child("[r] Refresh"));

    const body = v_flex().id("usage-body").flex_1().min_h(0).p(12).gap(10).overflow_y_scrollbar();
    if (!c) {
      return this.frame(t, font, header, body.child(div().text_color(this.error ? t.ansi1 : DIM)
        .child(this.error || "Loading… (codeburn reads every agent's sessions, the first run can take a while)")));
    }

    const card = (id, color, ...children) => v_flex().id(id).min_w(0).px(14).py(12).gap(10).rounded(8).border_1().border_color(color ?? t.border).children(children);
    const chip = (id, text, on, onClick, color) => h_flex().id(id).h(24).px(10).items_center().rounded(12).cursor_pointer().text_size(11.5)
      .border_1().border_color(on ? (color ?? t.muted) : t.border).bg(on ? t.selected : t.background).text_color(on ? t.foreground : t.muted)
      .hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(onClick).child(text);
    const stat = (value, label, color) => v_flex().child(div().text_size(20).font_bold().text_color(color ?? t.foreground).child(value))
      .child(div().text_size(11).text_color(DIM).child(label));
    const meter = (frac, color, w = 240) => div().w(w).h(6).rounded(3).bg(t.border).child(div().w(Math.round(w * Math.min(1, Math.max(0, frac)))).h(6).rounded(3).bg(color));

    // ---- the chart: tokens or cost per day, Pulse's activity over it ----
    const days = series(d.history?.daily, CHART_DAYS[this.period] ?? 30);
    const act = shared("pulse.activity"), hasAct = Boolean(act) && typeof act === "object";
    const events = days.map((x) => act?.[x.key]?.total ?? 0);
    const vals = days.map((x) => (this.metric === "cost" ? x.cost : x.tokens));
    const fmtVal = this.metric === "cost" ? (v) => money(v).replace(/\.0+$/, "") : short;
    const top = Math.max(...vals, 1) * 1.1, evMax = Math.max(...events, 1);
    const n = days.length, H = 150, AXIS = 44, gap = n > 45 ? 1 : 3;
    const last = days.reduce((p, x, i) => (x.cost || x.tokens ? i : p), n - 1);
    const found = days.findIndex((x) => x.key === this.pick), picked = found >= 0 ? found : last;
    const p = days[picked], pe = act?.[p.key];
    const showLine = this.overlay && hasAct && events.some(Boolean);
    const at = (i, v) => [`${((i + 0.5) / n) * 100}%`, `${(1 - v / evMax) * 90}%`];
    let line = null;
    if (showLine) {
      line = PathBuilder.stroke(1.5).move_to(...at(0, events[0]));
      for (let i = 1; i < n; i++) line = line.line_to(...at(i, events[i]));
    }
    const every = Math.ceil(n / 7);
    const windowEvents = events.reduce((a, b) => a + b, 0), windowTokens = days.reduce((a, x) => a + x.tokens, 0);

    const chart = card("chart", t.border,
      h_flex().flex_wrap().gap_x(26).gap_y(6)
        .child(stat(money(c.cost), `spent · ${c.label ?? ""}`, COST))
        .child(stat(short(tokensOf(c)), "tokens"))
        .child(stat(grouped(c.calls), "calls"))
        .child(stat(grouped(c.sessions), "sessions"))
        .when(hasAct && windowEvents > 0, (e) => e.child(stat(grouped(windowEvents), `pulse events · ${n}d`, t.ansi2)))
        .when(d.streak != null, (e) => e.child(stat(`${d.streak}d`, "streak"))),
      h_flex().flex_wrap().gap(6).items_center()
        .child(chip("m-tokens", "Tokens", this.metric === "tokens", (_e, cx) => { this.metric = "tokens"; remember("usage.metric", "tokens"); cx.notify(); }, t.ansi4))
        .child(chip("m-cost", "Cost", this.metric === "cost", (_e, cx) => { this.metric = "cost"; remember("usage.metric", "cost"); cx.notify(); }, COST))
        .child(chip("m-pulse", hasAct ? "Pulse activity" : "Pulse activity · open Pulse once", this.overlay && hasAct,
          (_e, cx) => { this.overlay = !this.overlay; remember("usage.overlay", this.overlay ? "on" : "off"); cx.notify(); }, t.ansi2)),
      h_flex().h(H)
        .child(div().w(AXIS).h_full().relative().flex_none().children([0.25, 0.5, 0.75, 1].map((f) =>
          h_flex().absolute().left(0).w(AXIS - 6).top((1 - f / 1.1) * H - 6).justify_end().text_size(10).text_color(DIM).child(fmtVal((top * f) / 1.1)))))
        .child(div().flex_1().min_w(0).h_full().relative()
          .children([0, 0.25, 0.5, 0.75, 1].map((f) => div().absolute().left(0).top((1 - f / 1.1) * H).w_full().h(1).bg(f ? tint(t.border, "80") : t.border)))
          .child(h_flex().absolute().top(0).left(0).size_full().gap(gap).items_end().children(days.map((x, i) =>
            v_flex().id(`day-${i}`).flex_1().min_w(0).h_full().justify_end().items_center().rounded(3).cursor_pointer().hover((s) => s.bg(t.hover))
              .on_click((_e, cx) => { this.pick = x.key; cx.notify(); })
              .tooltip(`${dayName(x.key)}: ${money(x.cost)} · ${short(x.tokens)} tokens${events[i] ? ` · ${events[i]} events` : ""}`)
              .child(div().w_full().max_w(18).h(vals[i] ? Math.max(2, (vals[i] / top) * H) : 0).rounded_t(3)
                .bg(i === picked ? ORANGE : tint(this.metric === "cost" ? COST : t.ansi4, "b0"))))))
          .when(Boolean(line), (e) => e.child(globalThis.window.paint_path(line.build(), tint(t.ansi2, "e6")).absolute().top(0).left(0).size_full()))),
      h_flex().pl(AXIS).gap(gap).text_size(10).text_color(DIM).children(days.map((x, i) =>
        div().flex_1().min_w(0).child((n - 1 - i) % every === 0 ? (i === n - 1 ? "today" : x.key.slice(5).replace("-", "/")) : ""))),
      // The picked day, in words.
      h_flex().flex_wrap().gap_x(18).gap_y(2).items_center().px(10).py(6).rounded(6).bg(t.surface)
        .child(div().font_bold().child(dayName(p.key)))
        .child(div().text_color(COST).font_bold().child(money(p.cost)))
        .child(div().child(`${short(p.tokens)} tokens · ${grouped(p.calls)} calls`))
        .child(div().flex_1())
        .when(Boolean(pe), (e) => e.child(div().text_color(t.ansi2).child(`${pe.total} events: ${EVENTS.filter(([k]) => pe[k]).map(([k, l]) => `${pe[k]} ${l}`).join(" · ")}`))
          .child(div().text_color(t.muted).child(`${short(p.tokens / pe.total)} tokens / event`)))
        .when(!pe && hasAct, (e) => e.child(div().text_color(DIM).child("no pulse events"))));

    // ---- limits ----
    const live = (this.quota ?? []).filter((q) => q.available && q.windows?.length);
    const broken = (this.quota ?? []).filter((q) => !q.available && q.error);
    const limits = card("limits", t.border,
      div().font_bold().child("Limits"),
      ...live.flatMap((q) => q.windows.map((w) => {
        const used = (w.usedPct ?? 0) / 100, color = used >= 0.9 ? t.ansi1 : used >= 0.7 ? t.ansi3 : t.ansi2;
        return v_flex().gap(3)
          .child(h_flex().gap(8).justify_between().child(div().truncate().child(`${q.name}${q.plan ? ` ${q.plan}` : ""} · ${w.label}`))
            .child(div().font_bold().text_color(color).child(`${Math.round(w.usedPct ?? 0)}%`)))
          .child(meter(used, color))
          .child(div().text_size(11).text_color(DIM).child(w.resetsAt ? `resets in ${until(w.resetsAt)}` : ""));
      })),
      ...broken.map((q) => div().text_size(11.5).text_color(t.ansi3).child(`${q.name}: ${q.error}`)),
      div().when(this.quota == null, (e) => e.text_color(DIM).child(this.quotaLoading ? "Reading limits…" : "No limits: update codeburn (npm i -g codeburn)"))
        .when(this.quota != null && !live.length, (e) => e.text_color(DIM).child("No signed-in tool reports limits.")));

    // ---- efficiency tiles ----
    const tile = (label, value, sub, color) => v_flex().flex_1().min_w(140).px(12).py(8).gap(2).rounded(8).border_1().border_color(color ? tint(color, "88") : t.border)
      .child(div().text_size(11).text_color(color ?? DIM).child(label)).child(div().text_size(18).font_bold().child(value))
      .child(div().text_size(11).text_color(DIM).truncate().child(sub ?? " "));
    const retry = c.retryTax?.totalUSD ?? 0, saving = d.optimize?.savingsUSD ?? 0;
    const tiles = h_flex().flex_wrap().gap(10)
      .child(tile("One-shot rate", pct(c.oneShotRate), "edits right first time", c.oneShotRate >= 0.9 ? t.ansi2 : null))
      .child(tile("Cache hit", `${(c.cacheHitPercent ?? 0).toFixed(1)}%`, `${short(c.cacheReadTokens)} tokens reused`))
      .child(tile("Retry tax", money(retry), c.cost ? `${((retry / c.cost) * 100).toFixed(0)}% of spend on retries` : null, retry > 0 ? t.ansi3 : null))
      .when(hasAct && windowEvents > 0, (e) => e.child(tile("Cost per event", money(days.reduce((a, x) => a + x.cost, 0) / windowEvents), `${short(windowTokens / windowEvents)} tokens · ${n}d`, t.ansi2)))
      .child(tile("Could save", money(saving), `${d.optimize?.findingCount ?? 0} findings`, saving > 0 ? ORANGE : null));

    // ---- breakdown, one tab at a time ----
    const cell = (text, width, color) => div().w(width).flex_none().text_right().truncate().text_color(color ?? t.foreground).child(text);
    // rows: { label, color?, value (for the bar), cells: [[text, color?], ...] }; cols: [[header, width], ...]
    const table = (id, cols, rows, empty) => {
      const max = Math.max(...rows.map((r) => r.value ?? 0), 0);
      return v_flex().id(id).gap(2)
        .when(rows.length > 0 && cols.some(([h]) => h), (e) => e.child(h_flex().gap(8).text_color(DIM)
          .child(div().flex_1()).children(cols.map(([h, w]) => cell(h, w, DIM)))))
        .when(!rows.length, (e) => e.child(div().text_color(DIM).child(empty)))
        .children(rows.map((r, i) => h_flex().id(`${id}-${i}`).gap(8).items_center()
          .when(r.value !== undefined, (e) => e.child(h_flex().flex_none().w(100).gap(1).children(Array.from({ length: 10 }, (_, k) => {
            const filled = max && r.value > 0 ? Math.max(1, Math.round((r.value / max) * 10)) : 0;
            return div().w(9).h(12).bg(k >= filled ? t.border : k < 4 ? t.ansi4 : k < 7 ? t.ansi3 : ORANGE).opacity(k >= filled ? 0.35 : 1);
          }))))
          .child(div().flex_1().min_w(0).truncate().text_color(r.color ?? t.foreground).child(r.label))
          .children(r.cells.map(([text, col], j) => cell(text, cols[j]?.[1] ?? 60, col)))));
    };
    const oneShot = Object.fromEntries((c.modelEfficiency ?? []).map((m) => [m.name, m.oneShotRate])); // already in percent
    const w = c.workflow ?? {}, rework = c.topReworkedFiles?.[0];
    const panels = {
      models: () => table("models", [["cost", 70], ["cache", 56], ["calls", 50], ["1-shot", 54]],
        byCost(c.topModels).map((r) => ({ label: r.name, value: r.cost,
          cells: [[money(r.cost), COST], [pct(cacheHit(r))], [grouped(r.calls)], [oneShot[r.name] == null ? "–" : `${oneShot[r.name].toFixed(1)}%`]] })), "No models"),
      projects: () => table("projects", [["cost", 70], ["avg/s", 60], ["sessions", 64]],
        byCost(c.topProjects).map((r) => ({ label: r.name, color: DIM, value: r.cost,
          cells: [[money(r.cost), COST], [r.sessions ? money(r.avgCostPerSession) : "–", COST], [grouped(r.sessions)]] })), "No projects"),
      agents: () => table("agents", [["cost", 70], ["calls", 50], ["sessions", 64], ["tokens", 60]],
        byCost((c.providerDetails ?? []).filter((x) => x.hasUsage)).map((r) => ({ label: r.label, value: r.cost,
          cells: [[money(r.cost), COST], [grouped(r.calls)], [grouped(r.sessions)], [short(tokensOf(r))]] })), "No agents"),
      activity: () => table("activity", [["cost", 70], ["turns", 50], ["1-shot", 54]],
        byCost(c.topActivities).map((r) => ({ label: r.name, color: activityColor(r), value: r.cost,
          cells: [[money(r.cost), COST], [grouped(r.turns)], [pct(r.oneShotRate), r.oneShotRate == null ? DIM : r.oneShotRate >= 0.9 ? t.ansi2 : ORANGE]] })), "No activity"),
      tools: () => table("tools", [["calls", 60]], (c.tools ?? []).map((r) => ({ label: r.name, value: r.calls, cells: [[grouped(r.calls)]] })), "No tool calls"),
      mcp: () => table("mcp", [["calls", 60]], (c.mcpServers ?? []).map((r) => ({ label: r.name, value: r.calls, cells: [[grouped(r.calls)]] })), "No MCP usage"),
      skills: () => table("skills", [["uses", 50], ["cost", 70]],
        byCost([...(c.skills ?? []).map((s) => ({ ...s, uses: s.turns })), ...(c.subagents ?? []).map((s) => ({ ...s, name: `@${s.name}`, uses: s.calls }))])
          .map((r) => ({ label: r.name, value: r.cost, cells: [[grouped(r.uses)], [money(r.cost), COST]] })), "No skills or subagents"),
      workflow: () => table("workflow", [["", 200]], [
        { label: "Corrections", color: DIM, cells: [[`${pct(w.correctionRate ?? 0)} (${w.corrections ?? 0})`]] },
        { label: "First edit", color: DIM, cells: [[minutes(w.medianTimeToFirstEditMs)]] },
        { label: "Rework", color: DIM, cells: [[rework ? `${rework.path.split("/").pop()} ×${rework.edits}` : "–"]] },
      ], "No workflow data"),
    };
    const tab = panels[this.tab] ? this.tab : "models";
    const breakdown = card("breakdown", t.border,
      h_flex().flex_wrap().gap(6).children(TABS.map(([id, label]) =>
        chip(`tab-${id}`, label, id === tab, (_e, cx) => { this.tab = id; remember("usage.tab", id); cx.notify(); }, ORANGE))),
      panels[tab]());

    // ---- running now, and what to fix ----
    const sessions = d.liveSessions?.sessions ?? [];
    const liveCard = card("live", t.border,
      h_flex().justify_between().child(div().font_bold().child("Live now")).child(div().text_color(sessions.length ? t.ansi2 : DIM).child(`${sessions.length} session${sessions.length === 1 ? "" : "s"}`)),
      ...sessions.slice(0, 4).map((s) => {
        const frac = s.contextWindow ? (s.contextTokens ?? 0) / s.contextWindow : 0;
        return v_flex().gap(3)
          .child(div().truncate().child(`${s.project ?? "?"}${s.branch ? ` · ${s.branch}` : ""}`))
          .child(h_flex().gap(8).text_size(11).text_color(DIM).child(div().child(s.model ?? "")).child(div().flex_1())
            .child(div().text_color(frac >= 0.8 ? t.ansi3 : DIM).child(`${short(s.contextTokens)} / ${short(s.contextWindow)} context`)))
          .child(meter(frac, frac >= 0.8 ? t.ansi3 : t.ansi4));
      }),
      !sessions.length ? div().text_color(DIM).child("Nothing running in the last 10 minutes.") : div());
    const findings = d.optimize?.topFindings ?? [];
    const IMPACT = { high: t.ansi1, medium: t.ansi3, low: DIM };
    const optimize = card("optimize", saving > 0 ? tint(ORANGE, "88") : t.border,
      h_flex().justify_between().child(div().font_bold().child("Optimize")).child(div().text_color(ORANGE).font_bold().child(saving > 0 ? `${money(saving)} to save` : "")),
      ...findings.slice(0, 4).map((f) => h_flex().gap(8)
        .child(div().w(44).flex_none().text_color(IMPACT[f.impact] ?? DIM).font_bold().child(f.impact === "medium" ? "med" : f.impact ?? ""))
        .child(div().flex_1().min_w(0).child(f.title))),
      div().text_size(11).text_color(DIM).child(findings.length ? `${d.optimize.findingCount} findings: run \`codeburn optimize\` for the fixes` : "Nothing to fix."));

    return this.frame(t, font, header, body
      .when(Boolean(this.error), (e) => e.child(div().text_color(t.ansi1).child(this.error)))
      .child(h_flex().flex_wrap().gap(10).items_stretch().child(chart.flex_1().min_w(480)).child(limits.w(300).flex_none()))
      .child(tiles)
      .child(h_flex().flex_wrap().gap(10).items_stretch().child(breakdown.flex_1().min_w(420))
        .child(v_flex().flex_1().min_w(280).gap(10).child(liveCard).child(optimize))));
  }

  frame(t, font, header, body) {
    return v_flex().id("usage").size_full().min_h(0).rounded(10).overflow_hidden().bg(t.background).border_1().border_color(t.border)
      .text_color(t.foreground).font_family(font).text_size(12.5)
      .child(header).child(body);
  }
}
