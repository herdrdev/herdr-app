// Personal: the Retros screen. Left, every sprint (newest first); main, the selected sprint's retro:
// its numbers, three lanes (Went well / Didn't go well / Try next sprint) and the unfinished
// tickets with where they went. See the view contract at the top of main.js.
import { div } from "gpui-kit";
import { h_flex, v_flex, Input, InputState, Scrollbar } from "gpui-base";
import { findSprint, findTicket, doneSprints, sprintsNewestFirst, sprintTickets, points, statusPoints } from "./store.js";
import { tint, pill, card, kpi, button, labelChip, pointsBadge, statusColor, shortDate } from "./ui.js";

const LANES = [
  ["well", "Went well", "What went well?"],
  ["bad", "Didn't go well", "What didn't go well?"],
  ["try", "Try next sprint", "What to try next sprint?"],
];
const STATE_TONE = (t) => ({ planning: t.muted, active: t.accent, done: t.ansi2 });

export default class Retro {
  init(_ctx, _cx) {
    this.sel = null; // the sprint picked in the list
    this.seen = null; // the last ctx.retroSprint: a new one (showRetro, completeSprint) wins over sel
    this.current = null; // the sprint shown, for the inputs' handlers
    this.actions = null;
    this.editing = null; // { lane, i } of the item being edited
    this.add = {};
    for (const [lane, , hint] of LANES) {
      const s = InputState.new({ placeholder: hint });
      s.on("submit", (_e, cx) => {
        const text = s.value().trim();
        if (!text || !this.current) return;
        this.actions.addRetro(this.current, lane, text);
        s.set_value("");
        cx.notify();
      });
      this.add[lane] = s;
    }
    this.edit = InputState.new({ placeholder: "Empty removes it" });
    this.edit.on("submit", (_e, cx) => this.saveEdit(cx));
    this.edit.on("blur", (_e, cx) => this.saveEdit(cx));
  }

  startEdit(lane, i, text, cx) {
    this.editing = { lane, i };
    this.edit.set_value(text);
    this.edit.focus();
    cx.notify();
  }

  saveEdit(cx) {
    const e = this.editing;
    if (!e || !this.current) return;
    this.editing = null;
    const text = this.edit.value().trim();
    if (text) this.actions.editRetro(this.current, e.lane, e.i, text);
    else this.actions.removeRetro(this.current, e.lane, e.i);
    cx.notify();
  }

  // ---- left: the sprint list

  row(ctx, s, on) {
    const { t } = ctx;
    const tickets = s.state === "done" ? null : sprintTickets(ctx.data, s.id);
    const pts = s.result ? `${s.result.donePts}/${s.result.committedPts} pts` : `${statusPoints(tickets).done}/${points(tickets)} pts`;
    return v_flex().id(`pr-sprint-${s.id}`).gap(3).px(10).py(7).rounded(6).cursor_pointer()
      .bg(on ? t.selected : t.background).hover((st) => st.bg(t.hover))
      .on_click((_e, cx) => { this.sel = s.id; this.editing = null; cx.notify(); })
      .child(h_flex().gap(6).items_center()
        .child(div().flex_1().min_w(0).truncate().text_size(12.5).font_medium().text_color(t.foreground).child(s.name))
        .child(pill(t, s.state, STATE_TONE(t)[s.state])))
      .child(h_flex().gap(6).text_size(11).text_color(t.muted)
        .child(div().flex_1().child(s.start ? `${shortDate(s.start)} – ${shortDate(s.end)}` : ""))
        .child(div().child(pts)));
  }

  // ---- main: the selected sprint

  stats(ctx, s) {
    const { t } = ctx, r = s.result ?? { committedPts: 0, donePts: 0 };
    const pct = r.committedPts ? Math.round((r.donePts / r.committedPts) * 100) : 0;
    const added = s.added.map((k) => findTicket(ctx.data, k)).filter(Boolean);
    const done = doneSprints(ctx.data), i = done.findIndex((x) => x.id === s.id);
    const prev = i < 0 ? [] : done.slice(i + 1, i + 4);
    const avg = prev.length ? Math.round((prev.reduce((n, x) => n + (x.result?.donePts ?? 0), 0) / prev.length) * 10) / 10 : null;
    const diff = avg == null ? null : Math.round((r.donePts - avg) * 10) / 10;
    const trend = diff == null ? "first done sprint" : `${diff > 0 ? "↑" : diff < 0 ? "↓" : "="} ${Math.abs(diff)} vs avg ${avg} of previous ${prev.length}`;
    const tone = diff == null || diff === 0 ? null : diff > 0 ? t.ansi2 : t.ansi3;
    return h_flex().gap(10)
      .child(kpi(t, "Committed", `${r.committedPts} pts`, `${s.committed.length} tickets at start`))
      .child(kpi(t, "Done", `${pct}%`, `${r.donePts} of ${r.committedPts} pts`))
      .child(kpi(t, "Added mid-sprint", String(added.length), `${points(added)} pts`, added.length ? t.ansi3 : null))
      .child(kpi(t, "Velocity", `${r.donePts} pts`, trend, tone));
  }

