// Buckets in the agents sidebar: groups someone makes ("Needs my thinking") and drags
// agents into. Only how the list is drawn, kept in shared state ("agents.buckets"),
// never in the layout document. An agent is in at most one bucket and may carry a note.
//   { buckets: [{ id, name }], of: { <agent address>: <bucket id> }, notes: { <agent address>: text } }
// Array order is display order.
//
// The agents mod opened as an overlay with props { buckets: ... }:
//   { menu: <bucket id> }                            a bucket's menu
//   { name: { rename?: <bucket id>, put?: <agent address> } }   a new bucket (put: that agent goes in) or a rename
//   { pick: <agent address> }                        an agent's menu: its bucket and note
//   { note: <agent address> }                        an agent's note

import { div, svg } from "gpui-kit";
import { v_flex, h_flex, InputState, Input } from "gpui-base";
import { closeOverlay, openOverlay, props, shared, setShared, theme } from "herdr";

export const KEY = "agents.buckets";

const text = (v) => typeof v === "string";

export function load(value) {
  const buckets = Array.isArray(value?.buckets)
    ? value.buckets.filter((b) => b && text(b.id) && text(b.name)).map((b) => ({ id: b.id, name: b.name }))
    : [];
  const ids = new Set(buckets.map((b) => b.id));
  const of = {};
  const notes = {};
  for (const [address, bucket] of Object.entries(value?.of ?? {})) if (ids.has(bucket)) of[address] = bucket;
  for (const [address, note] of Object.entries(value?.notes ?? {})) if (of[address] && text(note) && note) notes[address] = note;
  return { buckets, of, notes };
}

