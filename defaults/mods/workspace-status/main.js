import { View, div, svg, image } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { spaces, agents, theme, run, window, keys, settings, setBadge, openOverlay, closeOverlay, props, exec, checking, shared, setShared, playSound, appHome, readTextFile, writeTextFile, notify, nextCommand } from "herdr";
import { sampleCommand, procsCommand, parseSample, parseProcs, pct, gb } from "./system.js";
import { toggleFocus } from "./focus.js";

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

// Slack's alert settings (shared state "slack.alerts", owned by the slack mod; these copies must match its own).
const SLACK = "slack.alerts";
const TONES = ["ping", "chime", "bell", "marimba", "pop", "double"];
const slackMuted = (p, now) => p?.muted === "forever" || (typeof p?.muted === "number" && now < p.muted);
const pad = (n) => String(n).padStart(2, "0");
const hhmm = (d) => `${pad(d.getHours())}:${pad(d.getMinutes())}`;

// Whether `date` is outside settings.json work_hours; as Herdr decides it (settings.rs WorkHours::off).
export function offHours(hours, date) {
  const at = (s) => /^\s*(\d+):(\d+)\s*$/.exec(s ?? "")?.slice(1).reduce((h, m) => h * 60 + Number(m), 0);
  const from = at(hours?.from), to = at(hours?.to);
  if (from == null || to == null) return false;
  if (!hours.weekends && (date.getDay() === 0 || date.getDay() === 6)) return true;
  const m = date.getHours() * 60 + date.getMinutes();
  return !(from <= to ? m >= from && m < to : m >= from || m < to);
}

// "HH:MM" moved by `by` minutes, wrapping round the day.
export function shiftTime(time, by) {
  const [h, m] = (time ?? "").split(":").map(Number);
  const t = ((((h || 0) * 60 + (m || 0) + by) % 1440) + 1440) % 1440;
  return `${pad(Math.floor(t / 60))}:${pad(t % 60)}`;
}

// Changes settings.json the way the settings page does: only if nobody wrote it meanwhile.
async function changeSettings(edit) {
  const file = `${appHome()}/settings.json`;
  for (let attempt = 0; attempt < 3; attempt++) {
    const raw = await readTextFile(file);
    let person;
    try { person = raw ? JSON.parse(raw) : {}; } catch { return notify({ title: "settings.json has errors: fix it first", level: "error" }); }
    edit(person);
    try { return await writeTextFile(file, JSON.stringify(person, null, 2) + "\n", raw); } catch {}
  }
  notify({ title: "Cannot write settings.json", level: "error" });
}

// Only the bar keeps the Dock badge (the list popup is another copy of this mod).
let badge;
function updateBadge(n) {
  const text = n > 0 ? String(n) : null;
  if (text !== badge) setBadge((badge = text));
}

function formatShortcut(keys, mac) {
  const labels = mac
    ? { control: "⌃", alt: "⌥", shift: "⇧", platform: "⌘", function: "Fn" }
    : { control: "Ctrl", alt: "Alt", shift: "⇧", platform: "Super", function: "Fn" };
  const modifier = new Map([
    ["ctrl", "control"], ["alt", "alt"], ["shift", "shift"], ["fn", "function"],
    ["cmd", "platform"], ["super", "platform"], ["win", "platform"],
    ["secondary", mac ? "platform" : "control"],
  ]);
  const keyLabels = new Map([...Object.entries(labels), ["escape", "Esc"], ["pageup", "Page Up"], ["pagedown", "Page Down"]]);
  const lowerAscii = text => text.replace(/[A-Z]/g, letter => letter.toLowerCase());

  return (keys ?? "").split(/\p{White_Space}+/u).filter(Boolean).map(stroke => {
    const parts = stroke.split("-");
    const held = new Set();
    let key;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const lower = lowerAscii(part);
      const mod = modifier.get(lower);
      if (mod) {
        held.add(mod);
      } else if (i === parts.length - 1) {
        if (/^[A-Z]$/.test(part)) held.add("shift");
        key = lower;
      } else if (parts[i + 1] === "" && stroke.endsWith("-")) {
        key = "-";
        break;
      } else if (parts[i + 1].length > 1 && parts[i + 1].startsWith(">")) {
        key = part;
        i++;
      } else {
        return stroke;
      }
    }
    // A modifier-only stroke presses the first held key in GPUI's priority order.
    if (key === undefined) {
      key = ["shift", "control", "alt", "platform", "function"].find(mod => held.has(mod));
      if (key === undefined) return stroke;
      held.delete(key);
    }
    const first = [...key][0] ?? "";
    const label = keyLabels.get(key) ?? first.toUpperCase() + key.slice(first.length);
    return [...Object.keys(labels).filter(mod => held.has(mod)).map(mod => labels[mod]), label].join(mac ? "" : " ");
  }).join(", ");
}

