import { View, div, svg, image } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { spaces, agents, theme, run, window, keys, settings, setBadge, openOverlay, closeOverlay, props, exec, checking } from "herdr";
import { sampleCommand, procsCommand, parseSample, parseProcs, pct, gb } from "./system.js";

// CPU history kept for the bar's mini chart and the System popup's chart.
const HISTORY = 60;
const PANEL_WIDTH = 320;

// What waits for the person: agents that need them first, then unseen finishes.
const waiting = () => agents()
  .filter((a) => a.status === "blocked" || a.status === "done")
  .sort((a, b) => (a.status === b.status ? b.seq - a.seq : a.status === "blocked" ? -1 : 1));

// The agent's icon on its tile, as the agent lists draw it.
function agentIcon(a, t) {
  const p = a.program;
  const icon = !p?.icon ? null : p.tint ? svg(p.icon).size(15).text_color(p.color ?? t.foreground) : image(p.icon).w(15).h(15);
  return h_flex().size(26).flex_none().rounded(7).items_center().justify_center().bg(p?.tile ?? t.raised)
    .child(icon ?? svg("mods/workspace-chrome/terminal.svg").size(14).text_color(t.muted));
}

// Only the bar keeps the Dock badge (the list popup is another copy of this mod).
let badge;
function updateBadge(n) {
  const text = n > 0 ? String(n) : null;
  if (text !== badge) setBadge((badge = text));
}

export default class WorkspaceStatus extends View {
  // The bar samples every 3 s; the System popup (another copy of this mod) every 2 s, with the
  // busiest processes too, starting from the history the bar handed it.
  init(_props, cx) {
    const p = props() ?? {};
    this.hist = [...(p.history ?? [])];
    this.sample = p.sample ?? null;
    this.procs = [];
    if (checking() || p.waitingList) return;
    const panel = Boolean(p.systemPanel);
    const tick = (cx) => {
      // Asked each time: window() can still be empty while the mod starts.
      const platform = window()?.platform, cmd = sampleCommand(platform);
      if (!cmd || this.busy) return; // Windows: no stats yet (see system.js).
      this.busy = true;
      cx.spawn(async (cx) => {
        try {
          const [r, ps] = await Promise.all([
            exec("sh", ["-c", cmd], { timeout: 10000 }),
            panel ? exec("sh", ["-c", procsCommand(platform)], { timeout: 10000 }) : null,
          ]);
          if (r.code === 0) {
            this.sample = parseSample(platform, r.stdout, this.sample);
            if (this.sample.cpu != null) this.hist = [...this.hist, this.sample.cpu].slice(-HISTORY);
          }
          if (ps?.code === 0) this.procs = parseProcs(ps.stdout);
        } catch {
          // A failed read keeps the last numbers; the next tick tries again.
        } finally {
          this.busy = false;
          cx.notify();
        }
      });
    };
    tick(cx);
    cx.timer.every(panel ? 2000 : 3000, tick);
  }

  // CPU, RAM and disk at a glance; amber over 80%, red over 95%.
  stats(t) {
    const s = this.sample;
    const hot = (v) => (v >= 95 ? t.ansi1 : v >= 80 ? t.ansi3 : null);
    const val = (v) => div().min_w(26).text_color(hot(v) ?? t.foreground).child(v == null ? "–" : `${v}%`);
    const key = (text) => div().text_color(t.dim).child(text);
    return h_flex().id("system").gap(5).px(7).py(1).rounded(10).items_center().cursor_pointer()
      .tooltip("CPU, memory and disk. Click for details.")
      .hover((st) => st.text_color(t.foreground))
      .on_click(() => openOverlay({ mod: "workspace-status", kind: "popup", width: PANEL_WIDTH, props: { systemPanel: true, history: this.hist, sample: s } }))
      .child(key("CPU"))
      .child(h_flex().h(12).gap(1).items_end().children(this.hist.slice(-8).map((v) => div().w(2).h(Math.max(2, (v / 100) * 12)).rounded(1).bg(hot(v) ?? t.accent))))
      .child(val(s.cpu == null ? null : Math.round(s.cpu)))
      .child(key("RAM")).child(val(pct(s.memUsed, s.memTotal)))
      .child(key("Disk")).child(val(pct(s.diskUsed, s.diskTotal)));
  }

