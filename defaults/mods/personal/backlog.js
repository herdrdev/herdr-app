// Personal: the Backlog screen (see the view contract at the top of main.js). Left, the backlog in
// rank order, with the planning sprint's tickets shown in place and highlighted; the icebox folded
// under it. Right, the sprint being planned. Rows drag (press, move, let go, the way the agents
// list does it): onto a backlog row puts the ticket right before it, onto the planning panel puts
// it in the sprint, onto the icebox header ices it. Every move also has a button on the row.
import { div } from "gpui-kit";
import { h_flex, v_flex, Input, InputState } from "gpui-base";
import { backlogTickets, iceboxTickets, sprintTickets, planningSprint, activeSprint, points, velocity, isOverdue } from "./store.js";
import { tint, labelChip, labelColor, priorityMark, pointsBadge, progressBar, button, sectionLabel, errorLine, shortDate, pill } from "./ui.js";

const stop = (_e, cx) => cx.stop_propagation();
const PLAN_ZONE = "@plan", END_ZONE = "@end", ICE_ZONE = "@ice";

export default class Backlog {
  init(ctx, _cx) {
    this.actions = ctx.actions;
    this.query = ""; this.label = null; this.iceOpen = false; this.startError = null;
    this.pressed = null; // the ticket being dragged
    this.over = null;    // where it would land: a ticket key, or one of the zones above
    this.search = InputState.new({ placeholder: "Filter" });
    this.search.on("change", (_e, cx) => { this.query = this.search.value(); cx.notify(); });
    this.goal = InputState.new({ placeholder: "What should this sprint achieve?" });
    this.goalFor = null; // the sprint whose goal is being edited
    this.goal.on("blur", (_e, cx) => this.saveGoal(cx));
    this.goal.on("submit", (_e, cx) => { this.saveGoal(cx); this.goal.blur(); });
  }

  saveGoal(cx) {
    if (!this.goalFor) return;
    const id = this.goalFor;
    this.goalFor = null;
    this.actions.updateSprint(id, { goal: this.goal.value().trim() });
    cx.notify();
  }

  matches(tk) {
    const q = this.query.trim().toLowerCase();
    if (this.label && tk.label !== this.label) return false;
    return !q || `${tk.key} ${tk.title} ${tk.description}`.toLowerCase().includes(q);
  }

  // ---- drag

  zone(el, key) {
    return el
      .on_mouse_move((_e, cx) => {
        if (this.pressed === null) return;
        const over = key === this.pressed ? null : key;
        if (over !== this.over) { this.over = over; cx.notify(); }
      })
      .on_mouse_up("left", (_e, cx) => this.drop(cx));
  }

  target(key) {
    return this.pressed !== null && this.over === key;
  }

  drop(cx) {
    const from = this.pressed, over = this.over, data = this.data;
    this.pressed = null; this.over = null;
    if (from !== null && over !== null && data) {
      const a = this.actions, plan = planningSprint(data);
      const tk = data.tickets.find((x) => x.key === from);
      const onto = data.tickets.find((x) => x.key === over);
      if (!tk) { /* gone meanwhile */ }
      else if (over === PLAN_ZONE) this.toPlan(tk);
      else if (over === ICE_ZONE) { if (tk.sprint) a.setSprint(tk.key, null); if (!tk.icebox) a.updateTicket(tk.key, { icebox: true }); }
      else if (over === END_ZONE) a.placeTicket(tk.key, null);
      else if (onto && plan && onto.sprint === plan.id) this.toPlan(tk); // a highlighted row is in the sprint
      else if (onto) a.placeTicket(tk.key, onto.key);
    }
    cx.notify();
  }

  // A press ends wherever it's let go: one outside a drop zone moves nothing.
  release(cx) {
    if (this.pressed === null) return;
    this.pressed = null; this.over = null;
    cx.notify();
  }

  toPlan(tk) {
    const plan = planningSprint(this.data) ?? this.actions.planNextSprint();
    if (tk.sprint !== plan.id) this.actions.setSprint(tk.key, plan.id);
  }

  // Up or down one place among the backlog's own tickets.
  shift(tk, by) {
    const list = backlogTickets(this.data), i = list.findIndex((x) => x.key === tk.key);
    if (i < 0) return;
    if (by < 0 && i > 0) this.actions.placeTicket(tk.key, list[i - 1].key);
    if (by > 0 && i < list.length - 1) this.actions.placeTicket(tk.key, list[i + 2]?.key ?? null);
  }

