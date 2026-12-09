// Personal: the Overview screen. KPIs, the current sprint, the last retro's "try" items, velocity,
// open points by label, what's due soon and the latest activity. See the view contract in main.js.
import { div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  STATUSES, STATUS_NAMES, activeSprint, planningSprint, doneSprints, sprintTickets, backlogTickets,
  points, statusCounts, statusPoints, velocity, dueSoon, isOverdue, recentActivity, daysLeft, daysBetween,
} from "./store.js";
import {
  tint, labelColor, statusColor, labelChip, priorityMark, pointsBadge, progressBar, card, button, kpi, pill,
  shortDate, ago,
} from "./ui.js";

const CHART_H = 110;

// A clickable row: opens the ticket.
function row(t, id, onClick) {
  return h_flex().id(id).w_full().min_w(0).h(28).px(6).gap(8).items_center().rounded(6).cursor_pointer()
    .hover((s) => s.bg(t.hover))
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
    .on_click(onClick);
}

const muted = (t, text) => div().text_size(12).text_color(t.muted).child(text);

function dueText(t, ticket, day) {
  const n = daysBetween(day, ticket.due);
  if (n < 0) return { text: `${-n}d overdue`, color: t.ansi1 };
  if (n === 0) return { text: "today", color: t.ansi3 };
  if (n === 1) return { text: "tomorrow", color: t.foreground };
  return { text: `${shortDate(ticket.due)} · ${n}d`, color: t.muted };
}

export default class Overview {
  init(_ctx, _cx) {}

  render(ctx, _cx) {
    const { t, data } = ctx;
    const scroll = v_flex().id("personal-overview").size_full().overflow_y_scroll().p(20).gap(16);
    if (!data.tickets.length && !data.sprints.length) return scroll.child(this.firstRun(ctx));
    return scroll
      .child(this.kpis(ctx))
      .child(h_flex().w_full().gap(16).items_start()
        .child(div().flex_1().min_w(0).child(this.sprintCard(ctx)))
        .child(div().flex_1().min_w(0).child(this.retroCard(ctx))))
      .child(h_flex().w_full().gap(16).items_start()
        .child(div().flex_1().min_w(0).child(this.velocityCard(ctx)))
        .child(div().flex_1().min_w(0).child(this.labelsCard(ctx))))
      .child(h_flex().w_full().gap(16).items_start()
        .child(div().flex_1().min_w(0).child(this.dueCard(ctx)))
        .child(div().flex_1().min_w(0).child(this.activityCard(ctx))));
  }

  firstRun({ t, actions }) {
    const step = (n, text) => h_flex().gap(10).items_center()
      .child(div().flex_none().size(20).rounded(10).flex().items_center().justify_center().bg(tint(t.accent, "26"))
        .text_color(t.accent).text_size(11).font_semibold().child(String(n)))
      .child(div().text_size(13).text_color(t.foreground).child(text));
    return div().w_full().flex().justify_center().pt(60).child(
      v_flex().w(460).gap(14).p(24).rounded(10).border(1).border_color(t.border)
        .child(div().text_size(18).font_semibold().text_color(t.foreground).child("Your own tickets and sprints"))
        .child(muted(t, "Nothing here yet. Personal keeps your tickets as files in your Herdr folder, so you and your agents can both work on them."))
        .child(v_flex().gap(8).py(4)
          .child(step(1, "Create tickets in Backlog (or with + New ticket)."))
          .child(step(2, "Plan a sprint: drag tickets into it and start it."))
          .child(step(3, "Work the board, then complete the sprint and write a retro.")))
        .child(h_flex().gap(8)
          .child(button(t, "personal-ov-new", "+ New ticket", () => actions.newTicket(), { primary: true }))
          .child(button(t, "personal-ov-backlog", "Go to Backlog", () => actions.setTab("backlog")))
          .child(button(t, "personal-ov-plan", "Plan a sprint", () => actions.setTab("backlog")))));
  }

  kpis({ t, data, today: day }) {
    const sprint = activeSprint(data);
    const sp = sprint ? statusPoints(sprintTickets(data, sprint.id)) : null;
    const total = sp ? STATUSES.reduce((n, s) => n + sp[s], 0) : 0;
    const pct = sp && total ? Math.round((sp.done / total) * 100) : 0;
    const due = dueSoon(data, 14, day);
    const overdue = due.filter((x) => isOverdue(x, day)).length;
    const week = due.filter((x) => !isOverdue(x, day) && daysBetween(day, x.due) < 7).length;
    const backlog = backlogTickets(data);
    const vel = velocity(data);
    return h_flex().w_full().gap(12)
      .child(kpi(t, "Sprint progress", sprint ? `${pct}%` : "–",
        sprint ? `${sp.done} of ${total} pts · ${daysLeft(sprint, day)}d left` : "no active sprint"))
      .child(kpi(t, "Due this week", week, "next 7 days"))
      .child(kpi(t, "Overdue", overdue, overdue ? "past their due date" : "nothing late", overdue ? t.ansi1 : null))
      .child(kpi(t, "Backlog", backlog.length, `${points(backlog)} pts`))
      .child(kpi(t, "Velocity", vel ?? "–", vel == null ? "after the first sprint" : "avg pts, last 3 sprints"));
  }