  // The System popup, opened from the bar's stats.
  panel(t) {
    const s = this.sample, inner = PANEL_WIDTH - 24, H = 36;
    const hot = (v) => (v >= 95 ? t.ansi1 : v >= 80 ? t.ansi3 : null);
    const head = (color, label, value, note) => h_flex().gap(8).items_center().text_size(12).text_color(t.muted)
      .child(div().size(7).rounded(4).bg(color)).child(label)
      .child(div().text_size(14).font_semibold().text_color(t.foreground).child(value))
      .child(div().flex_1())
      .child(div().text_size(11).text_color(t.dim).child(note));
    const meter = (p, color) => div().h(6).w(inner).rounded(3).bg(t.raised)
      .child(div().h_full().w(Math.round((inner * Math.min(100, p ?? 0)) / 100)).rounded(3).bg(hot(p) ?? color));
    const hist = [...Array(Math.max(0, HISTORY - this.hist.length)).fill(0), ...this.hist];
    const mem = pct(s?.memUsed, s?.memTotal), disk = pct(s?.diskUsed, s?.diskTotal);
    const row = (cells, color) => h_flex().h(22).gap(8).items_center().text_size(11.5).text_color(color)
      .child(div().flex_1().min_w(0).truncate().child(cells[0]))
      .child(h_flex().w(48).justify_end().child(cells[1]))
      .child(h_flex().w(64).justify_end().child(cells[2]));
    return v_flex().size_full().bg(t.popover).p(12).gap(12)
      .child(h_flex().items_center()
        .child(div().flex_1().text_size(12.5).font_semibold().text_color(t.foreground).child("System"))
        .child(div().text_size(11).text_color(t.dim).child("updates every 2 s")))
      .when(!s, (el) => el.child(div().text_size(12).text_color(t.muted).child("Reading…")))
      .when(Boolean(s), (el) => el
        .child(v_flex().gap(6)
          .child(head(t.accent, "CPU", s.cpu == null ? "–" : `${Math.round(s.cpu)}%`, "recent"))
          .child(h_flex().h(H).gap(1).items_end().children(hist.map((v) => div().flex_1().h(v ? Math.max(1, (v / 100) * H) : 0).bg(hot(v) ?? t.accent)))))
        .child(v_flex().gap(6)
          .child(head(t.ansi5, "Memory", s.memTotal ? `${gb(s.memUsed)} / ${gb(s.memTotal)}` : "–", mem == null ? "" : `${mem}%`))
          .child(meter(mem, t.ansi5)))
        .child(v_flex().gap(6)
          .child(head(t.ansi3, "Disk", s.diskTotal ? `${gb(s.diskUsed)} / ${gb(s.diskTotal)}` : "–", s.diskTotal ? `${gb(s.diskTotal - s.diskUsed)} free` : ""))
          .child(meter(disk, t.ansi3)))
        .child(v_flex().pt(4).border_t(1).border_color(t.border)
          .child(row(["Top processes", "CPU", "Memory"], t.dim))
          .children(this.procs.length ? this.procs.map((p) => row([p.name, `${p.cpu.toFixed(1)}%`, gb(p.mem)], t.foreground))
            : [div().text_size(11.5).text_color(t.dim).child("Reading…")])));
  }

  // The palette key as actually bound, not a hardcoded one; without a
  // binding the hint stays useful ("commands") instead of lying.
  hint(t) {
    const mac = window()?.platform === "macos";
    const mod = { cmd: mac ? "⌘" : "Ctrl+", ctrl: mac ? "⌃" : "Ctrl+", shift: mac ? "⇧" : "Shift+", alt: mac ? "⌥" : "Alt+", option: mac ? "⌥" : "Alt+" };
    const b = keys().find((k) => k.section === "global" && k.action === "app.palette");
    const parts = b && b.keys.endsWith("--") ? [...b.keys.slice(0, -2).split("-"), "-"] : b?.keys.split("-");
    const key = parts && parts.map((p) => mod[p.toLowerCase()] ?? p.toUpperCase()).join("");
    return key ? `${key}  commands` : "commands";
  }

