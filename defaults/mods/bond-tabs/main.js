// bond-tabs: console tabs bar for the bond layout.
// Replaces herdr's stock 'tabs' mod above the console ('main' pane).
//
// Key differences from herdr's stock tabs:
// 1. Never draws window buttons (minimize, maximize, close): window buttons belong
//    only to bond-titlebar.
// 2. Does not allow closing run terminal tabs (tab.close ends their terminals: it would kill
//    the agent). In a run's space the × hides instead: terminal.park, the agent keeps running,
//    and the Agents panel brings it back with «Sincronizar Terminal» (plan
//    bond-app-pestanas-paneles, E4).
// 3. Right-hand button toggles/collapses the console view ('main' block) using
//    layout.hide / layout.show, without ever killing the run terminal or pane.
// 4. Clicking a tab while the console is collapsed restores it automatically.

import { View, div, svg, image } from "gpui-kit";
import { h_flex, ScrollHandle } from "gpui-base";
import { spaces, panes, terminals, run, openOverlay, theme, layout, shared, setShared, t as tr } from "herdr";
import { UI } from "./brand.js";

const ICONS = "mods/bond-tabs";
// Shared with bond-agents (model.js HIDDEN_KEY): addresses hidden until «Sincronizar».
const HIDDEN_KEY = "bond.agents.hidden";

/** Hide a run tab's terminals: park them (they keep running) and remember them as hidden. */
function hideTab(tabId) {
  const addrs = (panes() ?? []).filter((p) => p.tab === tabId && p.terminal && p.terminal.includes("/")).map((p) => p.terminal);
  if (!addrs.length) return;
  const cur = shared(HIDDEN_KEY);
  const set = new Set(Array.isArray(cur) ? cur : []);
  for (const a of addrs) set.add(a);
  setShared(HIDDEN_KEY, [...set].sort());
  for (const a of addrs) {
    try {
      run("terminal.park", { terminal: a });
    } catch {}
  }
}

function findNode(node, id) {
  if (!node || typeof node !== "object") return null;
  if (node.id === id) return node;
  for (const child of node.children ?? []) {
    const found = findNode(child, id);
    if (found) return found;
  }
  return null;
}

function isRunSpace(space) {
  if (!space) return false;
  if (space.machine && space.machine.startsWith("bond-")) return true;
  const tabIds = new Set((space.tabs ?? []).map((t) => t.id));
  const list = panes() ?? [];
  return list.some((p) => tabIds.has(p.tab) && p.terminal && p.terminal.includes("bond-"));
}

export default class BondTabs extends View {
  init() {
    this.pressed = null;
    this.scroll = ScrollHandle.new();
  }

