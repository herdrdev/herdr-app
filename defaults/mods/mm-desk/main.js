import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { checking, layout, props, run, settings, spaces, theme, updates, window } from "herdr";

// The desk owns the title bar and footer. Projects, chat, tabs and usage remain their own views.
const icon = name => `mods/workspace-chrome/${name}.svg`;
const stop = (_e, cx) => cx.stop_propagation();

export default class Desk extends View {
  render() {
    const t = theme(), w = window();
    const root = layout();
    const row = h_flex().size_full().items_center().overflow_hidden().text_size(12).text_color(t.muted);
    const button = (id, path, label, click, caption = "") =>
      h_flex().id(`desk-${id}`).role("button").accessibility_label(label).tooltip(label)
        .flex_none().h_full().when(!caption, el => el.w(30)).items_center().justify_center().cursor_pointer()
        .hover(s => s.bg(id === "close" ? t.blocked : t.hover).text_color(id === "close" ? t.background : t.foreground))
        .on_mouse_down("left", stop).on_mouse_down("right", stop).on_click(click)
        .child(svg(path).size(14).when(id === "brand", el => el.text_color(t.megamind ?? t.foreground)))
        .when(Boolean(caption), el => el.px(7).gap(5).text_size(11).child(caption));
    if (props()?.part === "actions") {
      // macOS supplies its own controls on the left. Give their unused slot back to usage.
      const slot = root?.children?.find(n => n.id === "topbar")?.children?.find(n => n.id === "desk-actions");
      const px = w?.buttons ? 90 : 0;
      if (slot && slot.size?.px !== px && !checking()) run("layout.resize", { id: slot.id, px });
      return row.id("desk-actions").justify_end()
        .when(w?.buttons, el => el
          .child(button("min", "mods/tabs/win-min.svg", "Minimize", () => run("window.minimize")))
          .child(button("max", `mods/tabs/win-${w.maximized ? "restore" : "max"}.svg`, w.maximized ? "Restore" : "Maximize", () => run("window.maximize")))
          .child(button("close", "mods/tabs/win-close.svg", "Close window", () => run("window.close"))));
    }
    if (props()?.part === "footer") {
      const entry = (id, path, caption, label, click) => h_flex().id(`desk-${id}`).role("button").h(26).flex_1().min_w(0)
        .px(7).gap(7).items_center().cursor_pointer().accessibility_label(label).tooltip(label)
        .hover(s => s.bg(t.hover).text_color(t.foreground)).on_click(click)
        .child(svg(path).size(14).flex_none()).child(div().min_w(0).truncate().child(caption));
      const { app, mode } = updates();
      return v_flex().size_full().px(9).gap(2).justify_center().text_size(12).text_color(t.muted)
        .child(h_flex().gap(2)
          .child(entry("settings", icon("settings"), "Prefs", "Settings", () => run("app.settings", { section: "look" }))
            .when(Boolean(app.ready || (app.available && !(mode === "auto" && app.downloading))), el => el.child(div().size(5).bg(t.accent))))
          .child(entry("keys", "frame/settings/keyboard.svg", "Keys", "Keybindings", () => run("app.help"))))
        .child(h_flex().gap(2)
          .child(entry("machines", icon("server"), "Hosts", "Manage machines", () => run("app.settings", { section: "machines" })))
          .child(entry("add", icon("plus"), "Add", "Add machine", () => run("mod.open", { name: "machine-add" }))));
    }
    const space = spaces().find(s => s.active);
    const lights = w?.platform === "macos" && w.titlebar === "none" && !w.fullscreen;
    const sidebar = !root?.children?.find(n => n.id === "desk")?.children?.find(n => n.id === "sidebar")?.hidden;
    return row.pl(lights ? 80 / settings().zoom : 5)
      .child(button("brand", "mods/sheet-side/megamind.svg", "Search or run", () => run("app.palette")))
      .child(button("sidebar", icon("sidebar"), sidebar ? "Hide sidebar" : "Show sidebar", () => run("layout.toggle", { id: "sidebar" })))
      .child(button("search", icon("search"), "Find a space, tab or agent", () => run("mod.open", { name: "picker" })))
      .child(button("projects", icon("folder"), "Browse projects", () => run("mod.open", { name: "mm-projects" }),
        globalThis.window.viewport_size().width < 840 ? "" : "Projects"))
      .child(div().h(15).w(1).mx(9).flex_none().bg(t.border))
      .child(div().min_w(0).truncate().font_semibold().text_color(t.foreground).child(space?.name || "Megamind"))
      .when(Boolean(space?.branch), el => el.child(div().ml(8).min_w(0).truncate().child(space.branch)))
      .when(Boolean(space?.machine), el => el.child(div().ml(8).min_w(0).truncate().child(`@${space.machine}`)));
  }
}