  sprintCard({ t, data, today: day, actions }) {
    const sprint = activeSprint(data);
    if (!sprint) {
      const plan = planningSprint(data);
      return card(t, "personal-ov-sprint", "Current sprint", v_flex().gap(10)
        .child(muted(t, plan ? `No sprint running. ${plan.name} is being planned.` : "No sprint running."))
        .child(h_flex().child(button(t, "personal-ov-sprint-plan", plan ? "Plan in Backlog" : "Plan next sprint", () => actions.setTab("backlog")))));
    }
    const tickets = sprintTickets(data, sprint.id);
    const counts = statusCounts(tickets), sp = statusPoints(tickets);
    const usePts = points(tickets) > 0, v = usePts ? sp : counts;
    const left = daysLeft(sprint, day);
    const legend = (s) => h_flex().gap(6).items_center()
      .child(div().flex_none().size(8).rounded(4).bg(statusColor(t, s)))
      .child(div().text_size(12).text_color(t.muted).child(STATUS_NAMES[s]))
      .child(div().text_size(12).font_semibold().text_color(t.foreground).child(String(counts[s])));
    const body = v_flex().gap(10)
      .child(h_flex().gap(8).items_center()
        .child(div().text_size(12).text_color(t.muted).child(`${shortDate(sprint.start)} – ${shortDate(sprint.end)}`))
        .child(pill(t, `${left} ${left === 1 ? "day" : "days"} left`, left <= 2 ? t.ansi3 : t.accent))
        .when(sprint.added.length > 0, (el) => el.child(pill(t, `+${sprint.added.length} added`, t.muted))))
      .child(div().text_size(13).text_color(sprint.goal ? t.foreground : t.muted).child(sprint.goal || "No goal set."))
      .child(progressBar(t, [
        { value: v.done, color: statusColor(t, "done") },
        { value: v.doing, color: statusColor(t, "doing") },
        { value: v.blocked, color: statusColor(t, "blocked") },
      ], STATUSES.reduce((n, s) => n + v[s], 0), 8))
      .child(h_flex().gap(16).flex_wrap().children(STATUSES.map(legend))
        .child(div().flex_1())
        .child(div().text_size(12).text_color(t.muted).child(`${sp.done} / ${points(tickets)} pts done`)));
    return card(t, "personal-ov-sprint", sprint.name, body,
      button(t, "personal-ov-board", "Open board", () => actions.setTab("sprint")));
  }

  retroCard({ t, data, actions }) {
    const last = doneSprints(data)[0];
    const items = last?.retro.try ?? [];
    const right = last ? button(t, "personal-ov-retro", last.name, () => actions.showRetro(last.id), { tip: "Open this retro" }) : null;
    if (!items.length) {
      return card(t, "personal-ov-try", "From last retro",
        muted(t, last ? "No \"try next sprint\" items in the last retro." : "Complete a sprint and write a retro: its \"try next sprint\" items show here."), right);
    }
    const item = (x, i) => h_flex().id(`personal-ov-try-${i}`).w_full().min_w(0).gap(8).px(6).py(4).items_center().rounded(6).cursor_pointer()
      .hover((s) => s.bg(t.hover))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click(() => actions.toggleTry(last.id, i))
      .child(div().flex_none().size(14).rounded(3).border(1).flex().items_center().justify_center()
        .border_color(x.done ? t.ansi2 : t.border).bg(x.done ? t.ansi2 : t.background)
        .text_size(10).font_bold().text_color(t.background).child(x.done ? "✓" : ""))
      .child(div().flex_1().min_w(0).text_size(13).text_color(x.done ? t.muted : t.foreground)
        .when(x.done, (el) => el.line_through()).child(x.text));
    const done = items.filter((x) => x.done).length;
    return card(t, "personal-ov-try", `From last retro · ${done}/${items.length}`, v_flex().gap(2).children(items.map(item)), right);
  }

