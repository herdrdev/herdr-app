// bond-pane: the header of each pane in the bond layout, like bond-app's own: the
// program's icon, the terminal's name before the agent's (e.g. «kevin · agy», «gru · pi»), the folder,
// the agent's status, and buttons to split, zoom and close on hover. Props from the app:
// { pane, terminal }. Click: focus the pane.
//
// One difference (plan bond-app-pestanas-paneles, E4): in bond-app, closing a pane ends its
// terminal. For an agent of a run (a terminal on another machine) the last button hides it
// instead: terminal.park, it keeps running, and the Agents panel brings it back with
// «Sincronizar Terminal». Shells and local terminals close as usual.

import { View, div, svg, image } from "gpui-kit";
import { h_flex } from "gpui-base";
import { panes, terminals, props, run, theme, home, shared, setShared, t as tr } from "herdr";
import { isRunAgent, paneTitle } from "./model.js";

const ICONS = "mods/bond-pane";
// Shared with bond-agents (model.js HIDDEN_KEY) and bond-tabs.
const HIDDEN_KEY = "bond.agents.hidden";

function icon(p, size, color) {
  if (!p?.icon) return null;
  return p.tint ? svg(p.icon).size(size).flex_none().text_color(color) : image(p.icon).w(size).h(size).flex_none();
}

function folder(cwd) {
  if (!cwd) return "";
  const h = home();
  return cwd === h ? "~" : cwd.startsWith(h + "/") ? "~" + cwd.slice(h.length) : cwd;
}

function hide(addr) {
  const cur = shared(HIDDEN_KEY);
  const set = new Set(Array.isArray(cur) ? cur : []);
  set.add(addr);
  setShared(HIDDEN_KEY, [...set].sort());
  run("terminal.park", { terminal: addr });
}

export default class BondPane extends View {
  init() {
    this.hovered = false;
  }

  me() {
    return (panes() ?? []).find((p) => p.pane === props()?.pane);
  }

  button(t, id, iconName, title, action) {
    return div()
      .id(id)
      .p(3)
      .rounded(4)
      .text_color(t.dim)
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .tooltip(title)
      .on_click((_e, cx) => {
        cx.stop_propagation();
        action();
      })
      .child(svg(`${ICONS}/${iconName}.svg`).size(14));
  }

  render() {
    const t = theme();
    const p = this.me();
    if (!p) return div();
    const term = p.terminal ? (terminals() ?? []).find((x) => x.address === p.terminal) : null;
    const base = ((p.program?.agent || p.program?.shell) && p.program.name) || p.title || p.program?.name || "shell";
    const name = paneTitle(base, term?.name);
    const pic = icon(p.program, 14, t.dim);
    const st = p.status;
    const pane = p.pane;
    const runAgent = isRunAgent(p.terminal, p.program);
    return h_flex()
      .id(`pane-head-${pane}`)
      .size_full()
      .px(10)
      .gap(8)
      .items_center()
      .bg(t.background)
      .border_b(1)
      .border_color(t.border)
      .text_size(12)
      .on_hover((hovered, cx) => {
        this.hovered = hovered;
        cx.notify();
      })
      .on_click(() => run("pane.focus", { pane }))
      .when(Boolean(pic), (el) => el.child(pic))
      .child(div().flex_none().truncate().max_w(300).font_medium().text_color(t.foreground).child(name))
      .child(div().flex_1().truncate().text_color(t.dim).child(folder(p.cwd)))
      .when(st === "working", (el) => el.child(svg("mods/workspace-chrome/spinner.svg").size(12).flex_none().text_color(t.working).spin(900)))
      .when(st === "blocked", (el) => el.child(div().flex_none().px(6).h(18).flex().items_center().rounded(5).bg(t.blocked + "26").text_size(10.5).font_semibold().text_color(t.blocked).child(tr("bond-pane.status.blocked"))))
      .when(st === "done", (el) => el.child(div().size(7).flex_none().rounded(4).bg(t.done)))
      .when(this.hovered, (el) => el
        .child(this.button(t, `bp-r-${pane}`, "split-right", tr("bond-pane.split.right"), () => run("pane.split", { direction: "right", pane })))
        .child(this.button(t, `bp-d-${pane}`, "split-down", tr("bond-pane.split.down"), () => run("pane.split", { direction: "down", pane })))
        .child(this.button(t, `bp-z-${pane}`, p.zoomed ? "unzoom" : "zoom", p.zoomed ? tr("bond-pane.zoom.restore") : tr("bond-pane.zoom.in"), () => run("pane.zoom", { pane })))
        .child(runAgent
          ? this.button(t, `bp-h-${pane}`, "hide", tr("bond-pane.hide"), () => hide(p.terminal))
          : this.button(t, `bp-x-${pane}`, "close", tr("bond-pane.close"), () => run("pane.close", { pane }))));
  }
}
