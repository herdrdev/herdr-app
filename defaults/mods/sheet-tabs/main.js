import { View, div, svg, image, PathBuilder, Background } from "gpui-kit";
import { Button, h_flex, v_flex, ScrollHandle } from "gpui-base";
import { spaces, panes, checking, run, openOverlay, closeOverlay, props, theme, window, shared, setShared, layout, settings } from "herdr";
import { SIDEBAR, DEFAULT_SIDEBAR_WIDTH, expanded, findNode, railWidth, sidebarMode, sidebarWidthKey, resizeSidebar, rememberWidth, toggleSidebar, hideSidebar, showSidebar } from "./sidebar.js";


// Same as the agents mod: drops a status glyph, keeps a leading bracket or quote.
const clean = (s) => (s ?? "").replace(/^[^\p{L}\p{N}\p{Ps}\p{Pi}]+/u, "").replace(/^\[ [!.] \] /, "").trim();
const TAB_HEIGHT = 35;

// A tab Herdr named (unnamed, or after its program) follows its agent's live
// title, as the agents list does; a name the person gave stays.
function label(tab, lead) {
  const prog = lead?.program?.name;
  const base = tab.named ? tab.name : prog ?? "Terminal";
  if (!lead?.program?.agent) return base;
  const live = clean(lead.title);
  // clean() would strip a path's leading ~ or /: test the title with only its status glyph gone.
  const path = /^[~/]|^[A-Za-z]:\\/.test((lead.title ?? "").replace(/^[^\p{L}\p{N}~/]+/u, ""));
  const telling = live && live !== lead.terminal && live !== prog && !path && !live.includes("@") && live.toLowerCase() !== lead.program.key;
  return (tab.name === prog || !tab.named) && telling ? live : base;
}