  velocityCard({ t, data }) {
    const sprints = doneSprints(data).slice(0, 5).reverse();
    const vel = velocity(data);
    const right = vel == null ? null : div().text_size(11).text_color(t.muted).child(`avg ${vel} pts`);
    if (!sprints.length) return card(t, "personal-ov-velocity", "Velocity", muted(t, "Bars appear after your first completed sprint."), right);
    const max = Math.max(1, ...sprints.flatMap((s) => [s.result?.committedPts ?? 0, s.result?.donePts ?? 0]));
    const bar = (value, color) => div().flex_none().w(16).rounded(2).bg(color)
      .h(Math.max(2, Math.round((value / max) * CHART_H))).tooltip(`${value} pts`);
    const group = (s) => {
      const c = s.result?.committedPts ?? 0, d = s.result?.donePts ?? 0;
      return v_flex().flex_1().min_w(0).gap(6).items_center()
        .child(div().text_size(10.5).text_color(t.muted).child(`${d}/${c}`))
        .child(h_flex().h(CHART_H).gap(3).items_end()
          .child(bar(c, tint(t.muted, "55")))
          .child(bar(d, t.accent)))
        .child(div().text_size(11).text_color(t.muted).truncate().child(s.name));
    };
    const key = (color, text) => h_flex().gap(5).items_center()
      .child(div().size(8).rounded(2).bg(color)).child(div().text_size(11).text_color(t.muted).child(text));
    return card(t, "personal-ov-velocity", "Velocity", v_flex().gap(10)
      .child(h_flex().w_full().gap(8).items_end().children(sprints.map(group)))
      .child(h_flex().gap(12).child(key(tint(t.muted, "55"), "committed")).child(key(t.accent, "done"))), right);
  }

  labelsCard({ t, data }) {
    const open = data.tickets.filter((x) => x.status !== "done" && !x.icebox);
    const by = new Map();
    for (const x of open) by.set(x.label ?? "", (by.get(x.label ?? "") ?? 0) + (x.points ?? 0));
    const rows = [...by.entries()].filter(([, n]) => n > 0).sort((a, b) => b[1] - a[1]);
    const right = div().text_size(11).text_color(t.muted).child(`${points(open)} pts open`);
    if (!rows.length) return card(t, "personal-ov-labels", "Open points by label", muted(t, "No estimated open tickets yet."), right);
    const max = rows[0][1];
    const line = ([name, n]) => h_flex().w_full().gap(10).items_center()
      .child(div().flex_none().w(96).truncate().text_size(12).text_color(name ? t.foreground : t.muted).child(name || "No label"))
      .child(div().flex_1().min_w(0).child(progressBar(t, [{ value: n, color: name ? labelColor(t, name) : t.muted }], max, 8)))
      .child(div().flex_none().w(40).text_size(12).text_color(t.muted).child(`${n} pts`));
    return card(t, "personal-ov-labels", "Open points by label", v_flex().gap(8).children(rows.map(line)), right);
  }

  dueCard({ t, data, today: day, actions }) {
    const due = dueSoon(data, 14, day);
    if (!due.length) return card(t, "personal-ov-due", "Due soon", muted(t, "Nothing due in the next 14 days."));
    const line = (x) => {
      const d = dueText(t, x, day);
      return row(t, `personal-ov-due-${x.key}`, () => actions.openTicket(x.key))
        .child(priorityMark(t, x.priority))
        .child(div().flex_none().text_size(11).text_color(t.muted).child(x.key))
        .child(div().flex_1().min_w(0).truncate().text_size(13).child(x.title || "Untitled"))
        .child(labelChip(t, x.label))
        .child(pointsBadge(t, x.points))
        .child(div().flex_none().w(84).text_size(11.5).text_color(d.color).child(d.text));
    };
    const more = due.length > 8 ? muted(t, `+${due.length - 8} more`) : div();
    return card(t, "personal-ov-due", "Due soon", v_flex().gap(1).children(due.slice(0, 8).map(line)).child(more),
      div().text_size(11).text_color(t.muted).child("next 14 days"));
  }

  activityCard({ t, data, actions }) {
    const items = recentActivity(data, 6);
    if (!items.length) return card(t, "personal-ov-activity", "Recent activity", muted(t, "No activity yet."));
    const color = (by) => (by === "agent" ? t.ansi5 ?? t.accent : t.accent);
    const line = (a, i) => row(t, `personal-ov-act-${i}`, () => actions.openTicket(a.key))
      .child(div().flex_none().size(8).rounded(4).bg(color(a.by)))
      .child(div().flex_none().w(40).text_size(11.5).font_medium().text_color(color(a.by)).child(a.by))
      .child(div().flex_none().text_size(11).text_color(t.muted).child(a.key))
      .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(t.foreground)
        .tooltip(a.title || a.key).child(a.comment ? `“${a.what}”` : a.what))
      .child(div().flex_none().text_size(11).text_color(t.muted).child(ago(a.at)));
    return card(t, "personal-ov-activity", "Recent activity", v_flex().gap(1).children(items.map(line)));
  }
}