  button(id, content, action, title) {
    const t = theme();
    return div()
      .id(id)
      .size(24)
      .flex_none()
      .flex()
      .items_center()
      .justify_center()
      .rounded(UI.radius)
      .text_color(t.dim)
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .cursor_pointer()
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => {
        cx.stop_propagation();
        action(_e, cx);
      })
      .child(content);
  }

  render() {
    const t = theme();
    const space = spaces().find((p) => p.active);
    const shown = space?.tabs ?? [];
    const active = shown.findIndex((tab) => tab.active);
    const selected = shown[active]?.id;

    if (selected !== this.selected || active !== this.selectedIndex) {
      this.selected = selected;
      this.selectedIndex = active;
      if (active >= 0) this.scroll.scroll_to_item(active);
    }

    const isRun = isRunSpace(space);
    const root = layout();
    const mainNode = findNode(root, "main");
    const isMainHidden = Boolean(mainNode?.hidden);

    const stop = (_e, cx) => cx.stop_propagation();

    const item = (c, i) => {
      const allPanes = panes() ?? [];
      const program =
        allPanes.find((p) => p.tab === c.id && p.program?.agent)?.program ??
        allPanes.find((p) => p.tab === c.id)?.program;
      // Unnamed (herdr shows its position, «1»): the agent and its terminal, as the pane
      // header says it («gru · pi»), else the program.
      const unnamed = c.named === false || /^tb\d+$/.test(c.name) || /^\d+$/.test(c.name);
      const term = allPanes.find((p) => p.tab === c.id && p.program?.agent)?.terminal ?? allPanes.find((p) => p.tab === c.id)?.terminal ?? "";
      const termName = String((terminals() ?? []).find((x) => x.address === term)?.name ?? "").trim();
      const progName = program?.name ?? "Terminal";
      const name = !unnamed ? c.name
        : termName && termName !== progName && !/^t\d+$/.test(termName) && termName !== "agent"
          ? `${termName} · ${progName}` : progName;

      return h_flex()
        .id(`tab-${c.id}`)
        .h(24)
        .px(8)
        .gap(6)
        .rounded(UI.radius)
        .items_center()
        .flex_none()
        .text_size(UI.text.small)
        .when(i <= active, (el) =>
          el.on_size_change((_size, cx) => {
            this.scroll.scroll_to_item(active);
            cx.notify();
          })
        )
        .border(1)
        .border_color(c.active ? t.border : t.chrome)
        .bg(c.active ? t.raised : t.chrome)
        .text_color(c.active ? t.foreground : t.muted)
        .hover((s) => s.bg(t.hover))
        .cursor_pointer()
        .on_mouse_down("left", (e, cx) => {
          cx.stop_propagation();
          this.pressed = i;
          if (e.click_count === 2 && !isRun) {
            run("tab.rename", { id: c.id });
          }
        })
        .on_mouse_up("left", () => {
          const from = this.pressed;
          this.pressed = null;
          if (from !== null && from !== i) {
            run("tab.move", {
              id: shown[from].id,
              index: space.tabs.findIndex((x) => x.id === c.id) + 1,
            });
          } else {
            run("tab.select", { id: c.id });
            if (isMainHidden) {
              run("layout.show", { id: "main" });
            }
          }
        })
        .on_mouse_down("right", (_e, cx) => {
          cx.stop_propagation();
          // For run spaces/terminals, do not open tab context menu that permits closing the run tab
          if (!isRun) {
            openOverlay({
              mod: "menu",
              kind: "popup",
              width: 200,
              props: { tab: "tab", target: { id: c.id, space: space.id } },
            });
          }
        })
        .when(Boolean(program?.icon), (el) =>
          el.child(
            program.tint
              ? svg(program.icon).size(13).text_color(t.muted)
              : image(program.icon).size(13)
          )
        )
        .child(
          div()
            .max_w(170)
            .truncate()
            .font_medium()
            .child(c.zoomed ? `${name} Z` : name)
        )
        .when(c.status === "working", (el) =>
          el.child(
            svg("mods/workspace-chrome/spinner.svg")
              .size(12)
              .flex_none()
              .text_color(t.working)
              .spin(900)
          )
        )
        .when(c.status === "blocked" || c.status === "done", (el) =>
          el.child(div().size(6).rounded(3).bg(t[c.status]))
        )
        .when(c.active && isRun, (el) =>
          el.child(
            div()
              .id(`hide-${c.id}`)
              .text_color(t.dim)
              .hover((s) => s.text_color(t.foreground))
              .on_mouse_down("left", stop)
              .on_click((_e, cx) => {
                cx.stop_propagation();
                hideTab(c.id);
              })
              .child(svg(`${ICONS}/close.svg`).size(12))
          )
        )
        .when(c.active && !isRun, (el) =>
          el.child(
            div()
              .id(`close-${c.id}`)
              .text_color(t.dim)
              .hover((s) => s.text_color(t.foreground))
              .on_mouse_down("left", stop)
              .on_click((_e, cx) => {
                cx.stop_propagation();
                run("tab.close", { id: c.id });
              })
              .child(svg(`${ICONS}/close.svg`).size(12))
          )
        );
    };

    const toggleConsole = (_e, cx) => {
      cx.stop_propagation();
      run(isMainHidden ? "layout.show" : "layout.hide", { id: "main" });
    };

    return h_flex()
      .id("bond-tabs")
      .size_full()
      .min_w(0)
      .px(8)
      .gap(4)
      .items_center()
      .bg(t.chrome)
      .border_b(1)
      .border_color(t.border)
      .font_family("JetBrains Mono")
      .on_mouse_up("left", () => {
        this.pressed = null;
      })
      .on_scroll_wheel((e) => {
        if (Math.abs(e.delta.y) >= 1) {
          run(e.delta.y > 0 ? "tab.prev" : "tab.next");
        }
      })
      .child(
        h_flex()
          .id("tab-scroll")
          .flex_1()
          .min_w(0)
          .h_full()
          .items_center()
          .gap(3)
          .overflow_x_scrollbar()
          .track_scroll(this.scroll)
          .on_size_change((_size, cx) => {
            if (active >= 0) {
              this.scroll.scroll_to_item(active);
              cx.notify();
            }
          })
          .children(shown.map(item))
      )
      .child(
        this.button(
          "tab-new",
          "+",
          () => openOverlay({ mod: "new-menu", kind: "popup", width: 250, height: 512 }),
          tr("bond-tabs.new")
        )
      )
      .child(
        this.button(
          "toggle-console",
          svg(`${ICONS}/${isMainHidden ? "expand" : "collapse"}.svg`).size(14),
          toggleConsole,
          isMainHidden ? tr("bond-tabs.console.show") : tr("bond-tabs.console.hide")
        )
      )
      .when(!isMainHidden, (el) =>
        el.child(
          this.button(
            "close-console",
            svg(`${ICONS}/close.svg`).size(12),
            toggleConsole,
            tr("bond-tabs.console.close")
          )
        )
      );
  }
}