// Black or white text, whichever reads better on a program's background.
function inkOn(hex) {
  const lin = v => (v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  const [r, g, b] = [1, 3, 5].map(i => lin(parseInt(hex.slice(i, i + 2), 16)));
  const light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return (light + 0.05) / 0.05 >= 1.05 / (light + 0.05) ? "#000000" : "#ffffff";
}

function mix(background, foreground, weight) {
  return "#" + [1, 3, 5].map(i => {
    const base = parseInt(background.slice(i, i + 2), 16);
    const ink = parseInt(foreground.slice(i, i + 2), 16);
    return Math.round(base + (ink - base) * weight).toString(16).padStart(2, "0");
  }).join("");
}

function shownPanel(panel, body) {
  return panel && !panel.hidden ? body?.active ?? null : null;
}

function savedPanels() {
  try {
    const panels = JSON.parse(localStorage.getItem("panels") ?? "{}");
    if (panels && typeof panels === "object" && !Array.isArray(panels)) return panels;
  } catch {}
  return {};
}

export default class Tabs extends View {
  init(_props, cx) {
    // Opened as the popup listing tabs scrolled out of view.
    if (props()?.hidden) {
      this.menu = { ids: props().hidden, at: 0, focus: cx.focus_handle(), scroll: ScrollHandle.new() };
      this.menu.focus.focus();
      return;
    }
    this.pressed = null;
    this.scroll = ScrollHandle.new();
    this.swipe = { acc: 0, dir: 0, steps: 0, stepped: false, at: 0, last: 0, axis: null, dx: 0, dy: 0, py: 0 };
    this.followActive = true;
    this.lastScrollAt = -Infinity;
    this.pills = { left: [], right: [] };
    this.shown = [];
    this.widths = new Map();
    this.edges = { left: [], right: [] };
  }

  reveal(index) {
    this.scroll.scroll_to_item(index);
    this.revealing = { index, tries: 0 };
  }

  isVisible(index, view = this.scroll.viewport_size().width) {
    if (index < 0 || index >= this.shown.length || view <= 0) return false;
    const off = this.scroll.offset().x;
    let x = 0;
    for (let i = 0; i <= index; i++) {
      const w = this.widths.get(this.shown[i].id);
      if (w === undefined) return false;
      if (i === index) return w > view ? Math.abs(x - off) <= 1 : x >= off - 1 && x + w <= off + view + 1;
      x += w;
    }
    return false;
  }

  canReveal(active) {
    return this.followActive && active >= 0 && Date.now() - this.lastScrollAt >= 250;
  }

  // Sideways scrolling hands the strip to the person; pure vertical wheel motion
  // on an un-locked scroll area defers auto-reveal until the stream stops.
  noteScroll(now, horizontal, cx) {
    this.lastScrollAt = now;
    this.revealing = null;
    this.revealTimer?.cancel();
    this.revealTimer = null;
    if (horizontal) { this.followActive = false; return; }
    if (!this.followActive || !cx) return;
    this.revealTimer = cx.timer.after(250, cx => {
      this.revealTimer = null;
      const active = this.shown.findIndex(tab => tab.active);
      if (this.followActive && active >= 0 && !this.isVisible(active)) {
        this.reveal(active);
        cx.notify();
        this.measure(cx);
      }
    });
  }

  // The scroll position only settles after layout: look once things have moved.
  measure(cx) {
    if (!this.shown.length || this.measuring) return;
    this.measuring = cx.timer.after(30, cx => {
      this.measuring = null;
      // Size observers schedule a fresh measurement when the strip gets space.
      const next = this.hidden(), key = e => `${e.left}|${e.right}`;
      if (key(next) !== key(this.edges)) { this.edges = next; cx.notify(); }
      if (this.revealing) {
        const view = this.scroll.viewport_size().width;
        if (view <= 0 || this.isVisible(this.revealing.index, view) || ++this.revealing.tries >= 8) {
          this.revealing = null;
        } else {
          this.measure(cx);
        }
      }
    });
  }

  // Tabs at least partly scrolled out of view on each side, nearest first.
  hidden() {
    const off = this.scroll.offset().x, view = this.scroll.viewport_size().width;
    const hasStrip = Number.isFinite(this.stripWidth);
    if (hasStrip ? this.stripWidth <= 0 : view <= 0) return { left: [], right: [] };
    const slots = [];
    let total = 0;
    for (const { id } of this.shown) {
      const w = this.widths.get(id);
      if (w === undefined) return this.edges;
      slots.push({ id, x: total, w });
      total += w;
    }
    const ids = new Set(slots.map(s => s.id));
    const prevL = new Set(this.edges.left.filter(id => ids.has(id)));
    const prevR = new Set(this.edges.right.filter(id => ids.has(id)));
    const sides = (o, v, max, enter, exit) => {
      const left = [], right = [];
      if (max !== null && max <= 0.5 && o <= 0.5) return { left, right };
      for (const { id, x, w } of slots) {
        if (o > 0.5 && x < o - (prevL.has(id) ? exit : enter)) left.unshift(id);
        else if ((max === null || o < max - 0.5) && x + w > o + v + (prevR.has(id) ? exit : enter)) right.push(id);
      }
      return { left, right };
    };
    if (!hasStrip) return sides(off, view, null, 1, 1);

    const content = this.scroll.content_size?.().width ?? 0;
    const extent = content > view + 0.01 ? content : total;
    const hadL = prevL.size > 0, hadR = prevR.size > 0;
    if (extent <= this.stripWidth + (hadL || hadR ? 1 : 2)) return { left: [], right: [] };

    const pill = (side, count = 1) => {
      const d = Math.max(1, String(count).length), own = this.pills[side], opp = this.pills[side === "left" ? "right" : "left"];
      const diff = side === "left" ? -6 : 6;
      if (own[d]) return own[d];
      if (opp[d]) return opp[d] + diff;
      const b = own.findIndex(Boolean);
      if (b > 0) return own[b] + (d - b) * 7;
      const ob = opp.findIndex(Boolean);
      return ob > 0 ? opp[ob] + diff + (d - ob) * 7 : (side === "left" ? 29 : 35) + d * 7;
    };
    const check = (wantL, wantR) => {
      let pL = wantL ? pill("left", prevL.size || 1) : 0, pR = wantR ? pill("right", prevR.size || 1) : 0, res;
      for (let pass = 0; pass < 2; pass++) {
        const v = Math.max(0, this.stripWidth - pL - pR), max = Math.max(0, extent - v);
        res = sides(Math.max(0, Math.min(off, max)), v, max, 2, 1);
        if (wantL !== (res.left.length > 0) || wantR !== (res.right.length > 0)) break;
        const nL = wantL ? pill("left", res.left.length) : 0, nR = wantR ? pill("right", res.right.length) : 0;
        if (nL === pL && nR === pR) return res;
        pL = nL; pR = nR;
      }
      return wantL === (res.left.length > 0) && wantR === (res.right.length > 0) ? res : null;
    };
    const curMax = Math.max(0, extent - view);
    const order = [
      [hadL, hadR],
      ...(off >= curMax - 0.5 ? [[true, false]] : off <= 0.5 ? [[false, true]] : []),
      [hadL, !hadR], [!hadL, hadR], [false, true], [true, false], [true, true],
    ];
    let seen = 0;
    for (const [wantL, wantR] of order) {
      const bit = 1 << ((wantL ? 2 : 0) + (wantR ? 1 : 0));
      if (seen & bit) continue;
      seen |= bit;
      const res = check(wantL, wantR);
      if (res) return res;
    }
    return sides(Math.max(0, Math.min(off, curMax)), view, curMax, 2, 1);
  }

  savePanel(space, value) {
    const panels = savedPanels();
    if (checking() || panels[space] === value) return;
    localStorage.setItem("panels", JSON.stringify({ ...panels, [space]: value }));
  }

  showPanel(value, cx) {
    const pending = { want: value };
    this.pending = pending;
    // The commands and a reset can both land before the next paint.
    cx.timer.after(1000, cx => {
      if (this.pending !== pending) return;
      this.pending = null;
      cx.notify();
    });
    if (value) {
      run("layout.select", { stack: "panel-body", child: value });
      run("layout.show", { id: "panel" });
    } else {
      run("layout.hide", { id: "panel" });
    }
  }

  choosePanel(space, value, cx) {
    if (space) this.savePanel(space.id, value);
    this.showPanel(value, cx);
  }

  syncSidebar(sidebar) {
    const previous = this.sidebarMode;
    const mode = this.sidebarMode = sidebarMode();
    if (!sidebar) return;

    const width = sidebar.size?.px ?? DEFAULT_SIDEBAR_WIDTH;
    // Only on a switch from rail, or while hidden: a visible sidebar being dragged narrow is the user's.
    if (mode === "hide" && !expanded(width) && (previous === "rail" || sidebar.hidden)) {
      if (previous === "rail" && !sidebar.hidden) hideSidebar();
      const remembered = shared(sidebarWidthKey());
      resizeSidebar(expanded(remembered) ? remembered : DEFAULT_SIDEBAR_WIDTH);
    } else if (mode === "rail" && previous === "hide" && sidebar.hidden) {
      if (expanded(width)) setShared(sidebarWidthKey(), width);
      resizeSidebar(railWidth());
      showSidebar();
    }
  }

  // One tab per wheel notch. A touchpad or smooth-scrolling mouse sends many
  // small events per gesture: a short swipe or one smoothed notch (about
  // 25 px) switches one tab, a longer swipe keeps going a tab per 60 px, at
  // most one every 100 ms so each shows.
  wheel(e, cx) {
    const now = Date.now();
    if (e.delta_lines) {
      const dx = e.delta_lines.x ?? 0, dy = e.delta_lines.y ?? 0;
      if (dx && Math.abs(dx) >= Math.abs(dy)) { this.noteScroll(now, true); return; }
      if (dy) { this.noteScroll(now, false, cx); run(dy > 0 ? "tab.prev" : "tab.next"); }
      return;
    }
    const s = this.swipe;
    // Phases often arrive only as moves (a macOS touchpad included): a pause
    // or a new touch starts a new gesture.
    if (e.touch_phase === "started" || now - s.at > 250) {
      Object.assign(s, { acc: 0, dir: 0, steps: 0, stepped: false, axis: null, dx: 0, dy: 0, py: 0 });
    }
    const dx = e.delta.x ?? 0, dy = e.delta.y ?? 0;
    const ax = Math.abs(dx), ay = Math.abs(dy);
    if (e.touch_phase === "ended" || e.touch_phase === "cancelled") {
      if (dx || dy) this.noteScroll(now, s.axis === "x", cx);
      return;
    }
    if (!dx && !dy) return;
    s.at = now;
    if (s.axis === "x") { this.noteScroll(now, true); return; }
    if (s.axis === "y" && dy * (s.acc || s.dir) < 0) Object.assign(s, { acc: 0, dir: 0, steps: 0 });
    if (!s.axis && dy * s.py < 0) s.py = 0;
    s.dx += ax;
    s.dy += ay;
    if (!s.axis) {
      s.py += dy;
      if (Math.max(s.dx, s.dy) < 6) { this.noteScroll(now, false, cx); return; }
      s.axis = s.dx > s.dy ? "x" : "y";
      if (s.axis === "y") { s.acc = s.py; s.py = 0; }
    } else if (!s.stepped && ((ax >= 6 && ax >= ay * 1.9) || s.dx > s.dy)) {
      s.axis = "x";
    } else {
      s.acc += dy;
    }
    if (s.axis === "x") {
      Object.assign(s, { acc: 0, dir: 0, steps: 0, py: 0 });
      this.noteScroll(now, true);
      return;
    }
    this.noteScroll(now, false, cx);
    const need = s.steps ? 60 : 20;
    if (Math.abs(s.acc) < need || now - s.last < 100) return;
    const dir = Math.sign(s.acc);
    s.dir = dir;
    s.acc -= dir * need;
    s.steps++;
    s.stepped = true;
    s.last = now;
    run(dir > 0 ? "tab.prev" : "tab.next");
  }

  // The first space follows the saved layout clicks. Only a space switch
  // restores a panel from the tab row's own store.
  syncPanel(space, panel, body, enabled, cx) {
    if (!space || !panel) return;
    const now = shownPanel(panel, body);
    const stored = savedPanels()[space.id];
    if (space.id !== this.space) {
      const switching = this.space !== undefined;
      this.space = space.id;
      this.pending = null;
      const want = enabled.includes(stored) ? stored : null;
      if (switching && want !== now) {
        this.showPanel(want, cx);
        return;
      }
    }
    if (this.pending && this.pending.want !== now) return;
    this.pending = null;
    // Keep choices for panels available in a different composition.
    if (now !== null || typeof stored !== "string" || enabled.includes(stored)) {
      this.savePanel(space.id, now);
    }
  }

  renderMenu(t) {
    const close = () => closeOverlay(props().overlay);
    const allPanes = panes();
    const tabs = (spaces().find(s => s.active)?.tabs ?? []).filter(tab => this.menu.ids.includes(tab.id));
    const pick = tab => { close(); run("tab.select", { id: tab.id }); };
    return v_flex().id("hidden-tabs").track_focus(this.menu.focus).w_full().min_h(0).p(5).bg(t.popover).text_size(12.8)
      .when(tabs.length > 9, el => el.h(300).overflow_y_scrollbar().mode("hover").track_scroll(this.menu.scroll))
      .on_key_down((e, cx) => {
        if (e.key === "escape") close();
        else if ((e.key === "up" || e.key === "down") && tabs.length) {
          this.menu.at = (this.menu.at + (e.key === "down" ? 1 : tabs.length - 1)) % tabs.length;
          if (tabs.length > 9) this.menu.scroll.scroll_to_item(this.menu.at);
        }
        else if (e.key === "enter") { if (tabs[this.menu.at]) pick(tabs[this.menu.at]); }
        else return;
        cx.stop_propagation();
        cx.notify();
      })
      .children(tabs.map((tab, i) => {
        const lead = allPanes.find(p => p.tab === tab.id && p.program?.agent) ?? allPanes.find(p => p.tab === tab.id);
        const program = lead?.program;
        return h_flex().id(`hidden-tab-${tab.id}`).h(31).px(8).gap(9).rounded(7).items_center().flex_none()
          .text_color(t.foreground).when(i === this.menu.at, el => el.bg(t.selected)).hover(s => s.bg(t.hover)).cursor_pointer()
          .on_click(() => pick(tab))
          .child(div().size(14).flex_none().when(Boolean(program?.icon), el => el.child(program.tint ? svg(program.icon).size(14).text_color(t.muted) : image(program.icon).size(14))))
          .child(div().flex_1().min_w(0).truncate().child(label(tab, lead)))
          .when(tab.status === "working", el => el.child(svg("mods/workspace-chrome/spinner.svg").size(12).flex_none().text_color(t.working).spin(900)))
          .when(tab.status === "blocked" || tab.status === "done", el => el.child(div().size(6).rounded(3).flex_none().bg(t[tab.status])));
      }));
  }

  render(cx) {
    const t = theme();
    if (this.menu) return this.renderMenu(t);
    const space = spaces().find(p => p.active);
    const shown = space?.tabs ?? [];
    const active = shown.findIndex(tab => tab.active);
    const selected = shown[active]?.id;
    const allPanes = panes();
    const root = layout(), sidebar = findNode(root, SIDEBAR.id), w = window();
    rememberWidth(root, sidebar);
    this.syncSidebar(sidebar);
    // With the sidebar gone the sheet would touch the window's edge: give it the same margin as on the right.
    const leftMargin = findNode(root, "sheet-left-margin");
    if (leftMargin && Boolean(leftMargin.hidden) === Boolean(sidebar?.hidden))
      run(sidebar?.hidden ? "layout.show" : "layout.hide", { id: "sheet-left-margin" });
    // Old saved rails and a dragged-narrow sidebar can be smaller than the window buttons.
    const lightsPadding = w?.platform === "macos" && w.titlebar === "none" && !w.fullscreen && root?.traffic_lights
      ? Math.max(0, (root.traffic_lights[0] + 64) / settings().zoom - (sidebar?.hidden ? 0 : sidebar?.size?.px ?? 0))
      : 0;
    const spaceId = space?.id;
    if (spaceId !== this.selectedSpace || selected !== this.selected || active !== this.selectedIndex) {
      if (spaceId !== this.selectedSpace) this.edges = { left: [], right: [] };
      this.selectedSpace = spaceId;
      this.selected = selected;
      this.selectedIndex = active;
      this.followActive = true;
      this.lastScrollAt = -Infinity;
      this.revealTimer?.cancel();
      this.revealTimer = null;
      if (active >= 0) this.reveal(active);
      else this.revealing = null;
    }
    const enabled = shared("workspace.panels") ?? ["files", "changes"];
    const windows = w?.platform === "windows";
    const rowWidth = (this.rowWidth ?? Infinity) / settings().zoom;
    const captions = w?.buttons ? 3 * (windows ? 28 : 22) + 2 * 8 + 16 : 0;
    const restore = sidebar?.hidden ? 28 : 0;
    const compact = rowWidth - Math.max(11, lightsPadding) - 12 - captions - restore - 28 < 90;
    const left = Math.max(compact ? 4 : 11, lightsPadding);
    const right = compact ? 4 : 12;
    const captionWidth = w?.buttons && compact ? 3 * 20 + 2 * 4 : captions;
    const tabRoom = rowWidth - left - right - restore - captionWidth - 28;
    // Keep room for the active tab before giving any of it to the panels.
    const panelWidths = (enabled.includes("files") ? 64 : 0) + (enabled.includes("changes") ? 86 : 0);
    const iconWidths = enabled.filter(panel => panel === "files" || panel === "changes").length * 32;
    const panelLabels = tabRoom >= 110 + panelWidths;
    const panelIcons = panelLabels || tabRoom >= 110 + iconWidths;
    const tabWidth = tabRoom - (panelLabels ? panelWidths : panelIcons ? iconWidths : 0);
    const narrowTab = tabWidth < 145;

    const stop = (_e, cx) => cx.stop_propagation();
    const button = (id, icon, label, action, round = false, size = round ? 22 : 28) => div().id(id).size(size).flex_none().flex().items_center().justify_center()
      .rounded(round ? size / 2 : 6).when(round, el => el.bg(t.raised)).text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground))
      .accessibility_label(label).tooltip(label).on_mouse_down("left", stop).on_click(action).child(icon);
    // A full-screen program that paints its own background (black, say) fills the sheet under the
    // active tab: the tab takes that color too, so it still reads as part of the sheet.
    const onSheet = allPanes.filter(p => p.tab === selected);
    const sheetColor = (onSheet.find(p => p.zoomed) ?? (onSheet.length === 1 ? onSheet[0] : null))?.program_background ?? null;
    const sheetInk = sheetColor && inkOn(sheetColor);
    const closeInk = sheetColor && mix(sheetColor, sheetInk, 0.78);
    const foot = side => svg(`mods/sheet-tabs/foot-${side}.svg`).size(9).absolute().bottom(0).text_color(sheetColor ?? t.background);
    const item = (c, i) => {
      const lead = allPanes.find(p => p.tab === c.id && p.program?.agent) ?? allPanes.find(p => p.tab === c.id);
      const program = lead?.program;
      const name = label(c, lead);
      const programSheet = c.active && sheetColor;
      const ink = c.active ? sheetInk ?? t.foreground : t.muted;
      const squeeze = c.active && narrowTab;
      const tab = h_flex().id(`tab-${c.id}`).h(TAB_HEIGHT).px(squeeze ? 4 : 13).gap(squeeze ? 4 : 7).rounded_t(9).items_center().flex_none().text_size(12.5)
        .when(c.active, el => el.bg(sheetColor ?? t.background).font_medium()
          .when(Number.isFinite(tabWidth), tab => tab.max_w(Math.max(0, tabWidth - (compact ? 0 : 18))).tooltip(name)))
        .when(!programSheet, el => el.hover(s => s.bg(t.hover)))
        .text_color(ink)
        .on_mouse_down("left", (e, cx) => { cx.stop_propagation(); this.pressed = c.id; if (e.click_count === 2) run("tab.rename", { id: c.id }); })
        .on_mouse_up("left", (_e, cx) => {
          const from = this.pressed; this.pressed = null;
          if (from && from !== c.id && shown.some(tab => tab.id === from)) run("tab.move", { id: from, index: i + 1 });
          else {
            this.followActive = true;
            this.lastScrollAt = -Infinity;
            this.revealTimer?.cancel();
            this.revealTimer = null;
            if (c.id === selected) { this.reveal(i); cx.notify(); this.measure(cx); }
            run("tab.select", { id: c.id });
          }
        })
        .on_mouse_down("right", (_e, cx) => { cx.stop_propagation(); openOverlay({ mod: "menu", kind: "popup", width: 200, props: { tab: "tab", target: { id: c.id, space: space.id } } }); })
        .when(Boolean(program?.icon), el => el.child(div().flex_none().opacity(c.active ? 1 : 0.6)
          .child(program.tint ? svg(program.icon).size(14).text_color(ink) : image(program.icon).size(14))))
        .child(div().min_w(0).max_w(170).truncate().child(name))
        .when(!squeeze && Boolean(c.zoomed), el => el.child(svg("mods/pane/unzoom.svg").size(12).flex_none().text_color(t.accent)))
        .when(!squeeze && c.status === "working", el => el.child(svg("mods/workspace-chrome/spinner.svg").size(12).flex_none().text_color(t.working).spin(900)))
        .when(!squeeze && (c.status === "blocked" || c.status === "done"), el => el.child(div().size(6).rounded(3).bg(t[c.status])))
        .when(c.active && !squeeze, el => el.child(div().id(`close-${c.id}`).flex_none().text_color(closeInk ?? t.dim).hover(s => s.text_color(ink))
          .accessibility_label("Close tab").tooltip("Close tab")
          .on_mouse_down("left", stop).on_click((_e, cx) => { cx.stop_propagation(); run("tab.close", { id: c.id }); }).child(svg("mods/pane/close.svg").size(12))));
      return h_flex().id(`tab-slot-${c.id}`).relative().h(TAB_HEIGHT).items_start().flex_none()
        .when(c.active && !compact, el => el.px(9))
        // A rename or status dot on this or an earlier tab can push the active one out.
        .on_size_change((size, cx) => {
          const follow = i <= active && this.canReveal(active);
          this.widths.set(c.id, size.width / settings().zoom);
          if (follow) { this.reveal(active); cx.notify(); }
          this.measure(cx);
        })
        .child(tab)
        .when(c.active && !compact, el => el.child(foot("left").left(0)))
        .when(c.active && !compact, el => el.child(foot("right").right(0)));
    };
    this.shown = shown;
    const ids = new Set(shown.map(tab => tab.id));
    for (const id of this.widths.keys()) if (!ids.has(id)) this.widths.delete(id);
    if (!shown.length) {
      this.measuring?.cancel();
      this.measuring = null;
      this.revealTimer?.cancel();
      this.revealTimer = null;
      this.revealing = null;
      this.edges = { left: [], right: [] };
    }
    const shape = `${[...ids]}|${selected}|${this.rowWidth}`;
    if (shape !== this.shape) { this.shape = shape; this.measure(cx); }
    const hiddenLeft = this.edges.left.filter(id => ids.has(id)), hiddenRight = this.edges.right.filter(id => ids.has(id));
    const cfg = settings(), uiFont = `${cfg.ui_font_family ?? ""}|${cfg.ui_font_size ?? ""}`;
    if (uiFont !== this.uiFont) { this.uiFont = uiFont; this.pills = { left: [], right: [] }; }
    // How many tabs are off that side; a click lists them.
    const more = (side, hidden) => {
      const digits = Math.max(1, String(hidden.length).length), minW = this.pills[side][digits];
      return div().id(`more-${side}-slot`).h(TAB_HEIGHT).self_end().flex_none().flex().items_center()
        .when(minW > 0, el => el.min_w(minW))
        .when(side === "left", el => el.pr(4)).when(side === "right", el => el.pl(4).pr(6))
        .on_size_change(({ width }, cx) => {
          const w = Math.floor((width / settings().zoom) * 100) / 100;
          if (w <= (this.pills[side][digits] ?? 0) + 0.5) return;
          this.pills[side][digits] = w;
          this.measure(cx);
        })
        .child(h_flex().id(`more-${side}`).h(22).px(7).items_center().rounded(11).text_size(11.5).font_medium()
          .bg(t.raised).text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground))
          .accessibility_label(`${hidden.length} more tabs`).tooltip(`${hidden.length} more`)
          .on_mouse_down("left", stop).on_click(() => openOverlay({ mod: "sheet-tabs", kind: "popup", width: 220,
            height: Math.min(310, hidden.length * 31 + 10), props: { hidden } }))
          .child(side === "left" ? `‹ ${hidden.length}` : `${hidden.length} ›`));
    };
    const rect = PathBuilder.fill().move_to("0%", "0%").line_to("100%", "0%").line_to("100%", "100%").line_to("0%", "100%").close().build();
    const fade = side => div().absolute().top(0).h_full().w(36).when(side === "left", el => el.left(0)).when(side === "right", el => el.right(0))
      .child(globalThis.window.paint_path(rect, Background.linear_gradient(side === "left" ? 270 : 90, `${t.chrome}00`, t.chrome)).absolute().top(0).left(0).size_full());
    const panel = findNode(root, "panel"), body = findNode(root, "panel-body");
    this.syncPanel(space, panel, body, enabled, cx);
    const panelButton = (id, label, icon) => {
      const on = panel && !panel.hidden && body?.active === id;
      return h_flex().id(`panel-${id}`).h(28).px(9).gap(6).flex_none().items_center().rounded(7)
        .accessibility_label(label).when(!panelLabels, el => el.tooltip(label))
        .text_size(12.5).when(on, el => el.bg(t.selected)).text_color(on ? t.foreground : t.muted)
        .hover(s => s.bg(t.hover)).on_mouse_down("left", stop)
        .on_click((_e, cx) => this.choosePanel(space, on ? null : id, cx)).child(svg(icon).size(14)).when(panelLabels, el => el.child(label));
    };
    const windowIcon = name => svg(`mods/tabs/win-${name}.svg`).size(windows && !compact ? 16 : 14);
    const captionSize = compact ? 20 : windows ? 28 : 22;
    return h_flex().id("sheet-tab-row").relative().size_full().min_w(0).pl(left).pr(right)
      .on_size_change(({ width }, cx) => {
        if (width === this.rowWidth) return;
        this.rowWidth = width;
        cx.notify();
      })
      .on_window_mouse_move(e => { if (e.pressed_button !== "left") this.pressed = null; })
      .on_mouse_up("left", () => { this.pressed = null; })
      .on_scroll_wheel((e, cx) => { this.wheel(e, cx); this.measure(cx); })
      .when(Boolean(sidebar?.hidden), el => el.child(h_flex().h(TAB_HEIGHT).self_end().flex_none().items_center()
        .child(Button.new("restore-sidebar").size(28).flex_none().flex().items_center().justify_center().rounded(6)
          .text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground)).focus(s => s.bg(t.selected))
          .accessibility_label("Show sidebar").tooltip("Show sidebar").on_mouse_down("left", stop)
          .on_click(toggleSidebar).child(svg("mods/workspace-chrome/sidebar.svg").size(15)))))
      .child(h_flex().id("tab-strip").flex_initial().min_w(0).h_full()
        .on_size_change(({ width }, cx) => {
          const next = width / settings().zoom;
          if (next === this.stripWidth) return;
          this.stripWidth = next;
          this.measure(cx);
        })
        .when(hiddenLeft.length > 0, el => el.child(more("left", hiddenLeft)))
        .child(div().relative().flex_initial().min_w(0).h_full()
          .child(h_flex().id("tab-scroll").h_full().items_end().overflow_x_scroll().track_scroll(this.scroll)
            .on_size_change((_size, cx) => {
              if (this.canReveal(active)) { this.reveal(active); cx.notify(); }
              this.measure(cx);
            })
            .children(shown.map(item)))
          .when(hiddenLeft.length > 0, el => el.child(fade("left")))
          .when(hiddenRight.length > 0, el => el.child(fade("right"))))
        .when(hiddenRight.length > 0, el => el.child(more("right", hiddenRight))))
      .child(div().h(TAB_HEIGHT).self_end().flex_none().flex().items_center()
        .child(button("tab-new", svg("mods/workspace-chrome/plus.svg").size(15), "New tab", () => openOverlay({ mod: "new-menu", kind: "popup", width: 250, height: 512 }))))
      .child(div().flex_1())
      .child(h_flex().h(TAB_HEIGHT).self_end().flex_none().items_center()
        .when(panelIcons && enabled.includes("files"), el => el.child(panelButton("files", "Files", "mods/files/file.svg")))
        .when(panelIcons && enabled.includes("changes"), el => el.child(panelButton("changes", "Changes", "mods/changes/changes.svg")))
        .when(w?.buttons, el => el.child(h_flex().ml(compact ? 0 : 16).gap(compact ? 4 : 8).flex_none()
          .child(button("minimize", windowIcon("min"), "Minimize", () => run("window.minimize"), !windows, captionSize))
          .child(button("maximize", windowIcon(w.maximized ? "restore" : "max"), w.maximized ? "Restore" : "Maximize", () => run("window.maximize"), !windows, captionSize))
          .child(button("close-window", windowIcon("close"), "Close window", () => run("window.close"), !windows, captionSize)))));
  }
}