  render(ctx, _cx) {
    const { t, data, today } = ctx;
    const a = this.actions;
    this.data = data;
    const plan = planningSprint(data);
    const inPlan = plan ? sprintTickets(data, plan.id) : [];
    const backlog = backlogTickets(data);
    // The backlog with the planning sprint's tickets in rank order among it.
    const rows = [...backlog, ...inPlan].sort((x, y) => x.rank - y.rank).filter((x) => this.matches(x));
    const ice = iceboxTickets(data).filter((x) => this.matches(x));

    const small = (id, label, tip, onClick, on = true) => div().id(id).flex_none().px(5).h(20).flex().items_center().rounded(4)
      .text_size(11).text_color(on ? t.muted : t.dim ?? t.muted)
      .when(on, (el) => el.cursor_pointer().hover((s) => s.bg(t.hover).text_color(t.foreground)).on_click(onClick))
      .when(!on, (el) => el.opacity(0.4))
      .tooltip(tip).on_mouse_down("left", stop).child(label);

    const row = (tk, where) => {
      const planned = plan && tk.sprint === plan.id;
      const id = `bl-${where}-${tk.key}`;
      const i = backlog.indexOf(tk);
      const actions = where === "ice"
        ? [small(`${id}-thaw`, "Thaw", "Back into the backlog", () => a.updateTicket(tk.key, { icebox: false }))]
        : planned
          ? [small(`${id}-out`, "← backlog", `Take out of ${plan.name}`, () => a.setSprint(tk.key, null))]
          : [
            small(`${id}-up`, "↑", "Up one", () => this.shift(tk, -1), i > 0),
            small(`${id}-down`, "↓", "Down one", () => this.shift(tk, 1), i >= 0 && i < backlog.length - 1),
            small(`${id}-ice`, "❄", "To the icebox", () => a.updateTicket(tk.key, { icebox: true })),
            small(`${id}-in`, "→ sprint", plan ? `Into ${plan.name}` : "Plan the next sprint and put this in it", () => this.toPlan(tk)),
          ];
      return this.zone(h_flex().id(id).h(32).flex_none().px(8).gap(8).items_center().rounded(6).cursor_pointer()
        .border_t(2).border_color(this.target(tk.key) ? t.accent : tint(t.background, "00"))
        .when(Boolean(planned), (el) => el.bg(tint(t.accent, "1a")))
        .when(this.pressed === tk.key && this.over !== null, (el) => el.opacity(0.5))
        .hover((s) => s.bg(t.hover))
        .on_mouse_down("left", () => { this.pressed = tk.key; this.over = null; })
        .on_click(() => a.openTicket(tk.key))
        .child(div().w(12).flex_none().text_size(12).text_color(t.dim ?? t.muted).cursor_grab().tooltip("Drag to move").child("⋮⋮"))
        .child(div().w(58).flex_none().text_size(11.5).text_color(t.muted).truncate().child(tk.key))
        .child(div().flex_1().min_w(0).truncate().text_color(tk.title ? t.foreground : t.muted).child(tk.title || "Untitled"))
        .when(Boolean(planned), (el) => el.child(pill(t, plan.name, t.accent)))
        .child(div().w(96).flex_none().flex().justify_end().child(labelChip(t, tk.label)))
        .child(priorityMark(t, tk.priority))
        .child(pointsBadge(t, tk.points))
        .child(div().w(48).flex_none().text_size(11).text_right()
          .text_color(isOverdue(tk, today) ? t.ansi1 : t.muted).child(shortDate(tk.due)))
        .child(h_flex().w(130).flex_none().justify_end().gap(1).children(actions)), tk.key);
    };

    // ---- left: filters, the list, the icebox
    const filterChip = (id, label, on, onClick, color = t.accent) => div().id(id).h(22).px(8).flex().flex_none().items_center().rounded(11)
      .text_size(11.5).border(1).border_color(on ? color : t.border).bg(on ? tint(color, "26") : t.background)
      .text_color(on ? t.foreground : t.muted).cursor_pointer().hover((s) => s.text_color(t.foreground))
      .on_mouse_down("left", stop).on_click(onClick).child(label);
    const labels = data.config.labels.map((l) => l.name);
    const toolbar = h_flex().flex_none().gap(6).items_center().flex_wrap()
      .child(h_flex().id("bl-search").w(180).h(26).px(8).items_center().rounded(6).border(1).border_color(t.border).cursor_text()
        .on_mouse_down("left", stop)
        .child(Input.new(this.search).flex_1().min_w(0).h_full().text_size(12).text_color(t.foreground)))
      .child(filterChip("bl-lb-all", "All", this.label === null, (_e, cx) => { this.label = null; cx.notify(); }))
      .children(labels.map((name, i) => filterChip(`bl-lb-${i}`, name, this.label === name,
        (_e, cx) => { this.label = this.label === name ? null : name; cx.notify(); }, labelColor(t, name))));

    const head = h_flex().h(24).flex_none().px(8).gap(8).items_center().text_size(10.5).font_medium().text_color(t.dim ?? t.muted)
      .child(div().w(12).flex_none())
      .child(div().w(58).flex_none().child("KEY"))
      .child(div().flex_1().child("TITLE"))
      .child(div().w(96).flex_none().text_right().child("LABEL"))
      .child(div().w(14).flex_none())
      .child(div().w(20).flex_none().child("PTS"))
      .child(div().w(48).flex_none().text_right().child("DUE"))
      .child(div().w(130).flex_none());

    const filtered = Boolean(this.query.trim()) || this.label !== null;
    const empty = div().px(8).py(12).text_size(12).text_color(t.muted)
      .child(filtered ? "No ticket matches." : "The backlog is empty. Make a ticket with + New ticket.");
    const end = this.zone(div().id("bl-end").h(28).flex_none().mx(8).rounded(6)
      .when(this.pressed !== null, (el) => el.border(1).border_dashed().border_color(this.target(END_ZONE) ? t.accent : t.border)
        .flex().items_center().justify_center().text_size(11).text_color(t.muted).child("Bottom of the backlog")), END_ZONE);

    const iceHead = this.zone(h_flex().id("bl-ice-head").h(30).flex_none().px(8).mt(10).gap(6).items_center().rounded(6).cursor_pointer()
      .text_size(11.5).font_medium().text_color(t.muted).hover((s) => s.text_color(t.foreground))
      .when(this.target(ICE_ZONE), (el) => el.bg(t.selected).border(1).border_color(t.accent))
      .on_mouse_down("left", stop)
      .on_click((_e, cx) => { this.iceOpen = !this.iceOpen; cx.notify(); })
      .child(this.iceOpen ? "▾" : "▸")
      .child(`Icebox · ${ice.length}`)
      .child(div().text_color(t.dim ?? t.muted).child(`${points(ice)} pts`)), ICE_ZONE);

    const left = v_flex().flex_1().min_w(0).h_full().p(16).gap(10)
      .child(h_flex().gap(10).items_center()
        .child(div().text_size(15).font_semibold().child("Backlog"))
        .child(div().text_size(12).text_color(t.muted).child(`${backlog.length} tickets · ${points(backlog)} pts`)))
      .child(toolbar)
      .child(head)
      .child(v_flex().id("bl-list").flex_1().min_h(0).overflow_y_scrollbar().gap(1)
        .children(rows.map((tk) => row(tk, "bl")))
        .when(rows.length === 0, (el) => el.child(empty))
        .child(end)
        .child(iceHead)
        .when(this.iceOpen, (el) => el.children(ice.map((tk) => row(tk, "ice")))
          .when(ice.length === 0, (el) => el.child(div().px(8).py(6).text_size(12).text_color(t.muted).child("Nothing on ice.")))));

    return h_flex().id("bl").size_full()
      .on_mouse_up("left", (_e, cx) => this.release(cx))
      // Let go outside the page, a drag would stay armed for the next press: leaving ends it.
      .on_hover((on, cx) => { if (!on) this.release(cx); })
      .child(left)
      .child(this.planPanel(ctx, plan, inPlan, small));
  }

