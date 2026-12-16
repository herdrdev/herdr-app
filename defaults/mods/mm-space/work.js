// Member-only. Read on demand; never put goals, tasks or a response in shared
// state, localStorage, the desktop log, or another space's conversation.
import { div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { checking, closeOverlay, props, shared } from "herdr";
import { connect } from "./api.js";

const esc = encodeURIComponent;
const feature = "space_sessions_v1";
// The hub supplies plain data, never actions, markup or links.
const text = (s, length) => typeof s === "string" ? [...s].slice(0, length).join("").replace(/[\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/g, " ").trim() : "";
function activity(a) {
  const tasks = Array.isArray(a.tasks) ? a.tasks.slice(0, 10) : [];
  return {
    name: [text(a.owner_name, 80), text(a.label, 100) || text(a.harness, 30)].filter(Boolean).join(" · "),
    goal: text(a.goal, 280),
    tasks: tasks.filter(task => ["working", "blocked"].includes(task?.state) && text(task.title, 120))
      .map(task => ({ title: text(task.title, 120), blocked: task.state === "blocked" })),
  };
}

export class SpaceWork {
  constructor(target, cx) {
    this.target = target;
    if (checking()) return;
    cx.timer.after(0, cx => this.refresh(cx));
    cx.timer.every(10000, cx => this.refresh(cx));
  }

  current() {
    const t = this.target, team = shared("mm.teamSpaces"), cat = shared("mm.catalog");
    if (this.closed || !t.account || team?.account !== t.account || cat?.account !== t.account ||
        team.session !== t.session || shared("mm.sessionChanged") !== t.session ||
        !cat.companies?.some(c => c.slug === t.slug && c.role !== "guest" && c.user === t.user && c.features?.includes(feature))) return null;
    return team.rows.find(s => s.work && s.joined && s.slug === t.slug && s.user === t.user && s.id === t.id && s.project === t.project);
  }

  close() { this.closed = true; this.sessions = null; }

  refresh(cx) {
    if (!this.current()) { this.close(); return; }
    if (this.loading || checking()) return;
    this.loading = true;
    cx.spawn(async cx => {
      const t = this.target;
      try {
        const api = await connect(shared("mm.catalog")?.email, t.account);
        if (!this.current() || !api.features.includes(feature)) throw Error();
        const space = await api(`/v1/companies/${esc(t.slug)}/spaces/${esc(t.id)}`);
        const status = await api.verify();
        if (!this.current() || !status.features?.includes(feature) || space?.id !== t.id ||
            (space.company && space.company !== t.slug) || space.project_id !== t.project || space.visibility !== "shared" ||
            !space.members?.some(m => m.id === t.user && m.role !== "guest") || !Array.isArray(space.sessions)) throw Error();
        this.sessions = space.sessions.map(activity);
        this.failed = false;
      } catch {
        this.sessions = null;
        this.failed = true;
      } finally { this.loading = false; if (!this.closed) cx.notify(); }
    });
  }

  render(t) {
    const s = this.current();
    if (!s) this.close();
    const note = !s ? "Space no longer available." : this.failed ? "Could not verify activity. Retrying…"
      : !this.sessions ? "Checking activity…" : !this.sessions.length ? "No active agents linked to this space." : "";
    return v_flex().id("space-work").size_full().bg(t.popover).text_color(t.foreground).p(18).gap(12).text_size(13)
      .child(h_flex().items_center().gap(10)
        .child(div().flex_1().min_w(0).truncate().text_size(16).font_semibold().child(s?.name || "Space activity"))
        .child(div().id("work-close").cursor_pointer().text_color(t.muted).on_click(() => { this.close(); closeOverlay(props().overlay); }).child("Close")))
      .when(!!s, el => el.child(div().text_size(12).text_color(t.muted).truncate().child(`${s.slug} / ${s.project} · ${s.branch}`)))
      .when(!!note, el => el.child(div().text_color(t.muted).child(note)))
      .child(v_flex().id("work-list").flex_1().min_h(0).overflow_y_scrollbar().gap(12)
        .children((this.sessions ?? []).map(a => v_flex().flex_none().gap(6).pt(10).border_t(1).border_color(t.border)
          .child(div().font_semibold().truncate().child(a.name))
          .child(div().text_color(a.goal ? t.foreground : t.muted).child(a.goal || "No shared goal."))
          .child(div().text_color(t.muted).text_size(11.5).child(`Open tasks · ${a.tasks.length}`))
          .children(a.tasks.map(task => h_flex().gap(8)
            .child(div().w(56).flex_none().text_size(12).text_color(task.blocked ? t.blocked : t.muted).child(task.blocked ? "Blocked" : "Working"))
            .child(div().flex_1().min_w(0).child(task.title)))))));
  }
}
