// Personal: the Sprint board. The active sprint's header (dates, days left, goal, progress, a small
// burndown) over four status columns. Drag a card to another column, or use its ← → arrows; click a
// card to open it. "Complete sprint" asks where unfinished tickets go first.
// See the view contract at the top of main.js.
import { div } from "gpui-kit";
import { h_flex, v_flex, Scrollbar } from "gpui-base";
import {
  STATUSES, STATUS_NAMES, activeSprint, planningSprint, sprintTickets, points, statusPoints,
  daysLeft, daysBetween, today,
} from "./store.js";
import { tint, statusColor, pill, labelChip, priorityMark, pointsBadge, progressBar, button, shortDate, errorLine } from "./ui.js";

const CHART_W = 180, CHART_H = 40;

/** Remaining points at the start (index 0) and at the end of each sprint day, up to `day`.
 *  The store keeps no daily history: a done ticket counts as burned on the day of its `done` stamp
 *  (today when it has none; the first day when it's before the start). */
export function burndown(sprint, tickets, day = today()) {
  const total = points(tickets);
  const days = sprint.start && sprint.end ? daysBetween(sprint.start, sprint.end) + 1 : 0;
  if (!(days > 0)) return { days: 0, total, remaining: [total] };
  const burned = new Array(days).fill(0);
  for (const t of tickets) {
    if (t.status !== "done" || !t.points) continue;
    const doneDay = t.done ? today(new Date(t.done)) : day;
    const i = Math.min(days - 1, Math.max(0, daysBetween(sprint.start, doneDay)));
    burned[i] += t.points;
  }
  const upTo = Math.min(days, daysBetween(sprint.start, day) + 1); // days that have started
  const remaining = [total];
  for (let i = 0; i < upTo; i++) remaining.push(remaining[i] - burned[i]);
  return { days, total, remaining };
}

export default class Sprint {
  init(_ctx, _cx) {
    this.pressed = null; // the card being dragged (its key)
    this.over = null; // the status column it would land in
    this.hovered = null; // the card under the pointer: shows its arrows
    this.confirm = false; // the "Complete sprint" question is up
    this.error = null;
  }

  // ---- drag between columns (mouse down on a card, move over a column, let go there)

  dropZone(el, ctx, status) {
    return el
      .on_mouse_move((_e, cx) => {
        if (this.pressed === null) return;
        const from = ctx.data.tickets.find((x) => x.key === this.pressed)?.status;
        const over = from === status ? null : status;
        if (over !== this.over) { this.over = over; cx.notify(); }
      })
      .on_mouse_up("left", (_e, cx) => this.drop(ctx, cx));
  }

  drop(ctx, cx) {
    const key = this.pressed, to = this.over;
    this.pressed = null; this.over = null;
    if (key && to) ctx.actions.setStatus(key, to);
    cx.notify();
  }

  release(cx) {
    if (this.pressed === null) return;
    this.pressed = null; this.over = null;
    cx.notify();
  }

  // ---- pieces