export default class WorkspaceStatus extends View {
  // The bar samples every 3 s; the System popup (another copy of this mod) every 2 s, with the
  // busiest processes too, starting from the history the bar handed it.
  init(_props, cx) {
    const p = props() ?? {};
    this.hist = [...(p.history ?? [])];
    this.sample = p.sample ?? null;
    this.procs = [];
    if (checking() || p.waitingList || p.alertsPanel) return;
    // The bar is the one copy on screen in focus mode, so it takes the focus command.
    cx.spawn(async (cx) => { for (;;) { if ((await nextCommand()) === "focus") toggleFocus(); cx.notify(); } });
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

  // The Alerts popup, opened from the bar: quiet mode, work hours, Slack's mute and tones.
  alerts(t) {
    const s = settings() ?? {}, now = new Date(), hours = s.work_hours ?? null;
    const slack = shared(SLACK) ?? {}, muted = slackMuted(slack, now.getTime());
    const setSlack = (change) => setShared(SLACK, { ...slack, ...change });
    const edit = (f) => (_e, cx) => cx.spawn(async () => changeSettings(f));
    const toggle = (id, on, action, danger) => h_flex().id(id).flex_none().w(30).h(18).p(2).rounded(9).cursor_pointer()
      .when(on, (el) => el.justify_end()).bg(on ? (danger ? t.blocked : t.done) : t.border).on_click(action)
      .child(div().size(14).rounded(7).bg(t.background));
    const chip = (id, label, on, action) => div().id(id).px(8).py(3).rounded(6).cursor_pointer().text_size(11.5)
      .border(1).border_color(on ? t.accent : t.border).text_color(on ? t.accent : t.foreground).hover((st) => st.bg(t.hover))
      .on_click(action).child(label);
    const heading = (text) => div().pt(6).text_size(10.5).font_semibold().text_color(t.dim).child(text.toUpperCase());
    const row = (title, note, control) => h_flex().gap(10).items_center()
      .child(v_flex().flex_1().min_w(0)
        .child(div().text_size(12.5).text_color(t.foreground).child(title))
        .when(Boolean(note), (el) => el.child(div().text_size(11.5).text_color(t.muted).child(note))))
      .child(control);
    const stepper = (id, label, key) => h_flex().gap(6).items_center().text_size(12).text_color(t.muted).child(label)
      .child(chip(`${id}-down`, "−", false, edit((p) => (p.work_hours = { ...p.work_hours, [key]: shiftTime(hours[key], -30) }))))
      .child(div().w(40).text_color(t.foreground).font_semibold().child(hours[key]))
      .child(chip(`${id}-up`, "+", false, edit((p) => (p.work_hours = { ...p.work_hours, [key]: shiftTime(hours[key], 30) }))));
    const tones = (kind, fallback) => h_flex().gap(4).flex_wrap().children(TONES.map((name) =>
      chip(`tone-${kind}-${name}`, name, (slack.tones?.[kind] ?? fallback) === name, () => {
        setSlack({ tones: { ...slack.tones, [kind]: name } });
        playSound(`mods/slack/tones/${name}.mp3`);
      })));
    const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, 8).getTime();
    const off = offHours(hours, now);
    return v_flex().size_full().bg(t.popover).p(12).gap(8)
      .child(div().text_size(12.5).font_semibold().text_color(t.foreground).child("Alerts"))
      .child(row("Quiet while you work", "While Herdr is in front, only errors and Slack alarms alert you.",
        toggle("alerts-quiet", s.quiet === true, () => run("app.quiet"))))
      .child(heading("Work hours"))
      .child(row("Only alert me during work hours", hours
        ? (off ? "Off hours now: only errors and Slack alarms alert you." : "Outside them only errors and Slack alarms alert you.")
        : "Agents and Slack alert you at any time.",
        toggle("alerts-hours", Boolean(hours), edit((p) => {
          if (p.work_hours) delete p.work_hours;
          else p.work_hours = { from: "09:00", to: "18:00", weekends: false };
        }))))
      .when(Boolean(hours), (el) => el
        .child(h_flex().gap(14).child(stepper("alerts-from", "From", "from")).child(stepper("alerts-to", "to", "to")))
        .child(row("Weekends too", null, toggle("alerts-weekends", hours.weekends === true, edit((p) => (p.work_hours = { ...p.work_hours, weekends: !p.work_hours?.weekends }))))))
      .child(heading("Slack"))
      .child(row(muted ? "Slack is muted" : "Mute Slack",
        muted ? (slack.muted === "forever" ? "Until you turn it back on." : `Until ${hhmm(new Date(slack.muted))}.`) : "No Slack toasts or sounds.",
        toggle("alerts-slack-mute", muted, () => setSlack({ muted: muted ? null : "forever" }), true)))
      .child(h_flex().gap(4).flex_wrap()
        .child(chip("alerts-slack-hour", "1 hour", false, () => setSlack({ muted: now.getTime() + 3600000 })))
        .child(chip("alerts-slack-tomorrow", "Until tomorrow 8:00", false, () => setSlack({ muted: tomorrow })))
        .child(chip("alerts-slack-forever", "Until I turn it off", false, () => setSlack({ muted: "forever" }))))
      .child(heading("Slack tones"))
      .child(div().text_size(11.5).text_color(t.muted).child("Messages")).child(tones("ping", "ping"))
      .child(div().text_size(11.5).text_color(t.muted).child("Alarms ([ALARM], :red_circle:)")).child(tones("alarm", "double"));
  }

