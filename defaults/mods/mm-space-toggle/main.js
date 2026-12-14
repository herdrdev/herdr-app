import { View, div, svg } from "gpui-kit";
import { run, theme, layout } from "herdr";

// The right panel's toggle, at the end of the tab bar (like the left sidebar's).
function hidden(node) {
  if (!node || typeof node !== "object") return null;
  if (node.id === "space-side") return Boolean(node.hidden);
  for (const c of node.children ?? []) { const h = hidden(c); if (h !== null) return h; }
  return null;
}

export default class MegamindSpaceToggle extends View {
  render() {
    const t = theme();
    if (hidden(layout()) !== true) return div().size_full();
    return div().size_full().flex().items_center().justify_center()
      .child(div().id("mm-space-show").role("button").accessibility_label("Open Megamind chat").tooltip("Open Megamind chat").p(6).rounded(5).cursor_pointer().hover((s) => s.bg(t.hover))
        .on_click(() => run("layout.show", { id: "space-side" }))
        .child(svg("mods/workspace-chrome/panel-right.svg").size(15).text_color(t.muted)));
  }
}