  arrow(ctx, tk, dir) {
    const { t } = ctx, i = STATUSES.indexOf(tk.status) + dir, to = STATUSES[i];
    const el = div().id(`ps-mv-${dir < 0 ? "l" : "r"}-${tk.key}`).w(18).h(18).flex().items_center().justify_center()
      .rounded(4).text_size(12).text_color(t.muted);
    if (!to) return el.invisible();
    return el.cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground)).tooltip(`Move to ${STATUS_NAMES[to]}`)
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => { cx.stop_propagation(); ctx.actions.setStatus(tk.key, to); })
      .child(dir < 0 ? "←" : "→");
  }

  card(ctx, tk) {
    const { t } = ctx, on = ctx.ticketKey === tk.key, link = tk.links[0];
    const dragging = this.pressed === tk.key && this.over !== null;
    return v_flex().id(`ps-card-${tk.key}`).flex_none().min_w(0).gap(5).px(8).py(6).rounded(6).border(1)
      .border_color(on ? t.accent : t.border).border_l(3).border_color(on ? t.accent : statusColor(t, tk.status))
      .bg(t.background).cursor_pointer().hover((s) => s.bg(t.hover))
      .when(dragging, (el) => el.opacity(0.5))
      .on_mouse_down("left", () => { this.pressed = tk.key; this.over = null; })
      .on_hover((h, cx) => {
        if (h) this.hovered = tk.key; else if (this.hovered === tk.key) this.hovered = null;
        cx.notify();
      })
      .on_click(() => ctx.actions.openTicket(tk.key))
      .child(div().text_size(12.5).text_color(t.foreground).child(tk.title || "Untitled"))
      .child(h_flex().gap(6).items_center().min_w(0)
        .child(priorityMark(t, tk.priority))
        .child(div().flex_none().text_size(11).font_semibold().text_color(t.muted).child(tk.key))
        .child(labelChip(t, tk.label))
        .child(div().flex_1())
        .child(h_flex().flex_none().gap(2).when(this.hovered !== tk.key, (el) => el.invisible())
          .child(this.arrow(ctx, tk, -1))
          .child(this.arrow(ctx, tk, 1)))
        .child(pointsBadge(t, tk.points)))
      .when(Boolean(link), (el) => el.child(div().text_size(11).text_color(t.muted).truncate()
        .child(`↗ ${link.title || link.ref || link.kind}`)));
  }

  column(ctx, status, tickets, last) {
    const { t } = ctx, items = tickets.filter((x) => x.status === status), id = `ps-col-${status}`;
    const target = this.pressed !== null && this.over === status;
    const col = v_flex().id(`${id}-zone`).flex_1().min_w(0).min_h(0)
      .when(!last, (el) => el.border_r(1).border_color(t.border))
      .when(target, (el) => el.bg(tint(t.accent, "14")))
      .child(h_flex().flex_none().p(8).gap(6).items_center().text_size(12)
        .child(div().size(8).rounded(4).bg(statusColor(t, status)))
        .child(div().font_semibold().text_color(t.foreground).child(STATUS_NAMES[status]))
        .child(div().text_color(t.muted).child(String(items.length)))
        .child(div().flex_1())
        .child(div().text_size(11).text_color(t.muted).child(`${points(items)} pts`)))
      .child(div().flex_1().min_h(0).relative()
        .child(v_flex().id(id).absolute().inset_0().overflow_y_scroll().px(8).pb(8).gap(6)
          .children(items.length ? items.map((x) => this.card(ctx, x))
            : [div().text_size(11.5).text_color(t.dim ?? t.muted).child(target ? "Drop here" : "Nothing here")]))
        .child(Scrollbar.vertical(id).absolute().inset_0()));
    return this.dropZone(col, ctx, status);
  }

  // Remaining points per day (accent steps) against the ideal straight line (dim dots).
  chart(ctx, sprint, tickets) {
    const { t } = ctx, { days, total, remaining } = burndown(sprint, tickets, ctx.today);
    const box = div().relative().flex_none().w(CHART_W).h(CHART_H).border_b(1).border_l(1).border_color(t.border);
    if (!total || days < 1) return box.child(div().absolute().inset_0().flex().items_center().justify_center()
      .text_size(10.5).text_color(t.muted).child("no points yet"));
    const x = (i) => (i / days) * (CHART_W - 2);
    const y = (v) => (1 - v / total) * (CHART_H - 2);
    const dots = [];
    for (let k = 0; k <= 36; k++) {
      dots.push(div().absolute().left((k / 36) * (CHART_W - 2)).top((k / 36) * (CHART_H - 2)).size(2).rounded(1).bg(t.dim ?? t.muted));
    }
    const line = [], c = t.accent;
    for (let i = 1; i < remaining.length; i++) {
      const a = y(remaining[i - 1]), b = y(remaining[i]);
      line.push(div().absolute().left(x(i - 1)).top(a).w(Math.max(2, x(i) - x(i - 1))).h(2).bg(c));
      if (b !== a) line.push(div().absolute().left(x(i)).top(Math.min(a, b)).w(2).h(Math.abs(b - a) + 2).bg(c));
    }
    const now = remaining[remaining.length - 1], i = remaining.length - 1;
    const ideal = Math.round(total * (1 - i / days) * 10) / 10;
    return box.id("ps-burndown").tooltip(`Burndown: ${now} of ${total} pts left · ideal ${ideal}`).children([...dots, ...line]);
  }

  header(ctx, sprint, tickets) {
    const { t } = ctx, left = daysLeft(sprint, ctx.today), sp = statusPoints(tickets), total = points(tickets);
    const pct = total ? Math.round((sp.done / total) * 100) : 0;
    const leftPill = left === 0 ? pill(t, "ended", t.ansi1) : left === 1 ? pill(t, "last day", t.ansi3) : pill(t, `${left} days left`, t.accent);
    return h_flex().flex_none().gap(16).px(16).py(12).items_center().border_b(1).border_color(t.border)
      .child(v_flex().flex_1().min_w(0).gap(6)
        .child(h_flex().gap(8).items_center()
          .child(div().text_size(15).font_semibold().text_color(t.foreground).child(sprint.name))
          .child(div().text_size(12).text_color(t.muted).child(`${shortDate(sprint.start)} – ${shortDate(sprint.end)}`))
          .child(leftPill))
        .child(div().text_size(12).text_color(sprint.goal ? t.foreground : t.muted).truncate().child(sprint.goal || "No goal set"))
        .child(h_flex().gap(10).items_center()
          .child(div().flex_1().max_w(420).child(progressBar(t, [
            { value: sp.done, color: statusColor(t, "done") },
            { value: sp.doing, color: statusColor(t, "doing") },
            { value: sp.blocked, color: statusColor(t, "blocked") },
          ], total || 1)))
          .child(div().text_size(11).text_color(t.muted).child(`${sp.done} / ${total} pts · ${pct}%`))))
      .child(v_flex().flex_none().gap(3)
        .child(div().text_size(10.5).text_color(t.muted).child("Burndown"))
        .child(this.chart(ctx, sprint, tickets)))
      .child(button(t, "ps-complete", "Complete sprint", (_e, cx) => { this.confirm = true; this.error = null; cx.notify(); }));
  }

  // The question "Complete sprint" asks: where unfinished tickets go.
  confirmStrip(ctx, sprint, tickets) {
    const { t } = ctx, open = tickets.filter((x) => x.status !== "done"), plan = planningSprint(ctx.data);
    const complete = (carry) => (_e, cx) => {
      const r = ctx.actions.completeSprint(sprint.id, carry);
      this.confirm = false;
      this.error = r?.error ?? null;
      cx.notify();
    };
    const cancel = (_e, cx) => { this.confirm = false; cx.notify(); };
    const strip = h_flex().flex_none().gap(8).px(16).py(8).items_center().border_b(1).border_color(t.border).bg(tint(t.accent, "10"));
    if (!open.length) {
      return strip.child(div().flex_1().text_size(12).child(`Everything is done. Complete ${sprint.name}?`))
        .child(button(t, "ps-c-done", "Complete", complete("next"), { primary: true }))
        .child(button(t, "ps-c-cancel", "Cancel", cancel));
    }
    const nextName = plan ? plan.name : "a new sprint";
    return strip.child(div().flex_1().min_w(0).truncate().text_size(12)
        .child(`${open.length} unfinished ticket${open.length === 1 ? "" : "s"} (${points(open)} pts). Move them to:`))
      .child(button(t, "ps-c-next", `Next sprint (${nextName})`, complete("next"), { primary: true }))
      .child(button(t, "ps-c-backlog", "Backlog", complete("backlog")))
      .child(button(t, "ps-c-cancel", "Cancel", cancel));
  }

  empty(ctx) {
    const { t } = ctx, plan = planningSprint(ctx.data);
    return v_flex().size_full().items_center().justify_center().gap(10)
      .child(div().text_size(15).font_semibold().text_color(t.foreground).child("No active sprint"))
      .child(div().text_size(12).text_color(t.muted).child(plan
        ? `${plan.name} is being planned (${sprintTickets(ctx.data, plan.id).length} tickets). Start it from the Backlog.`
        : "Plan a sprint from the Backlog: pick tickets, then start it."))
      .child(button(t, "ps-to-backlog", "Go to Backlog", () => ctx.actions.setTab("backlog"), { primary: true }));
  }

  render(ctx, _cx) {
    const { t } = ctx, sprint = activeSprint(ctx.data);
    if (!sprint) { this.confirm = false; return this.empty(ctx); }
    const tickets = sprintTickets(ctx.data, sprint.id);
    return v_flex().id("ps-board").size_full().min_h(0)
      // A press ends wherever it's let go; leaving the board ends it too, so it doesn't stay armed.
      .on_mouse_up("left", (_e, cx) => this.release(cx))
      .on_hover((h, cx) => { if (!h) this.release(cx); })
      .child(this.header(ctx, sprint, tickets))
      .when(this.confirm, (el) => el.child(this.confirmStrip(ctx, sprint, tickets)))
      .when(Boolean(this.error), (el) => el.child(div().px(16).py(4).child(errorLine(t, this.error))))
      .child(h_flex().flex_1().min_h(0).items_stretch()
        .children(STATUSES.map((s, i) => this.column(ctx, s, tickets, i === STATUSES.length - 1))));
  }
}