  // The palette key as actually bound, not a hardcoded one; without a
  // binding the hint stays useful ("commands") instead of lying.
  hint(t) {
    const b = keys().find((k) => k.section === "global" && k.action === "app.palette");
    const key = formatShortcut(b?.keys, window()?.platform === "macos");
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
    if (props()?.alertsPanel) return this.alerts(t);
    const space = spaces().find(s => s.active);
    const list = agents();
    const count = waiting().length;
    const quiet = settings().quiet === true;
    const off = offHours(settings().work_hours, new Date());
    const slackOff = slackMuted(shared(SLACK), Date.now());
    updateBadge(count);
    const label = (icon, text) => h_flex().gap(6).items_center().child(svg(`mods/workspace-chrome/${icon}.svg`).size(13)).child(text);
    return h_flex().size_full().px(14).gap(16).items_center().bg(t.chrome).border_t(1).border_color(t.border).text_size(11.8).text_color(t.muted)
      .child(label(space?.machine ? "server" : "monitor", space?.machine ?? "This computer"))
      .when(Boolean(space?.branch), el => el.child(label("branch", space.branch)))
      .child(h_flex().gap(6).items_center().child(div().size(6).rounded(3).bg(t.dim)).child(`${list.length} ${list.length === 1 ? "agent" : "agents"}`))
      .child(div().flex_1())
      .when(Boolean(shared("focus.mode")), (el) => el.child(div().id("focus").cursor_pointer().hover((s) => s.text_color(t.foreground))
        .on_click(() => toggleFocus())
        .child(`Focus · ${window()?.platform === "macos" ? "⌘⇧F" : "Ctrl+Shift+Enter"}`)))
      .when(Boolean(this.sample), (el) => el.child(this.stats(t)).child(div().w(1).h(14).bg(t.border)))
      .child(h_flex().id("quiet").gap(5).px(7).py(1).rounded(10).items_center().cursor_pointer()
        .tooltip(off ? "Off hours: only errors and Slack alarms alert you." : quiet ? "Quiet: only errors alert you while Herdr is in front." : slackOff ? "Slack is muted." : "Quiet mode, work hours, Slack mute and tones.")
        .when(quiet || off, el => el.bg(t.raised).text_color(t.accent))
        .hover(s => s.text_color(t.foreground))
        .on_click(() => openOverlay({ mod: "workspace-status", kind: "popup", width: 340, props: { alertsPanel: true } }))
        .child(svg(quiet || off ? "mods/workspace-status/moon.svg" : slackOff ? "mods/slack/bell-off.svg" : "mods/workspace-status/bell.svg").size(12))
        .child(off ? "Off hours" : quiet ? "Quiet" : "Alerts"))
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
