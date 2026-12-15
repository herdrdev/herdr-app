import { div, svg } from "gpui-kit";
import { h_flex, v_flex, Input, InputState, ScrollHandle } from "gpui-base";
import { closeOverlay, props, home } from "herdr";
import { PERSONAL } from "./mm.js";

const icon = (name) => svg(`mods/workspace-chrome/${name}.svg`).size(13).flex_none();
const label = p => p.title || p.id;
const matches = (q, p) => !q || [p.title, p.name, p.id, p.folder].some(v => String(v ?? "").toLowerCase().includes(q));
const close = () => closeOverlay(props().overlay);

// A folder browser over the existing catalog, not a scan of the user's disk.
// Only navigation and selection belong here. Linking and New space stay in Projects.
export class Directory {
  constructor(cx) {
    this.base = home();
    this.at = 0;
    this.focus = cx.focus_handle();
    this.scroll = ScrollHandle.new();
    this.input = InputState.new({ placeholder: "Filter by name or path" });
    this.input.on("change", (_e, cx) => { this.activate = null; this.select(0); cx.notify(); });
    this.input.on("submit", () => this.activate?.());
    this.input.focus();
  }

  select(index) {
    this.at = index;
    this.scroll.scroll_to_item(index);
  }

  clear() {
    this.input.set_value("");
    this.activate = null;
    this.select(0);
  }

  row(t, source, { p, space, working, blocked, status }, index) {
    const note = blocked ? "Needs you" : working ? `${working} working` : space?.branch || (space ? "Open" : "");
    const base = this.base;
    const path = base && p.folder.startsWith(base + "/") ? "~" + p.folder.slice(base.length) : p.folder;
    return h_flex().id("p-" + p.id).role("button").accessibility_label(label(p)).tooltip(p.folder)
      .h(30).flex_none().px(10).gap(8).items_center().cursor_pointer()
      .when(this.at === index, el => el.bg(t.selected)).when(this.at !== index, el => el.hover(s => s.bg(t.hover)))
      .on_click(() => source.open(p))
      .child(icon("folder").text_color(t.megamind ?? t.accent))
      .child(div().flex_1().min_w(0).truncate().text_color(t.foreground).child(label(p)))
      .child(div().flex_1().min_w(0).truncate().text_color(t.muted).text_size(11).child(path))
      .child(h_flex().w(94).flex_none().gap(5).items_center().justify_end().text_size(11).text_color(t.muted)
        .when(Boolean(status), el => el.child(div().size(6).flex_none().rounded_full().bg(t[status] ?? t.idle)))
        .child(div().min_w(0).truncate().child(note)));
  }

  render(t, source, { views, off, unlinked, list, accounts, waiting }) {
    const slug = source.company ?? PERSONAL.slug;
    const current = source.teams.find(c => c.slug === slug) ?? PERSONAL;
    const query = this.input.value().trim();
    const q = (query.startsWith("~/") ? this.base + query.slice(1) : query).toLowerCase();
    const rows = (views[slug] ?? []).filter(({ p }) => matches(q, p)).sort((a, b) => label(a.p).localeCompare(label(b.p)));
    const missing = off.filter(p => matches(q, p));
    const loose = slug === PERSONAL.slug ? unlinked.filter(sp => matches(q, sp)) : [];
    this.at = Math.max(0, Math.min(this.at, rows.length - 1));
    this.activate = () => { const row = rows[this.at]; if (row) source.open(row.p); };
    const heading = title => div().h(26).flex_none().px(10).flex().items_center().text_size(11).text_color(t.dim).child(title);
    const location = c => {
      const personal = c.slug === PERSONAL.slug;
      const count = personal ? source.personal.length : source.projects[c.slug]?.length ?? 0;
      const active = c.slug === slug;
      const blocked = views[c.slug]?.some(r => r.blocked);
      return h_flex().id("c-" + c.slug).h(30).flex_none().px(9).gap(7).items_center().cursor_pointer().role("button").accessibility_label(c.name)
        .text_color(active ? t.foreground : t.muted).when(active, el => el.bg(t.selected)).hover(s => s.bg(t.hover))
        .on_click((_e, cx) => { this.clear(); source.select(c.slug, cx); this.input.focus(); cx.notify(); })
        .child(icon(personal ? "monitor" : "layers"))
        .child(div().flex_1().min_w(0).truncate().child(c.name))
        .child(div().text_size(11).text_color(blocked || c.tone === "blocked" ? t.blocked : t.muted)
          .child(!personal && !c.usable ? c.tone === "blocked" ? "!" : "…" : blocked ? "!" : String(count)));
    };
    const empty = !rows.length && !missing.length && !loose.length && !waiting;
    return v_flex().id("project-directory").size_full().min_h(0).bg(t.popover).text_color(t.foreground).text_size(12)
      .track_focus(this.focus).on_key_down((e, cx) => {
        if (e.key === "escape") return close();
        if (!rows.length || !["down", "up"].includes(e.key)) return;
        this.select((this.at + (e.key === "down" ? 1 : -1) + rows.length) % rows.length);
        cx.stop_propagation(); cx.notify();
      })
      .child(h_flex().h(42).flex_none().px(12).gap(8).items_center().border_b(1).border_color(t.border)
        .child(icon("folder").text_color(t.megamind ?? t.accent)).child("Projects")
        .child(icon("chevron-right").text_color(t.dim))
        .child(div().flex_1().min_w(0).truncate().child(current.name))
        .child(h_flex().id("project-search").h(26).w(228).px(8).gap(6).items_center().bg(t.background).border_1().border_color(t.input)
          .child(icon("search").text_color(t.muted)).child(Input.new(this.input).min_w(0).flex_1().h_full().text_size(11.5)))
        .child(accounts)
        .child(div().id("directory-close").role("button").accessibility_label("Close Projects").tooltip("Close · Esc")
          .p(5).cursor_pointer().hover(s => s.bg(t.hover)).on_click(close).child(icon("x"))))
      .child(h_flex().flex_1().min_h(0)
        .child(v_flex().id("locations").h_full().w(166).flex_none().min_h(0).bg(t.chrome).p(6).border_r(1).border_color(t.border).overflow_y_scrollbar()
          .child(heading("On this computer")).child(location(PERSONAL))
          .when(source.teams.length > 0, el => el.child(heading("Companies")).children(source.teams.map(location))))
        .child(v_flex().flex_1().min_w(0).min_h(0).h_full()
          .child(h_flex().h(28).flex_none().px(10).gap(8).items_center().text_color(t.muted).text_size(11).border_b(1).border_color(t.border)
            .child(div().w(13)).child(div().flex_1().child("Name")).child(div().flex_1().child("Folder")).child(div().w(94).text_right().child("Activity")))
          .child(list(v_flex().id("directory-list").flex_1().min_h(0).overflow_y_scrollbar().track_scroll(this.scroll).pb(6)
            .when(source.problem, el => el.child(source.callout(t)))
            .when(empty, el => el.child(heading(q ? "No matching projects" : source.loading ? "Loading…" : "No projects here yet"))), rows, missing, loose))))
      .child(h_flex().h(28).flex_none().px(12).items_center().border_t(1).border_color(t.border).text_size(11).text_color(t.muted)
        .child(div().flex_1().child(`${rows.length} linked${missing.length ? ` · ${missing.length} not linked` : ""}`))
        .child("↑ ↓  Select     Enter  New space     Esc  Close"));
  }
}
