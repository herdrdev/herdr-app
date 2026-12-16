// Asks before something destructive, e.g. "Close space?". Opened as a
// dialog with props { title, detail, command: { name, args } }.
// Enter confirms (runs the command), Esc cancels.

import { View, div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { run, props, closeOverlay, theme, shared, setShared } from "herdr";

// Megamind (FORK.md): closing a space I shared on a company hub asks whether it stays there.
// Deleting is queued for mm-projects, the mod that talks to the local mm.
function sharedSpace(command) {
  if (command?.name !== "space.close" || !command.args?.id) return null;
  const team = shared("mm.teamSpaces"), cat = shared("mm.catalog");
  if (!team?.account || team.account !== cat?.account || team.session !== shared("mm.sessionChanged")) return null;
  const s = team.rows?.find(r => r.mine && r.localIds?.includes(command.args.id));
  return s && { account: team.account, slug: s.slug, id: s.id, project: s.project, name: s.name,
    company: cat.companies?.find(c => c.slug === s.slug)?.name || s.slug };
}

export default class Confirm extends View {
  init(_props, cx) {
    this.handle = cx.focus_handle();
    this.handle.focus();
  }

  yes(removal) {
    const p = props();
    closeOverlay(p.overlay);
    if (removal) {
      const same = r => r.account === removal.account && r.slug === removal.slug && r.id === removal.id;
      setShared("mm.spaceRemovals", [...(shared("mm.spaceRemovals") ?? []).filter(r => !same(r)), { account: removal.account, slug: removal.slug, id: removal.id, project: removal.project, name: removal.name, at: Date.now() }]);
    }
    run(p.command.name, p.command.args ?? {});
  }

  render(cx) {
    const t = theme();
    const p = props() ?? {};
    const hub = sharedSpace(p.command);
    const button = (id, label, bg, fg, onClick) =>
      h_flex().id(id).h(32).px(14).items_center().rounded(8).border_1().border_color(id === "no" ? t.input : bg).bg(bg).text_color(fg).cursor_pointer().hover((s) => s.opacity(0.88)).on_click(onClick).child(label);
    return v_flex()
      .id("confirm")
      .track_focus(this.handle)
      .on_key_down((e, cx) => {
        if (e.key === "enter") this.yes();
        else if (e.key === "escape") closeOverlay(props().overlay);
        else return;
        cx.stop_propagation();
      })
      .size_full()
      .min_h(0)
      .p(18)
      .gap(12)
      .rounded(8)
      .bg(t.popover)
      .text_size(13)
      .child(h_flex().items_center().child(div().flex_1().text_size(15).font_semibold().text_color(t.foreground).child(p.title ?? "Are you sure?")).child(div().text_size(11).text_color(t.dim).child("Esc")))
      .child(div().flex_1().min_h(0).overflow_y_scrollbar().text_color(t.muted).child(p.detail ?? ""))
      .when(!!hub, el => el.child(div().text_color(t.muted).child(`Shared in ${hub?.company}. Keep it on the server for teammates, or delete it there too (its conversation goes with it).`)))
      .child(
        h_flex()
          .justify_end()
          .gap(8)
          .text_size(12)
          .child(button("no", "Cancel", t.raised, t.foreground, () => closeOverlay(props().overlay)))
          .when(!!hub, el => el.child(button("delete", "Delete on server", t.raised, t.blocked, () => this.yes(hub))))
          .child(button("yes", hub ? "Keep for team" : "Confirm", t.solid, t.solid_foreground, () => this.yes())),
      );
  }
}
