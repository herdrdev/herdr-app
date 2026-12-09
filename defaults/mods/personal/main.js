// Personal: my own tickets and sprints, kept as JSON files in <appHome>/personal/ (see store.js).
// This file is the page shell: header, tabs, "+ New ticket", the store, the reload timer, and the
// ticket panel on the right. Each screen lives in its own file.
//
// THE VIEW CONTRACT (overview.js, backlog.js, sprint.js, retro.js, ticket.js)
// Each default-exports a plain class (not a View; main.js owns the one View):
//
//   export default class Backlog {
//     init(ctx, cx) {}    // optional. Tabs: once, when the page starts. ticket.js: a fresh instance
//                         // each time a ticket opens. cx is an AsyncContext: make InputStates,
//                         // focus handles and timers here; it may be kept for later.
//     render(ctx, cx) {}  // returns one element. cx is the render Context: never call
//                         // cx.notify() or any action from render.
//     dispose(ctx) {}     // optional, ticket.js: called when its panel is closed or replaced by
//                         // another ticket. Save pending edits, then release() the states made
//                         // in init. Actions may be called here.
//   }
//
//   ctx = {
//     t,             theme() colors
//     data,          store.data: { config, tickets[], sprints[], errors[], writeError, loaded }
//                    (read it; change it only through actions)
//     today,         "YYYY-MM-DD"
//     tab,           "overview" | "backlog" | "sprint" | "retros"
//     ticketKey,     the open ticket's key, or null
//     isNew,         ticket.js: true when the open ticket was just made with "+ New ticket"
//     retroSprint,   the sprint id the Retros tab should show (set by showRetro/completeSprint), or null
//     justCompleted, the id of the sprint completed in this session: its carry choice stays editable
//     actions,       see below
//   }
//
//   actions: every Store method that changes data, same arguments and return value, redrawing the
//   page after the change and again once it's saved:
//     createTicket, updateTicket, setStatus, setSprint, placeTicket, deleteTicket, addComment,
//     addCheck, toggleCheck, editCheck, removeCheck, addLink, removeLink, updateConfig,
//     planNextSprint, updateSprint, startSprint, completeSprint, setCarry,
//     addRetro, editRetro, removeRetro, toggleTry
//   plus navigation:
//     setTab(tab), openTicket(key), newTicket(fields?), closeTicket(), showRetro(sprintId),
//     reload(), notify()  (redraw after changing a view's own state outside an event's cx)
//   completeSprint(id, carry) also opens the Retros tab on that sprint.
//
// Views import pure helpers from ./store.js (backlogTickets, velocity, ...) and pieces from ./ui.js.
import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, window, layout, checking } from "herdr";
import { Store, findTicket, today } from "./store.js";
import { button, errorLine } from "./ui.js";
import Overview from "./overview.js";
import Backlog from "./backlog.js";
import Sprint from "./sprint.js";
import Retro from "./retro.js";
import Ticket from "./ticket.js";

const TABS = [["overview", "Overview"], ["backlog", "Backlog"], ["sprint", "Sprint"], ["retros", "Retros"]];
const RELOAD_MS = 30 * 1000;
const MUTATIONS = [
  "createTicket", "updateTicket", "setStatus", "setSprint", "placeTicket", "deleteTicket", "addComment",
  "addCheck", "toggleCheck", "editCheck", "removeCheck", "addLink", "removeLink", "updateConfig",
  "planNextSprint", "updateSprint", "startSprint", "completeSprint", "setCarry",
  "addRetro", "editRetro", "removeRetro", "toggleTry",
];

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

// Shown: the "screens" stack has this page up, or there's no such stack (another layout places it).
function shown() {
  const screens = find(layout(), "screens");
  return !screens || screens.active === "personal";
}

export default class Personal extends View {
  init(_props, cx) {
    this.acx = cx;
    this.store = new Store();
    this.tab = "overview";
    this.ticketKey = null; this.isNew = false; this.ticketView = null;
    this.retroSprint = null; this.justCompleted = null;
    this.loading = false; this.loadError = null;
    this.h = cx.focus_handle();
    this.actions = this.makeActions();
    this.views = { overview: new Overview(), backlog: new Backlog(), sprint: new Sprint(), retros: new Retro() };
    const ctx = this.ctx();
    for (const v of Object.values(this.views)) v.init?.(ctx, cx);
    if (checking()) return;
    this.reload(cx);
    // Agents edit the files too: re-read when the page comes up, and every 30 s while it's up.
    this.shown = shown();
    cx.timer.every(1000, (cx) => {
      const on = shown();
      if (on && !this.shown) this.reload(cx);
      this.shown = on;
    });
    cx.timer.every(RELOAD_MS, (cx) => { if (this.shown) this.reload(cx); });
  }

