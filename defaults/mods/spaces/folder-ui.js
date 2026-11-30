// The spaces mod opened as an overlay with props { folders: ... }: a folder's menu,
// naming a folder, or picking a space's folder. Changes go straight to shared state.
//   { menu: <folder id> }
//   { name: { parent, machine } }      a new folder (parent null: at the top)
//   { name: { rename: <folder id> } }
//   { pick: <space id> }

import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { closeOverlay, openOverlay, props, shared, setShared, spaces, theme } from "herdr";
import * as F from "./folders.js";

const data = () => F.load(shared(F.KEY));
const save = (d) => setShared(F.KEY, d);
const icon = (name) => `mods/workspace-chrome/${name}.svg`;

export function openFolderUI(folders, height = 260) {
  openOverlay({ mod: "spaces", kind: folders.name ? "dialog" : "popup", width: folders.name ? 380 : 220, height, props: { folders } });
}

export class FolderUI {
  constructor(p, cx) {
    this.p = p;
    this.at = 0;
    this.handle = cx.focus_handle();
    this.handle.focus();
    if (p.name) {
      const f = p.name.rename && data().folders.find((x) => x.id === p.name.rename);
      this.text = f?.name ?? "";
      this.input = InputState.new({ value: this.text });
      if (this.text) this.input.set_selected_range({ start: 0, end: this.text.length });
      this.input.on("change", (_e, cx) => { this.text = this.input.value(); cx.notify(); });
      this.input.on("submit", () => this.submit());
      this.input.focus();
      cx.timer.after(600, () => this.input.focus());
    }
  }

  close() { closeOverlay(props()?.overlay); }

  submit() {
    const name = this.text.trim();
    this.close();
    if (!name) return;
    const n = this.p.name, d = data();
    save(n.rename ? F.rename(d, n.rename, name) : F.add(d, name, n.parent ?? null, n.machine ?? null));
  }

  // [label, icon, action]
  items() {
    const d = data();
    if (this.p.menu) {
      const f = d.folders.find((x) => x.id === this.p.menu);
      if (!f) return [];
      const sibs = d.folders.filter((x) => x.parent === f.parent && x.machine === f.machine);
      const i = sibs.indexOf(f);
      return [
        ...(F.depth(d, f.id) < F.MAX_DEPTH ? [["New folder inside", "folder-plus", () => openFolderUI({ name: { parent: f.id, machine: f.machine } })]] : []),
        ["Rename", "square-pen", () => openFolderUI({ name: { rename: f.id } })],
        ...(i > 0 ? [["Move up", "chevron-left", () => save(F.shift(d, f.id, -1))]] : []),
        ...(i < sibs.length - 1 ? [["Move down", "chevron-right", () => save(F.shift(d, f.id, 1))]] : []),
        ...(f.parent !== null ? [["Move out of folder", "folder", () => save(F.nest(d, f.id, d.folders.find((x) => x.id === f.parent)?.parent ?? null))]] : []),
        ["Delete folder", "x", () => save(F.remove(d, f.id))],
      ];
    }
    const space = spaces().find((s) => s.id === this.p.pick);
    if (!space) return [];
    const machine = space.machine ?? null, current = d.of[space.id] ?? null;
    const label = (f) => F.chain(d, f.id).map((x) => x.name).join(" › ");
    return [
      ...d.folders.filter((f) => f.machine === machine).map((f) => [label(f), f.id === current ? "check" : "folder", () => save(F.putSpace(d, space.id, f.id))]),
      ...(current ? [["No folder", "minus", () => save(F.putSpace(d, space.id, null))]] : []),
      ["New folder…", "folder-plus", () => openFolderUI({ name: { parent: null, machine } })],
    ];
  }

  choose(i) {
    const it = this.items()[i];
    if (!it) return;
    this.close();
    it[2]();
  }

  render(cx) {
    const t = theme();
    if (this.p.name) return this.renderName(t);
    const list = this.items();
    return v_flex().id("folder-menu").track_focus(this.handle).w_full().min_h(0).p(5).bg(t.popover).text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.at = (this.at + 1) % list.length;
        else if (e.key === "up") this.at = (this.at + list.length - 1) % list.length;
        else if (e.key === "enter") this.choose(this.at);
        else if (e.key === "escape") this.close();
        else return;
        cx.notify();
      })
      .children(list.map(([label, name], i) => h_flex().id(`fm-${i}`).h(31).px(8).gap(9).rounded(7).items_center()
        .text_color(t.foreground)
        .when(i === this.at, (el) => el.bg(t.selected))
        .hover((s) => s.bg(t.hover))
        .on_click(() => this.choose(i))
        .child(svg(icon(name)).size(14).flex_none().text_color(t.muted))
        .child(div().flex_1().min_w(0).truncate().child(label))));
  }

  renderName(t) {
    const button = (id, text, primary, action) => h_flex().id(id).h(32).px(14).items_center().rounded(8)
      .border_1().border_color(primary ? t.solid : t.input).bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : t.foreground).text_size(12.5).font_medium().cursor_pointer()
      .hover((s) => s.opacity(0.88)).on_click(action).child(text);
    return v_flex().id("folder-name").track_focus(this.handle)
      .on_key_down((e, cx) => { if (e.key === "escape") { this.close(); cx.stop_propagation(); } })
      .w_full().min_h(0).p(18).bg(t.popover).text_color(t.foreground)
      .child(h_flex().items_center().child(div().flex_1().text_size(15).font_semibold().child(this.p.name.rename ? "Rename folder" : "New folder"))
        .child(div().text_size(11).text_color(t.dim).child("Esc")))
      .child(div().pt(16).pb(7).text_size(11.5).text_color(t.dim).child("Name"))
      .child(Input.new(this.input).h(36).px(10).rounded(9).border_1().border_color(t.accent).bg(t.background).text_size(12.8).text_color(t.foreground))
      .child(h_flex().pt(20).gap(8).justify_end()
        .child(button("fn-cancel", "Cancel", false, () => this.close()))
        .child(button("fn-save", "Save", true, () => this.submit())));
  }
}
