import { View, div, svg, image, PathBuilder, Background } from "gpui-kit";
import { Button, h_flex, v_flex, ScrollHandle } from "gpui-base";
import { spaces, panes, checking, run, hc, notify, openOverlay, closeOverlay, props, theme, window, shared, setShared, layout, settings } from "herdr";
import { SIDEBAR, DEFAULT_SIDEBAR_WIDTH, expanded, findNode, railWidth, sidebarMode, sidebarWidthKey, resizeSidebar, rememberWidth, toggleSidebar, hideSidebar, showSidebar } from "./sidebar.js";


// Same as the agents mod: drops a status glyph, keeps a leading bracket or quote.
const clean = (s) => (s ?? "").replace(/^[^\p{L}\p{N}\p{Ps}\p{Pi}]+/u, "").replace(/^\[ [!.] \] /, "").trim();
const TAB_HEIGHT = 35;
// Dragging a tab: how far the pointer travels before a press becomes a drag, how far
// below the bar counts as pulled out, and how the other tabs slide aside.
const DRAG_START = 4;
const PULL_OUT = 14;
const SLIDE = { duration: 160, easing: "ease-out" };
const hex32 = () => Array.from({ length: 32 }, () => Math.floor(Math.random() * 16).toString(16)).join("");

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
    this.acx = cx;
    this.drag = null;
    this.scroll = ScrollHandle.new();
    this.swipe = { acc: 0, steps: 0, at: 0, last: 0 };
    this.shown = [];
    this.widths = new Map();
    this.edges = { left: [], right: [] };
  }

  // The scroll position only settles after layout: look once things have moved.
  measure(cx) {
    if (!this.shown.length || this.measuring) return;
    this.measuring = cx.timer.after(30, cx => {
      this.measuring = null;
      // Size observers schedule a fresh measurement when the strip gets space.
      const next = this.hidden(), key = e => `${e.left}|${e.right}`;
      if (key(next) !== key(this.edges)) { this.edges = next; cx.notify(); }
    });
  }

  // Tabs at least partly scrolled out of view on each side, nearest first.
  hidden() {
    const off = this.scroll.offset().x, view = this.scroll.viewport_size().width;
    const left = [], right = [];
    if (view <= 0) return { left, right };
    let x = 0;
    for (const { id } of this.shown) {
      const w = this.widths.get(id);
      if (w === undefined) return this.edges;
      if (x < off - 1) left.unshift(id);
      else if (x + w > off + view + 1) right.push(id);
      x += w;
    }
    return { left, right };
  }

  // Where the dragged tab would land among the others (0 = first), from its center.
  landing(d) {
    const center = d.left + d.dx + d.w / 2;
    let x = 0, to = 0;
    for (const { id } of this.shown) {
      if (id === d.id) continue;
      const w = this.widths.get(id) ?? 0;
      if (x + w / 2 < center) to++;
      x += w;
    }
    return to;
  }

  // The sidebar (sheet-side) reads "tabdrag" to know a tab is in the air, and answers with
  // "tabdrop": the space row under the pointer and where that row is.
  endDrag() {
    if (shared("tabdrag")) setShared("tabdrag", null);
    if (shared("tabdrop")) setShared("tabdrop", null);
  }

  dragMove(e, cx) {
    const d = this.drag;
    if (!d || d.settling) return;
    if (e.pressed_button !== "left") { this.drag = null; this.endDrag(); if (d.active) cx.notify(); return; }
    const zoom = settings().zoom;
    const from = this.shown.findIndex(tab => tab.id === d.id);
    if (from < 0) { this.drag = null; this.endDrag(); cx.notify(); return; }
    const dx = (e.position.x - d.startX) / zoom + this.scroll.offset().x - d.startScroll;
    if (!d.active) {
      if (Math.abs(dx) < DRAG_START && Math.abs(e.position.y - d.startY) / zoom < DRAG_START) return;
      d.active = true;
      if (d.canMove) setShared("tabdrag", { tab: d.id, space: d.space, at: Date.now() });
    }
    const drop = d.canMove ? shared("tabdrop") : null;
    const p = e.position;
    const onRow = Boolean(drop) && p.x >= drop.x && p.x <= drop.x + drop.width && p.y >= drop.y && p.y <= drop.y + drop.height;
    if (drop && !onRow) setShared("tabdrop", null);
    d.drop = onRow && drop.id !== d.space && spaces().some(s => s.id === drop.id && !s.machine) ? drop.id : null;
    d.dx = dx;
    d.from = from;
    d.w = this.widths.get(d.id) ?? 0;
    d.left = this.shown.slice(0, from).reduce((sum, tab) => sum + (this.widths.get(tab.id) ?? 0), 0);
    d.out = Boolean(d.drop) || (d.canNew && e.local_position.y > e.bounds.height + PULL_OUT * zoom);
    const to = this.landing(d);
    if (to !== d.to && !d.out) {
      // Keep the gap in view when the strip is scrolled.
      const reveal = to > from ? Math.min(this.shown.length - 1, to + 1) : Math.max(0, to - 1);
      this.scroll.scroll_to_item(reveal);
    }
    d.to = to;
    cx.notify();
  }

  dragEnd(cx) {
    const d = this.drag;
    if (!d || d.settling) return;
    this.endDrag();
    if (!d.active) { this.drag = null; return; }
    if (d.out) {
      this.drag = null;
      cx.notify();
      this.moveToSpace(d.id, d.drop);
      return;
    }
    if (d.to === d.from) { this.drag = null; cx.notify(); return; }
    // Hold everything where it is until Herdr reports the new order, so nothing jumps back first.
    d.settling = true;
    d.order = this.shown.map(tab => tab.id).join();
    run("tab.move", { id: d.id, index: d.to + 1 });
    this.acx.timer.after(1500, cx => { if (this.drag === d) { this.drag = null; this.snap = true; cx.notify(); } });
    cx.notify();
  }

  sleep(ms) { return new Promise(resolve => this.acx.timer.after(ms, () => resolve())); }

  async labels(terminal) {
    try { return JSON.parse((await hc(["get", terminal, "--json"])).stdout).labels ?? {}; }
    catch { return null; }
  }

  // Herdr has no command for this. A parked terminal keeps running without a pane, and one
  // labelled with a space and tab Herdr doesn't know gets a new space and tab made for it.
  // `target`: an existing space to join; without one the tab gets a space of its own.
  async moveToSpace(id, target = null) {
    if (checking() || this.moving) return;
    const space = spaces().find(s => s.tabs.some(tab => tab.id === id));
    const tab = space?.tabs.find(tab => tab.id === id);
    const inTab = panes().filter(p => p.tab === id);
    const terminals = inTab.map(p => p.terminal).filter(Boolean);
    if (!tab || space.machine || space.id === target || (!target && space.tabs.length < 2) || !terminals.length || terminals.length !== inTab.length) return;
    this.moving = true;
    const landed = async terminal => { const l = await this.labels(terminal); return Boolean(l) && Object.entries(want).every(([k, v]) => l[k] === v); };
    // Whatever went wrong, never leave a running terminal without a pane.
    const rescue = async why => {
      const lost = [];
      for (const terminal of terminals) if (!(await landed(terminal))) { lost.push(terminal); run("terminal.keep", { terminal }); }
      notify({ title: "Couldn't move the tab", body: lost.length ? `${why} ${lost.join(", ")} got a tab of its own again.` : why, level: "error" });
    };
    const want = { "herdr.space": target ?? `sp${hex32()}`, "herdr.tab": `tb${hex32()}` };
    const arrived = () => spaces().some(s => s.id === want["herdr.space"] && s.tabs.some(tab => tab.id === want["herdr.tab"]));
    const pairs = Object.entries(want).map(([k, v]) => `${k}=${v}`);
    try {
      for (const terminal of terminals) run("terminal.park", { terminal });
      for (const terminal of terminals) {
        // Parking clears the old labels once the core replies: labelling before that would be undone.
        for (let i = 0; i < 40; i++) {
          const l = await this.labels(terminal);
          if (l && !l["herdr.space"] && !l["herdr.tab"]) break;
          await this.sleep(75);
        }
        for (let i = 0; i < 3; i++) {
          await hc(["label", terminal, ...pairs]);
          await this.sleep(200);
          if (await landed(terminal)) break;
        }
      }
      for (let i = 0; i < 40 && !arrived(); i++) await this.sleep(75);
      let all = true;
      for (const terminal of terminals) all = (await landed(terminal)) && all;
      if (!all || !arrived()) { await rescue("Herdr didn't pick up the moved tab."); return; }
      if (tab.named) run("tab.rename", { id: want["herdr.tab"], name: tab.name });
      run("space.select", { id: want["herdr.space"] });
      run("tab.select", { id: want["herdr.tab"] });
    } catch (error) {
      try { await rescue(String(error?.message ?? error)); } catch {}
    } finally {
      this.moving = false;
    }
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
  wheel(e) {
    if (e.delta_lines) {
      if (e.delta_lines.y) run(e.delta_lines.y > 0 ? "tab.prev" : "tab.next");
      return;
    }
    const s = this.swipe, now = Date.now();
    // Phases often arrive only as moves (a macOS touchpad included): a pause
    // or a turn starts a new gesture.
    if (e.touch_phase === "started" || now - s.at > 250 || e.delta.y * s.acc < 0) Object.assign(s, { acc: 0, steps: 0 });
    s.at = now;
    s.acc += e.delta.y;
    const need = s.steps ? 60 : 20;
    if (Math.abs(s.acc) < need || now - s.last < 100) return;
    s.acc -= Math.sign(s.acc) * need;
    s.steps++;
    s.last = now;
    run(e.delta.y > 0 ? "tab.prev" : "tab.next");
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
    // The move has landed (or its tab is gone): drop the offsets in one step, without sliding.
    if (this.drag && (!shown.some(tab => tab.id === this.drag.id) || (this.drag.settling && shown.map(tab => tab.id).join() !== this.drag.order))) {
      this.drag = null;
      this.snap = true;
    }
    const snap = this.snap;
    if (snap) { this.snap = false; this.acx.timer.after(60, cx => cx.notify()); }
    const drag = this.drag?.active ? this.drag : null;
    // Tabs can come and go mid-drag: place the others by where the dragged one is now.
    if (drag && !drag.settling) drag.from = shown.findIndex(tab => tab.id === drag.id);
    // How far each tab sits from its place while one is dragged: the dragged one follows the
    // pointer (or rests in the gap once released), the ones it passed step aside by its width.
    const shift = (id, i) => {
      if (!drag) return 0;
      if (id === drag.id) {
        if (!drag.settling) return drag.dx;
        let x = 0, n = 0;
        for (const tab of shown) { if (tab.id === id) continue; if (n++ >= drag.to) break; x += this.widths.get(tab.id) ?? 0; }
        return x - drag.left;
      }
      const compact = i < drag.from ? i : i - 1;
      if (drag.out) return i > drag.from ? -drag.w : 0;
      return i < drag.from ? (compact >= drag.to ? drag.w : 0) : (compact < drag.to ? -drag.w : 0);
    };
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
    if (selected !== this.selected || active !== this.selectedIndex) {
      this.selected = selected;
      this.selectedIndex = active;
      if (active >= 0) this.scroll.scroll_to_item(active);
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
        .on_mouse_down("left", (e, cx) => {
          cx.stop_propagation();
          if (e.click_count === 2) { this.drag = null; run("tab.rename", { id: c.id }); return; }
          if (this.drag?.settling) { if (!c.active) run("tab.select", { id: c.id }); return; }
          const inTab = allPanes.filter(p => p.tab === c.id);
          const canMove = !space.machine && inTab.length > 0 && inTab.every(p => p.terminal) && !this.moving;
          this.drag = { id: c.id, space: space.id, canMove, canNew: canMove && shown.length > 1, drop: null, startX: e.position.x, startY: e.position.y, startScroll: this.scroll.offset().x, active: false, dx: 0, from: i, to: i, w: 0, left: 0, out: false };
          if (!c.active) run("tab.select", { id: c.id });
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
      const dragged = drag?.id === c.id;
      return h_flex().id(`tab-slot-${c.id}`).relative().h(TAB_HEIGHT).items_start().flex_none()
        .left(shift(c.id, i))
        // The dragged tab tracks the pointer exactly; it only glides when it is let go.
        .when(!snap && (!dragged || drag.settling), el => el.transition("left", SLIDE))
        .when(dragged && drag.out, el => el.opacity(0.4))
        .when(c.active && !compact, el => el.px(9))
        // A rename or status dot on this or an earlier tab can push the active one out.
        .on_size_change((size, cx) => {
          this.widths.set(c.id, size.width / settings().zoom);
          if (i <= active && !this.drag?.active) { this.scroll.scroll_to_item(active); cx.notify(); }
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
      this.edges = { left: [], right: [] };
    }
    const shape = `${[...ids]}|${selected}|${this.rowWidth}`;
    if (shape !== this.shape) { this.shape = shape; this.measure(cx); }
    const hiddenLeft = this.edges.left.filter(id => ids.has(id)), hiddenRight = this.edges.right.filter(id => ids.has(id));
    // How many tabs are off that side; a click lists them.
    const more = (side, hidden) => div().h(TAB_HEIGHT).self_end().flex_none().flex().items_center().when(side === "left", el => el.mr(4)).when(side === "right", el => el.ml(4).mr(6))
      .child(h_flex().id(`more-${side}`).h(22).px(7).items_center().rounded(11).text_size(11.5).font_medium()
        .bg(t.raised).text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground))
        .accessibility_label(`${hidden.length} more tabs`).tooltip(`${hidden.length} more`)
        .on_mouse_down("left", stop).on_click(() => openOverlay({ mod: "sheet-tabs", kind: "popup", width: 220,
          height: Math.min(310, hidden.length * 31 + 10), props: { hidden } }))
        .child(side === "left" ? `‹ ${hidden.length}` : `${hidden.length} ›`));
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
      .on_window_mouse_move((e, cx) => this.dragMove(e, cx))
      .on_window_mouse_up("left", (_e, cx) => this.dragEnd(cx))
      .on_scroll_wheel((e, cx) => { this.wheel(e); this.measure(cx); })
      .when(Boolean(sidebar?.hidden), el => el.child(h_flex().h(TAB_HEIGHT).self_end().flex_none().items_center()
        .child(Button.new("restore-sidebar").size(28).flex_none().flex().items_center().justify_center().rounded(6)
          .text_color(t.muted).hover(s => s.bg(t.hover).text_color(t.foreground)).focus(s => s.bg(t.selected))
          .accessibility_label("Show sidebar").tooltip("Show sidebar").on_mouse_down("left", stop)
          .on_click(toggleSidebar).child(svg("mods/workspace-chrome/sidebar.svg").size(15)))))
      .when(hiddenLeft.length > 0, el => el.child(more("left", hiddenLeft)))
      .child(div().relative().flex_initial().min_w(0).h_full()
        .child(h_flex().id("tab-scroll").h_full().items_end().overflow_x_scroll().track_scroll(this.scroll)
          .on_size_change((_size, cx) => { if (active >= 0 && !this.drag?.active) { this.scroll.scroll_to_item(active); cx.notify(); } this.measure(cx); })
          .children(shown.map(item)))
        .when(hiddenLeft.length > 0, el => el.child(fade("left")))
        .when(hiddenRight.length > 0, el => el.child(fade("right"))))
      .when(hiddenRight.length > 0, el => el.child(more("right", hiddenRight)))
      .when(Boolean(drag?.out), el => el.child(h_flex().h(TAB_HEIGHT).self_end().flex_none().items_center().ml(4).mr(4)
        .child(h_flex().h(24).px(9).gap(6).items_center().rounded(12).text_size(12).font_medium().bg(t.selected).text_color(t.foreground)
          .child(svg("mods/workspace-chrome/layers.svg").size(13).text_color(t.accent)).child(drag.drop ? `Move to ${spaces().find(s => s.id === drag.drop)?.name ?? "space"}` : "Release for a new space"))))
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