  makeActions() {
    const notify = () => this.acx.notify();
    const a = {};
    for (const name of MUTATIONS) {
      a[name] = (...args) => {
        const r = this.store[name](...args);
        notify();
        this.acx.spawn(async (cx) => { await this.store.idle(); cx.notify(); });
        return r;
      };
    }
    const complete = a.completeSprint;
    a.completeSprint = (id, carry) => {
      const r = complete(id, carry);
      if (!r?.error) { this.justCompleted = id; this.retroSprint = id; this.tab = "retros"; notify(); }
      return r;
    };
    a.setTab = (tab) => { this.tab = tab; notify(); };
    a.openTicket = (key) => this.openTicket(key, false);
    a.newTicket = (fields = {}) => {
      const t = this.store.createTicket(fields);
      this.acx.spawn(async (cx) => { await this.store.idle(); cx.notify(); });
      this.openTicket(t.key, true);
      return t;
    };
    a.closeTicket = () => { this.dropTicket(); this.h.focus(); notify(); };
    a.showRetro = (id) => { this.retroSprint = id; this.tab = "retros"; notify(); };
    a.reload = () => this.reload(this.acx);
    a.notify = notify;
    return a;
  }

  openTicket(key, isNew) {
    if (key === this.ticketKey && !isNew) return;
    this.dropTicket();
    this.ticketKey = key; this.isNew = isNew;
    this.ticketView = new Ticket();
    this.ticketView.init?.(this.ctx(), this.acx);
    this.acx.notify();
  }

  // Closes the ticket panel; its view saves pending edits and frees its inputs first.
  dropTicket() {
    const view = this.ticketView;
    this.ticketKey = null; this.ticketView = null; this.isNew = false;
    view?.dispose?.(this.ctx());
  }

  // Re-reads the folder; skipped while a load runs or a write is pending.
  reload(cx) {
    if (this.loading || this.store.busy) return;
    this.loading = true;
    cx.spawn(async (cx) => {
      try { await this.store.load(); this.loadError = null; } catch (e) { this.loadError = `Couldn't read ${this.store.dir}: ${e.message ?? e}`; }
      this.loading = false;
      if (this.ticketKey && !findTicket(this.store.data, this.ticketKey)) this.dropTicket();
      cx.notify();
    });
  }

  ctx() {
    return {
      t: theme(), data: this.store.data, today: today(), tab: this.tab,
      ticketKey: this.ticketKey, isNew: this.isNew, retroSprint: this.retroSprint, justCompleted: this.justCompleted,
      actions: this.actions,
    };
  }

  key(e, cx) {
    if (e.key !== "escape" || !this.ticketKey) return;
    cx.stop_propagation();
    this.actions.closeTicket();
  }

  render(cx) {
    const t = theme(), w = window(), lights = w?.platform === "macos" && !w?.fullscreen;
    const ctx = this.ctx(), d = this.store.data;
    const status = this.store.busy ? "Saving..." : this.loading && !d.loaded ? "Loading..." : "";
    const errors = [this.loadError, d.writeError, ...d.errors.map((e) => `Skipped ${e}`)].filter(Boolean);

    const tab = ([id, label]) => div().id(`personal-tab-${id}`).h(28).px(10).flex().items_center().rounded(6).cursor_pointer().text_size(13)
      .bg(this.tab === id ? t.selected : t.background).text_color(this.tab === id ? t.foreground : t.muted)
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click(() => this.actions.setTab(id))
      .child(label);

    const header = h_flex().h(46).flex_none().pl(lights ? 30 : 16).pr(12).gap(10).items_center().border_b(1).border_color(t.border)
      .child(svg("mods/rail/personal.svg").size(15).text_color(t.accent))
      .child(div().font_semibold().text_color(t.foreground).child("Personal"))
      .child(h_flex().ml(12).gap(2).children(TABS.map(tab)))
      .child(div().flex_1())
      .child(div().text_size(11).text_color(t.muted).child(status))
      .child(button(t, "personal-new", "+ New ticket", () => this.actions.newTicket(), { primary: true }));

    const view = this.views[this.tab];
    const body = h_flex().flex_1().min_h(0).w_full()
      .child(div().id("personal-view").flex_1().min_w(0).h_full().relative()
        .child(d.loaded || this.loadError ? view.render(ctx, cx) : div().size_full().flex().items_center().justify_center().text_color(t.muted).child("Loading...")))
      .when(Boolean(this.ticketView), (el) => el.child(v_flex().id("personal-ticket").w(440).flex_none().h_full().min_h(0)
        .border_l(1).border_color(t.border).bg(t.background)
        .child(this.ticketView.render(ctx, cx))));

    return v_flex().id("personal").track_focus(this.h).on_key_down((e, cx) => this.key(e, cx))
      .size_full().bg(t.background).text_color(t.foreground).text_size(13)
      .child(header)
      .when(errors.length > 0, (el) => el.child(v_flex().flex_none().px(16).py(4).gap(2).border_b(1).border_color(t.border)
        .children(errors.slice(0, 4).map((e) => errorLine(t, e)))))
      .child(body);
  }
}