  planPanel(ctx, plan, inPlan, small) {
    const { t, data } = ctx;
    const a = this.actions;
    const active = activeSprint(data), vel = velocity(data);
    const panel = v_flex().id("bl-plan").w(360).flex_none().h_full().min_h(0).p(16).gap(12).border_l(1).border_color(t.border);
    if (!plan) {
      return this.zone(panel
        .when(this.target(PLAN_ZONE), (el) => el.bg(tint(t.accent, "14")))
        .child(div().text_size(15).font_semibold().child("Next sprint"))
        .child(div().text_size(12).text_color(t.muted).child(active
          ? `${active.name} runs until ${shortDate(active.end)}. Plan the one after it here.`
          : "No sprint is being planned."))
        .child(h_flex().child(button(t, "bl-plan-new", "Plan next sprint", () => a.planNextSprint(), { primary: true })))
        .when(this.pressed !== null, (el) => el.child(div().text_size(11.5).text_color(t.muted).child("Drop a ticket here to plan the next sprint with it."))), PLAN_ZONE);
    }

    const planned = points(inPlan), over = planned > plan.capacity;
    const editingGoal = this.goalFor === plan.id;
    const goal = div().id("bl-goal").relative().w_full().min_h(28)
      .child(h_flex().id("bl-goal-editor").h(28).px(8).items_center().rounded(6).border(1).border_color(t.border).cursor_text()
        .on_mouse_down("left", stop)
        .child(Input.new(this.goal).flex_1().min_w(0).h_full().text_size(12.5).text_color(t.foreground)))
      .when(!editingGoal, (el) => el.child(div().id("bl-goal-shown").absolute().inset_0().px(8).flex().items_center().rounded(6)
        .bg(t.background).cursor_text().hover((s) => s.bg(t.hover)).tooltip("Click to edit the goal")
        .text_size(12.5).text_color(plan.goal ? t.foreground : t.muted)
        .on_mouse_down("left", stop)
        .on_click((_e, cx) => { this.goalFor = plan.id; this.goal.set_value(plan.goal); this.goal.focus(); cx.notify(); })
        .child(div().truncate().child(plan.goal || "Set a goal..."))));

    const capacity = v_flex().gap(6)
      .child(h_flex().gap(6).items_center().text_size(12)
        .child(div().font_semibold().text_color(over ? t.ansi1 : t.foreground).child(`${planned} / ${plan.capacity} pts`))
        .child(div().text_color(t.muted).child("capacity"))
        .child(small("bl-cap-down", "−", "Less capacity", () => a.updateSprint(plan.id, { capacity: Math.max(0, plan.capacity - 1) })))
        .child(small("bl-cap-up", "+", "More capacity", () => a.updateSprint(plan.id, { capacity: plan.capacity + 1 })))
        .child(div().flex_1())
        .child(div().text_size(11).text_color(t.muted).child(vel == null ? "no velocity yet" : `avg last 3: ${vel}`)))
      .child(progressBar(t, [{ value: Math.min(planned, plan.capacity), color: over ? t.ansi1 : t.accent }], Math.max(plan.capacity, 1), 6))
      .when(over, (el) => el.child(div().text_size(11).text_color(t.ansi1).child(`${planned - plan.capacity} pts over capacity`)));

    const ticketRow = (tk) => this.zone(h_flex().id(`bl-p-${tk.key}`).h(30).flex_none().px(8).gap(8).items_center().rounded(6).cursor_pointer()
      .bg(tint(t.accent, "14")).hover((s) => s.bg(t.hover))
      .when(this.pressed === tk.key && this.over !== null, (el) => el.opacity(0.5))
      .on_mouse_down("left", () => { this.pressed = tk.key; this.over = null; })
      .on_click(() => a.openTicket(tk.key))
      .child(div().w(52).flex_none().text_size(11).text_color(t.muted).truncate().child(tk.key))
      .child(div().flex_1().min_w(0).truncate().text_size(12.5).child(tk.title || "Untitled"))
      .child(priorityMark(t, tk.priority))
      .child(pointsBadge(t, tk.points))
      .child(small(`bl-p-${tk.key}-out`, "←", "Back to the backlog", () => a.setSprint(tk.key, null))), PLAN_ZONE);

    const drop = this.zone(div().id("bl-drop").h(56).flex_none().flex().items_center().justify_center().rounded(8)
      .border(1).border_dashed().border_color(this.target(PLAN_ZONE) ? t.accent : t.border)
      .bg(this.target(PLAN_ZONE) ? tint(t.accent, "14") : t.background)
      .text_size(11.5).text_color(t.muted)
      .child("Drag tickets here, or use → sprint on a row"), PLAN_ZONE);

    const startTip = active ? `${active.name} is still active: complete it first` : inPlan.length ? `Start ${plan.name}` : "Add tickets first";
    const start = () => {
      const err = a.startSprint(plan.id);
      this.startError = err;
      if (err) a.notify(); else a.setTab("sprint");
    };

    return panel
      .child(v_flex().gap(2)
        .child(h_flex().gap(8).items_center()
          .child(div().text_size(15).font_semibold().child(plan.name))
          .child(pill(t, "planning", t.accent)))
        .child(div().text_size(11.5).text_color(t.muted).child(`${shortDate(plan.start)} – ${shortDate(plan.end)}`)))
      .child(v_flex().gap(4).child(div().text_size(11).text_color(t.muted).child("Goal")).child(goal))
      .child(capacity)
      .child(sectionLabel(t, `Tickets · ${inPlan.length}`))
      .child(v_flex().id("bl-plan-list").flex_1().min_h(0).overflow_y_scrollbar().gap(2)
        .children(inPlan.map(ticketRow))
        .child(drop))
      .when(Boolean(this.startError), (el) => el.child(errorLine(t, this.startError)))
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(11).text_color(t.muted).truncate().child(active ? `${active.name} is active` : ""))
        .child(button(t, "bl-start", "Start sprint", start, { primary: true, disabled: Boolean(active) || !inPlan.length, tip: startTip })));
  }
}
