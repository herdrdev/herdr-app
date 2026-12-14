// Windows: which shell a new tab, space or split starts, and whether as
// administrator (🛡, or Ctrl+click: Windows sudo, inline). Opened as a popup
// with props { to: "tab" | "space" | "right" | "down", space?, pane? }.
// ↑/↓ move, Enter opens, Ctrl+Enter as administrator, Esc closes.

import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { theme, shells, run, closeOverlay, props } from "herdr";

const HEADINGS = { tab: "New tab", space: "New space", right: "Split right", down: "Split down" };

// The command that opens it, with the shell (and administrator) asked for.
export function command(p, shell, admin) {
  const extra = { shell, ...(admin ? { admin: true } : {}) };
  switch (p?.to) {
    // This computer's: shells are only picked there.
    case "space": return ["space.new", { machine: "", ...extra }];
    case "right":
    case "down": return ["pane.split", { direction: p.to, ...(p.pane ? { pane: p.pane } : {}), ...extra }];
    default: return ["tab.new", { ...(p?.space ? { space: p.space } : {}), ...extra }];
  }
}

export default class ShellPicker extends View {
  init(_props, cx) {
    this.at = 0;
    this.handle = cx.focus_handle();
    this.handle.focus();
  }

  open(id, admin) {
    const p = props();
    closeOverlay(p?.overlay);
    const [name, args] = command(p, id, admin);
    run(name, args);
  }

  render() {
    const t = theme();
    const { list, admin } = shells();
    // No sudo on this Windows: nothing to offer, so no shield at all.
    const shield = admin.ok || Boolean(admin.reason);
    const note = admin.ok ? "Admin terminals: other programs running as you can type into them." : admin.reason;
    return v_flex().id("shell-picker").track_focus(this.handle).w_full().min_h(0).p(5).bg(t.popover).text_size(12.8)
      .on_key_down((e, cx) => {
        if (e.key === "down") this.at = (this.at + 1) % Math.max(1, list.length);
        else if (e.key === "up") this.at = (this.at + list.length - 1) % Math.max(1, list.length);
        else if (e.key === "enter" && list[this.at]) this.open(list[this.at].id, admin.ok && e.modifiers.control);
        else if (/^[1-9]$/.test(e.key) && list[Number(e.key) - 1]) this.open(list[Number(e.key) - 1].id, false);
        else if (e.key === "escape") closeOverlay(props()?.overlay);
        else return;
        cx.notify();
      })
      .child(div().px(9).pt(4).pb(4).text_size(11).text_color(t.dim).child(HEADINGS[props()?.to] ?? HEADINGS.tab))
      .children(list.map((s, i) =>
        h_flex().id(`shell-${s.id}`).h(31).pl(9).pr(4).gap(10).rounded(7).items_center().flex_none()
          .text_color(t.foreground).when(i === this.at, el => el.bg(t.selected)).hover(st => st.bg(t.hover))
          .on_click((e) => this.open(s.id, admin.ok && Boolean(e?.modifiers?.control)))
          .child(svg("icons/shell.svg").size(14).text_color(t.muted))
          .child(div().flex_1().child(s.name))
          .child(div().text_size(11).text_color(t.dim).child(s.default ? "default" : i < 9 ? String(i + 1) : ""))
          .when(shield, el => el.child(
            h_flex().id(`shell-${s.id}-admin`).size(23).flex_none().items_center().justify_center().rounded(5)
              .tooltip(admin.ok ? `${s.name} as administrator` : admin.reason)
              .when(admin.ok, b => b.hover(st => st.bg(t.selected)))
              .on_click((_e, cx) => { cx.stop_propagation(); if (admin.ok) this.open(s.id, true); })
              .child(svg("mods/shell-picker/shield.svg").size(13).text_color(admin.ok ? t.foreground : t.dim))))))
      .when(Boolean(note), el => el
        .child(div().h(1).mx(4).my(5).bg(t.border))
        .child(div().px(9).pb(4).text_size(11).text_color(t.dim).child(note)));
  }
}