  item(ctx, s, lane, i, x) {
    const { t } = ctx, text = lane === "try" ? x.text : x, editing = this.editing?.lane === lane && this.editing?.i === i;
    if (editing) {
      return h_flex().h(28).px(8).rounded(6).border(1).border_color(t.accent).items_center()
        .child(Input.new(this.edit).flex_1().h_full().text_size(12).text_color(t.foreground));
    }
    return h_flex().id(`pr-${lane}-${i}`).gap(6).px(6).py(4).rounded(6).items_start().hover((st) => st.bg(t.hover))
      .when(lane === "try", (el) => el.child(div().id(`pr-try-tick-${i}`).mt(1).size(14).flex_none().rounded(3).border(1)
        .border_color(x.done ? t.ansi2 : t.border).bg(x.done ? t.ansi2 : t.background)
        .flex().items_center().justify_center().text_size(10).text_color(t.background).cursor_pointer()
        .on_click((_e, cx) => { cx.stop_propagation(); ctx.actions.toggleTry(s.id, i); })
        .child(x.done ? "✓" : "")))
      .child(div().id(`pr-${lane}-text-${i}`).flex_1().min_w(0).text_size(12.5).cursor_text()
        .text_color(lane === "try" && x.done ? t.muted : t.foreground).when(lane === "try" && x.done, (el) => el.line_through())
        .tooltip("Click to edit")
        .on_click((_e, cx) => this.startEdit(lane, i, text, cx))
        .child(text || " "))
      .child(div().id(`pr-${lane}-rm-${i}`).flex_none().px(4).text_size(12).text_color(t.muted).cursor_pointer()
        .hover((st) => st.text_color(t.ansi1)).tooltip("Remove")
        .on_click((_e, cx) => { cx.stop_propagation(); if (this.editing?.lane === lane) this.editing = null; ctx.actions.removeRetro(s.id, lane, i); })
        .child("×"));
  }

  lane(ctx, s, [lane, title]) {
    const { t } = ctx, items = s.retro[lane];
    const color = { well: t.ansi2, bad: t.ansi1, try: t.accent }[lane];
    return v_flex().flex_1().min_w(0).gap(6).p(12).rounded(8).border(1).border_color(t.border).border_t(3).border_color(color)
      .child(h_flex().gap(6).items_center()
        .child(div().flex_1().text_size(12).font_semibold().text_color(t.foreground).child(title))
        .child(div().text_size(11).text_color(t.muted).child(String(items.length))))
      .child(v_flex().gap(2).children(items.map((x, i) => this.item(ctx, s, lane, i, x))))
      .child(h_flex().h(28).px(8).rounded(6).border(1).border_color(t.border).bg(tint(color, "0d")).items_center()
        .child(Input.new(this.add[lane]).flex_1().h_full().text_size(12).text_color(t.foreground)));
  }