  // The Waiting list, opened from the bar.
  list(t) {
    const list = waiting();
    const close = () => closeOverlay(props().overlay);
    const row = (a) => h_flex().id(`w-${a.address}`).gap(10).px(12).py(7).items_center().cursor_pointer().hover((s) => s.bg(t.hover))
      .on_click(() => { run("agent.focus", { terminal: a.address }); close(); })
      .child(div().relative().child(agentIcon(a, t))
        .child(div().absolute().right(-3).bottom(-3).size(10).rounded(5).border_2().border_color(t.popover).bg(t[a.status])))
      .child(v_flex().flex_1().min_w(0)
        .child(div().truncate().text_size(12.5).font_medium().text_color(t.foreground).child(a.pane_name || a.program?.name || a.title || "Agent"))
        .child(div().truncate().text_size(11.5).text_color(t.muted).child(`${a.space_name} / ${a.tab_name}`)));
    const group = (status, label) => {
      const rows = list.filter((a) => a.status === status);
      return rows.length ? [div().px(12).pt(10).pb(4).text_size(10.5).font_semibold().text_color(t.dim).child(label.toUpperCase()), ...rows.map(row)] : [];
    };
    return v_flex().size_full().bg(t.popover).pb(6)
      .child(h_flex().px(12).py(9).items_center().border_b(1).border_color(t.border)
        .child(div().flex_1().text_size(12.5).font_semibold().text_color(t.foreground).child("Waiting for you")))
      .when(list.length === 0, (el) => el.child(v_flex().items_center().gap(8).py(22)
        .child(h_flex().size(40).rounded(20).items_center().justify_center().bg(t.raised)
          .child(svg("mods/workspace-status/moon.svg").size(18).text_color(t.accent)))
        .child(div().text_size(12).text_color(t.muted).child("Nothing waiting. Keep going."))))
      .children([...group("blocked", "Needs you"), ...group("done", "Finished")]);
  }

  render() {
    const t = theme();
    if (props()?.waitingList) return this.list(t);
    if (props()?.systemPanel) return this.panel(t);
    const space = spaces().find(s => s.active);
    const list = agents();
    const count = waiting().length;
    const quiet = settings().quiet === true;
    updateBadge(count);
    const label = (icon, text) => h_flex().gap(6).items_center().child(svg(`mods/workspace-chrome/${icon}.svg`).size(13)).child(text);
    return h_flex().size_full().px(14).gap(16).items_center().bg(t.chrome).border_t(1).border_color(t.border).text_size(11.8).text_color(t.muted)
      .child(label(space?.machine ? "server" : "monitor", space?.machine ?? "This computer"))
      .when(Boolean(space?.branch), el => el.child(label("branch", space.branch)))
      .child(h_flex().gap(6).items_center().child(div().size(6).rounded(3).bg(t.dim)).child(`${list.length} ${list.length === 1 ? "agent" : "agents"}`))
      .child(div().flex_1())
      .when(Boolean(this.sample), (el) => el.child(this.stats(t)).child(div().w(1).h(14).bg(t.border)))
      .child(h_flex().id("quiet").gap(5).px(7).py(1).rounded(10).items_center().cursor_pointer()
        .tooltip(quiet ? "Quiet: only errors alert you. Click for all alerts." : "All alerts on. Click for quiet mode.")
        .when(quiet, el => el.bg(t.raised).text_color(t.accent))
        .hover(s => s.text_color(t.foreground))
        .on_click(() => run("app.quiet"))
        .child(svg(`mods/workspace-status/${quiet ? "moon" : "bell"}.svg`).size(12))
        .child(quiet ? "Quiet" : "Alerts"))
      .child(h_flex().id("waiting").gap(6).px(7).py(1).rounded(10).items_center().cursor_pointer()
        .hover(s => s.text_color(t.foreground))
        .on_click(() => openOverlay({ mod: "workspace-status", kind: "popup", width: 300, props: { waitingList: true } }))
        .child(svg("mods/workspace-status/inbox.svg").size(13))
        .child("Waiting")
        .child(h_flex().min_w(16).h(16).px(4).rounded(8).items_center().justify_center().text_size(10.5).font_semibold()
          .bg(count > 0 ? (list.some(a => a.status === "blocked") ? t.blocked : t.done) : t.raised)
          .text_color(count > 0 ? t.popover : t.dim)
          .child(String(count))))
      .child(div().id("palette").text_color(t.dim).on_click(() => run("app.palette")).child(this.hint(t)));
  }
}