const fresh = () => `b${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

// Into a bucket, or out of it (null), its note with it.
export function place(d, address, bucket) {
  const of = { ...d.of };
  const notes = { ...d.notes };
  if (bucket && d.buckets.some((b) => b.id === bucket)) of[address] = bucket;
  else {
    delete of[address];
    delete notes[address];
  }
  return { ...d, of, notes };
}

export function add(d, name, put) {
  const b = { id: fresh(), name };
  const next = { ...d, buckets: [...d.buckets, b] };
  return put ? place(next, put, b.id) : next;
}

export const rename = (d, id, name) => ({ ...d, buckets: d.buckets.map((b) => (b.id === id ? { ...b, name } : b)) });

// Its agents go back to their sections; nothing closes.
export function remove(d, id) {
  const of = {};
  const notes = {};
  for (const [address, bucket] of Object.entries(d.of)) {
    if (bucket === id) continue;
    of[address] = bucket;
    if (d.notes[address]) notes[address] = d.notes[address];
  }
  return { buckets: d.buckets.filter((b) => b.id !== id), of, notes };
}

// Up (-1) or down (+1).
export function shift(d, id, by) {
  const i = d.buckets.findIndex((b) => b.id === id);
  const j = i + by;
  if (i < 0 || j < 0 || j >= d.buckets.length) return d;
  const buckets = [...d.buckets];
  [buckets[i], buckets[j]] = [buckets[j], buckets[i]];
  return { ...d, buckets };
}

// Empty text clears it. Only an agent in a bucket has one.
export function note(d, address, value) {
  if (!d.of[address]) return d;
  const notes = { ...d.notes };
  if (value) notes[address] = value;
  else delete notes[address];
  return { ...d, notes };
}

// Forgets agents that ended (`known(address)` says which are still there or can't be judged yet).
export function prune(d, known) {
  let next = d;
  for (const address of Object.keys(d.of)) if (!known(address)) next = place(next, address, null);
  return next;
}

const data = () => load(shared(KEY));
const save = (d) => setShared(KEY, d);
const icon = (name) => `mods/workspace-chrome/${name}.svg`;

export function openBucketUI(spec) {
  const dialog = Boolean(spec.name || spec.note);
  const items = spec.menu ? 4 : data().buckets.length + 3;
  openOverlay({
    mod: "agents",
    kind: dialog ? "dialog" : "popup",
    width: dialog ? 380 : 220,
    height: dialog ? 260 : Math.min(340, 10 + 31 * items),
    props: { buckets: spec },
  });
}

export class BucketUI {
  constructor(p, cx) {
    this.p = p;
    this.at = 0;
    this.handle = cx.focus_handle();
    this.handle.focus();
    if (p.name || p.note) {
      const d = data();
      this.text = p.note ? (d.notes[p.note] ?? "") : (p.name.rename && d.buckets.find((b) => b.id === p.name.rename)?.name) || "";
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
    const value = this.text.trim();
    this.close();
    const d = data();
    if (this.p.note) return save(note(d, this.p.note, value));
    if (!value) return;
    const n = this.p.name;
    save(n.rename ? rename(d, n.rename, value) : add(d, value, n.put ?? null));
  }

  // [label, icon, action]
  items() {
    const d = data();
    if (this.p.menu) {
      const i = d.buckets.findIndex((b) => b.id === this.p.menu);
      if (i < 0) return [];
      const id = this.p.menu;
      return [
        ["Rename", "square-pen", () => openBucketUI({ name: { rename: id } })],
        ...(i > 0 ? [["Move up", "chevron-left", () => save(shift(d, id, -1))]] : []),
        ...(i < d.buckets.length - 1 ? [["Move down", "chevron-right", () => save(shift(d, id, 1))]] : []),
        ["Delete bucket", "x", () => save(remove(d, id))],
      ];
    }
    const address = this.p.pick;
    const current = d.of[address] ?? null;
    return [
      ...d.buckets.map((b) => [b.name, b.id === current ? "check" : "folder", () => save(place(d, address, b.id))]),
      ...(current ? [
        [d.notes[address] ? "Edit note…" : "Add note…", "square-pen", () => openBucketUI({ note: address })],
        ["Out of bucket", "minus", () => save(place(d, address, null))],
      ] : []),
      ["New bucket…", "plus", () => openBucketUI({ name: { put: address } })],
    ];
  }

  choose(i) {
    const it = this.items()[i];
    if (!it) return;
    this.close();
    it[2]();
  }

  render(_cx) {
    const t = theme();
    if (this.p.name || this.p.note) return this.renderText(t);
    const list = this.items();
    return v_flex().id("bucket-menu").track_focus(this.handle).w_full().min_h(0).p(5).bg(t.popover).text_size(12.8)
      .on_key_down((e, cx) => {
        if (!list.length) {
          if (e.key === "escape") this.close();
          return;
        }
        if (e.key === "down") this.at = (this.at + 1) % list.length;
        else if (e.key === "up") this.at = (this.at + list.length - 1) % list.length;
        else if (e.key === "enter") this.choose(this.at);
        else if (e.key === "escape") this.close();
        else return;
        cx.notify();
      })
      .children(list.map(([label, name], i) => h_flex().id(`bm-${i}`).h(31).px(8).gap(9).rounded(7).items_center()
        .text_color(t.foreground)
        .when(i === this.at, (el) => el.bg(t.selected))
        .hover((s) => s.bg(t.hover))
        .on_click(() => this.choose(i))
        .child(svg(icon(name)).size(14).flex_none().text_color(t.muted))
        .child(div().flex_1().min_w(0).truncate().child(label))));
  }

  // Naming a bucket, or an agent's note.
  renderText(t) {
    const title = this.p.note ? "Note" : this.p.name.rename ? "Rename bucket" : "New bucket";
    const field = this.p.note ? "What to keep in mind for this agent (empty clears it)" : "Name";
    const button = (id, label, primary, action) => h_flex().id(id).h(32).px(14).items_center().rounded(8)
      .border_1().border_color(primary ? t.solid : t.input).bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : t.foreground).text_size(12.5).font_medium().cursor_pointer()
      .hover((s) => s.opacity(0.88)).on_click(action).child(label);
    return v_flex().id("bucket-text").track_focus(this.handle)
      .on_key_down((e, cx) => { if (e.key === "escape") { this.close(); cx.stop_propagation(); } })
      .w_full().min_h(0).p(18).bg(t.popover).text_color(t.foreground)
      .child(h_flex().items_center().child(div().flex_1().text_size(15).font_semibold().child(title))
        .child(div().text_size(11).text_color(t.dim).child("Esc")))
      .child(div().pt(16).pb(7).text_size(11.5).text_color(t.dim).child(field))
      .child(Input.new(this.input).h(36).px(10).rounded(9).border_1().border_color(t.accent).bg(t.background).text_size(12.8).text_color(t.foreground))
      .child(h_flex().pt(20).gap(8).justify_end()
        .child(button("bt-cancel", "Cancel", false, () => this.close()))
        .child(button("bt-save", "Save", true, () => this.submit())));
  }
}