  unfinished(ctx, s) {
    const { t } = ctx, r = s.result, keys = r?.unfinished ?? [];
    const editable = ctx.justCompleted === s.id;
    const where = (tk) => tk.status === "done" ? "done since" : tk.sprint ? (findSprint(ctx.data, tk.sprint)?.name ?? tk.sprint) : "Backlog";
    const rows = keys.map((k) => {
      const tk = findTicket(ctx.data, k);
      if (!tk) return h_flex().px(6).py(4).text_size(12).text_color(t.muted).child(`${k} (deleted)`);
      return h_flex().id(`pr-unf-${k}`).gap(8).px(6).py(4).rounded(6).items_center().cursor_pointer().hover((st) => st.bg(t.hover))
        .on_click(() => ctx.actions.openTicket(k))
        .child(div().size(8).flex_none().rounded(4).bg(statusColor(t, tk.status)))
        .child(div().flex_none().text_size(11).font_semibold().text_color(t.muted).child(k))
        .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(t.foreground).child(tk.title || "Untitled"))
        .child(labelChip(t, tk.label))
        .child(pointsBadge(t, tk.points))
        .child(div().flex_none().w(90).text_size(11).text_color(t.muted).truncate().child(where(tk)));
    });
    const carry = r?.carry === "backlog" ? "backlog" : "next";
    const choice = !keys.length ? div() : editable
      ? h_flex().gap(6).items_center()
        .child(div().text_size(11).text_color(t.muted).child("Moved to"))
        .child(button(t, "pr-carry-next", "Next sprint", () => ctx.actions.setCarry(s.id, "next"), { primary: carry === "next" }))
        .child(button(t, "pr-carry-backlog", "Backlog", () => ctx.actions.setCarry(s.id, "backlog"), { primary: carry === "backlog" }))
      : div().text_size(11).text_color(t.muted).child(carry === "next" ? "Carried to the next sprint" : "Moved to the backlog");
    const body = keys.length ? v_flex().gap(2).children(rows) : div().text_size(12).text_color(t.muted).child("Everything was done.");
    return card(t, "pr-unfinished", `Unfinished (${keys.length})`, body, choice);
  }

  notDone(ctx, s) {
    const { t } = ctx, active = s.state === "active";
    return v_flex().gap(10).items_start()
      .child(div().text_size(12.5).text_color(t.muted).child(active
        ? "This sprint is still running. Its retro opens when you complete it on the Sprint board."
        : "This sprint is being planned. Its retro opens once it has run and been completed."))
      .child(button(t, "pr-goto", active ? "Open Sprint board" : "Open Backlog", () => ctx.actions.setTab(active ? "sprint" : "backlog"), { primary: true }));
  }

  main(ctx, s) {
    const { t } = ctx;
    const head = h_flex().gap(8).items_center()
      .child(div().text_size(16).font_semibold().text_color(t.foreground).child(s.name))
      .child(div().text_size(12).text_color(t.muted).child(s.start ? `${shortDate(s.start)} – ${shortDate(s.end)}` : ""))
      .child(pill(t, s.state, STATE_TONE(t)[s.state]));
    const col = v_flex().gap(14).p(16)
      .child(v_flex().gap(4).child(head)
        .when(Boolean(s.goal), (el) => el.child(div().text_size(12).text_color(t.muted).child(`Goal: ${s.goal}`))));
    if (s.state !== "done") return col.child(this.notDone(ctx, s));
    return col.child(this.stats(ctx, s))
      .child(h_flex().gap(10).items_start().children(LANES.map((l) => this.lane(ctx, s, l))))
      .child(this.unfinished(ctx, s));
  }

  render(ctx, _cx) {
    const { t } = ctx;
    this.actions = ctx.actions;
    if (ctx.retroSprint !== this.seen) { this.seen = ctx.retroSprint; if (ctx.retroSprint) { this.sel = ctx.retroSprint; this.editing = null; } }
    const list = sprintsNewestFirst(ctx.data);
    const s = findSprint(ctx.data, this.sel) ?? doneSprints(ctx.data)[0] ?? list[0] ?? null;
    if (s?.id !== this.current) this.editing = null;
    this.current = s?.id ?? null;

    if (!s) {
      return v_flex().size_full().items_center().justify_center().gap(10)
        .child(div().text_size(15).font_semibold().text_color(t.foreground).child("No sprints yet"))
        .child(div().text_size(12).text_color(t.muted).child("Plan one from the Backlog; its retro shows here once it's complete."))
        .child(button(t, "pr-empty-backlog", "Go to Backlog", () => ctx.actions.setTab("backlog"), { primary: true }));
    }

    return h_flex().size_full().min_h(0)
      .child(v_flex().w(240).flex_none().h_full().min_h(0).border_r(1).border_color(t.border)
        .child(div().flex_none().px(12).pt(12).pb(6).text_size(11).font_medium().text_color(t.dim ?? t.muted).child("Sprints"))
        .child(div().flex_1().min_h(0).relative()
          .child(v_flex().id("pr-list").absolute().inset_0().overflow_y_scroll().px(6).pb(8).gap(2)
            .children(list.map((x) => this.row(ctx, x, x.id === s.id))))
          .child(Scrollbar.vertical("pr-list").absolute().inset_0())))
      .child(div().flex_1().min_w(0).h_full().relative()
        .child(v_flex().id("pr-main").absolute().inset_0().overflow_y_scroll().child(this.main(ctx, s)))
        .child(Scrollbar.vertical("pr-main").absolute().inset_0()));
  }
}
