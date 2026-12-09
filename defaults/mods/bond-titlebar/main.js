// bond-titlebar: the bond layout's own title bar (the layout sets "titlebar": "none").
// It sits in a window_drag block: dragging it moves the window, a double-click maximizes.
// Where the system draws no window buttons (window().buttons: Linux, Windows) it draws
// minimize, maximize/restore and close; on macOS the traffic lights stay, so it leaves room.
//
// Top Navigation Bar matching opendesign:
// - Left: Bond logo (isotype + wordmark) and version chip (version.js, from package.json)
// - Center: Global metrics banner: Tablero: N tickets, per-state dot counters, Gasto: $x / $y
// - Right: Search input ("Buscar ticket o rama..."), + Nuevo Ticket (primary), the «⋯» menu (new hub, new catalog, mode and theme), Settings (layout.toggle)
import { View, div, svg, image } from "gpui-kit";
import { h_flex, v_flex, Input, InputState } from "gpui-base";
import { run, theme, themes, layout, window as win, shared, setShared, openOverlay, closeOverlay, props, appHome, readTextFile, writeTextFile, settings, notify, t as tr } from "herdr";
import { logo, UI, stateColor, isDark, settingsOverlay, createOverlay, hubNewOverlay, catalogNewOverlay, markColor } from "./brand.js";
import { VERSION } from "./version.js";

const ICONS = "mods/bond-titlebar";
/** The counters of the title bar, by column: bond-titlebar.count.<id> (`{count} listos`) and
 *  bond-titlebar.only.<id> (the filter's tooltip), the board's words. */
const COUNT_CHIPS = ["ready", "running", "waiting", "finished", "error"];
// Costes fuera por defecto (decisión 2026-11-19); mismo flag que CONFIG.costs en
// los mods de API — los mods no comparten carpeta, así que se duplica (como brand.js).
// Cuando haya configuración en Ajustes, esto será ese valor.
const COSTS = false;
const LOGO_H = 16; // isotype height

// A control inside the draggable bar: its presses are its own, not the window's.
/**
 * Mode (Sistema / Claro / Oscuro): bond-app's `appearance` in settings.json — "light",
 * "dark", or absent for the system's — written live, keeping the rest of the file. The bond
 * layout pairs bond-light and bond-dark ({light, dark}), so the mode picks the half.
 */
export function withAppearance(text, mode) {
  let conf = {};
  try {
    conf = text ? JSON.parse(text) : {};
  } catch {
    return null; // a settings.json we can't read is not ours to rewrite
  }
  if (!conf || typeof conf !== "object" || Array.isArray(conf)) return null;
  const next = { ...conf };
  if (mode === "light" || mode === "dark") next.appearance = mode;
  else delete next.appearance;
  return JSON.stringify(next, null, 2) + "\n";
}

/** The mode in effect: "light", "dark" or "system" (no appearance set). */
export function currentMode(conf) {
  const a = conf?.appearance;
  return a === "light" || a === "dark" ? a : "system";
}

/**
 * The installed theme that is showing (bond-app does not name it): the one whose background,
 * foreground and accent are the window's. Null when none matches (colors overridden).
 */
export function activeTheme(list, colors) {
  const keys = ["background", "foreground", "accent"];
  const hit = (list ?? []).find((th) => keys.every((k) => String(th?.colors?.[k] ?? "").toLowerCase() === String(colors?.[k] ?? "").toLowerCase()));
  return hit ? hit.name : null;
}

/** Write the mode into settings.json (awaitable from inside a task). */
async function writeAppearance(mode) {
  const path = `${appHome()}/settings.json`;
  try {
    const text = await readTextFile(path);
    const next = withAppearance(text, mode);
    if (next === null) throw new Error(tr("bond-titlebar.error.settings_json"));
    await writeTextFile(path, next, text);
  } catch (e) {
    notify({ title: tr("bond-titlebar.error.mode"), body: String(e?.message ?? e), level: "error" });
  }
}

function setAppearance(cx, mode) {
  cx.spawn(async () => writeAppearance(mode));
}

/**
 * The appearance a theme sets when picked: a pair (Bond's light and dark) follows the system,
 * a light theme keeps Bond light and a dark one keeps it dark, whatever the system shows.
 */
export function appearanceFor(card) {
  if (card?.both) return "system";
  return card?.light ? "light" : "dark";
}

/**
 * A theme for this layout: app.theme sets the half of its lightness (a dark theme, the dark
 * half). «bond» puts bond's pair back. bond-app keeps the choice on the layout. With `mode`
 * (appearanceFor), the appearance follows it, so the theme picked is the one that shows.
 */
function useTheme(name, cx, mode) {
  try {
    if (name === "bond") {
      run("app.theme", { name: "bond-light" });
      run("app.theme", { name: "bond-dark" });
    } else {
      run("app.theme", { name });
    }
    if (cx && mode) setAppearance(cx, mode);
  } catch (e) {
    notify({ title: tr("bond-titlebar.error.theme"), body: String(e?.message ?? e), level: "error" });
  }
}


// ---- «Tema»: terminal color schemes from terminalcolors.com --------------------------

/** The source of the themes to download in «Tema». Its themes are downloaded when the person picks one, not shipped. */
export const TERMINALCOLORS = "https://terminalcolors.com";

/** The terminalcolors.com grid of «Tema»: [slug, family, variant] (slug = <family>-<variant> on the site). */
export const THEME_PICKS = [
  ["catppuccin-mocha", "Catppuccin", "Mocha"], ["catppuccin-latte", "Catppuccin", "Latte"],
  ["dracula-default", "Dracula", ""], ["gruvbox-dark", "Gruvbox", "Dark"],
  ["nord-default", "Nord", ""], ["tokyo-night-default", "Tokyo Night", ""],
  ["rose-pine-default", "Rosé Pine", ""], ["rose-pine-dawn", "Rosé Pine", "Dawn"],
  ["kanagawa-wave", "Kanagawa", "Wave"], ["solarized-dark", "Solarized", "Dark"],
  ["solarized-light", "Solarized", "Light"], ["one-dark", "One", "Dark"],
  ["everforest-dark", "Everforest", "Dark"],
];

/** A terminalcolors.com theme link (…/themes/<family>/<variant>/) → its slug, or null. */
export function themeSlugFromUrl(url) {
  const m = /^https:\/\/(?:www\.)?terminalcolors\.com\/themes\/([a-z0-9-]+)\/([a-z0-9-]+)\/?(?:[?#].*)?$/.exec(String(url ?? "").trim());
  return m ? `${m[1]}-${m[2]}` : null;
}

/** Where its Alacritty file is (it has every color a bond-app theme needs). */
export function themeDownloadUrl(slug) {
  return `${TERMINALCOLORS}/downloads/alacritty/${slug}.toml`;
}

/**
 * An Alacritty color scheme → a bond-app theme ({background, foreground, selection, cursor,
 * ansi[16]}; bond-app derives the panel colors). Null when a color is missing or malformed.
 */
export function themeFromAlacritty(text) {
  const sections = {};
  let current = null;
  for (const raw of String(text ?? "").split("\n")) {
    const line = raw.replace(/#(?![0-9a-fA-F]{6}\b).*$/, "").trim();
    const sec = /^\[([a-z.]+)\]$/.exec(line);
    if (sec) { current = sec[1]; sections[current] = sections[current] ?? {}; continue; }
    const kv = /^([a-z_]+)\s*=\s*["']?(#[0-9a-fA-F]{6})["']?$/.exec(line);
    if (kv && current) sections[current][kv[1]] = kv[2].toLowerCase();
  }
  const primary = sections["colors.primary"] ?? {};
  const normal = sections["colors.normal"] ?? {};
  const bright = sections["colors.bright"] ?? {};
  const names = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
  const ansi = [...names.map((n) => normal[n]), ...names.map((n) => bright[n])];
  if (!primary.background || !primary.foreground || ansi.some((c) => !c)) return null;
  return {
    background: primary.background,
    foreground: primary.foreground,
    selection: sections["colors.selection"]?.background ?? ansi[8],
    cursor: sections["colors.cursor"]?.cursor ?? primary.foreground,
    ansi,
  };
}

/** A light background (its relative luminance), for the Claros / Oscuros filter. */
export function isLightTheme(th) {
  const hex = String(th?.background ?? "").replace("#", "");
  if (hex.length !== 6) return false;
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.5;
}

function own(el) {
  return el
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
    .on_mouse_down("right", (_e, cx) => cx.stop_propagation());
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

const FILTER_KEY = "bond.board.filter";

export default class BondTitlebar extends View {
  init(_props, cx) {
    // The «⋯» menu opens this mod again as a popup (props.view = "menu").
    this.view = props()?.view ?? "bar";
    this.handle = cx.focus_handle();
    if (this.view === "menu") return;
    if (this.view === "themes") {
      this.initThemes(cx);
      return;
    }
    const filter = shared(FILTER_KEY) ?? {};
    const initialSearch = String(filter.text ?? shared("bond.search") ?? "");
    this.search = InputState.new({ value: initialSearch, placeholder: tr("bond-titlebar.search") });
    this.search.on("change", (_e, cx) => {
      const val = this.search.value();
      setShared("bond.search", val);
      setShared(FILTER_KEY, { ...(shared(FILTER_KEY) ?? {}), text: val });
      cx.notify();
    });
    this.seenStats = null;
    cx.timer.every(1000, (cx) => {
      const stats = shared("bond.board_stats");
      let dirty = false;
      if (stats !== this.seenStats) {
        this.seenStats = stats;
        dirty = true;
      }
      const currentSearch = (shared(FILTER_KEY) ?? {}).text ?? shared("bond.search");
      if (currentSearch !== undefined && currentSearch !== this.search.value()) {
        this.search.set_value(String(currentSearch ?? ""));
        dirty = true;
      }
      if (dirty) cx.notify();
    });
  }

  windowButton(id, icon, command, danger) {
    const t = theme();
    return own(
      div().id(id).flex_none().w(28).h(24).rounded(UI.radius).flex().items_center().justify_center()
        .text_color(t.muted).cursor_pointer()
        .hover((s) => s.bg(danger ? t.blocked : t.hover).text_color(danger ? t.solid_foreground : t.foreground))
        .on_click(() => run(command))
        .child(svg(`${ICONS}/${icon}.svg`).size(14)),
    );
  }

  /** Settings opens the Ajustes dialog (a modal, not a block of the layout any more). */
  settingsButton() {
    const t = theme();
    return own(
      h_flex().id("bt-settings").flex_none().h(26).px(8).gap(5).rounded(UI.radius).items_center().cursor_pointer()
        .text_size(UI.text.small).font_family(UI.fontSans).font_medium()
        .bg(t.raised).text_color(t.muted).border_1().border_color(t.border)
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click(() => openOverlay(settingsOverlay()))
        .child(svg(`${ICONS}/settings.svg`).size(13))
        .child(tr("bond-titlebar.settings")),
    );
  }

  panelButton(id, icon, label, node) {
    const t = theme();
    const n = findNode(layout(), node);
    const shown = Boolean(n) && !n.hidden;
    return own(
      h_flex().id(id).flex_none().h(26).px(8).gap(5).rounded(UI.radius).items_center().cursor_pointer()
        .text_size(UI.text.small).font_family(UI.fontSans).font_medium()
        .bg(shown ? t.selected : t.raised)
        .text_color(shown ? t.foreground : t.muted)
        .border_1().border_color(shown ? t.accent : t.border)
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_click(() => run("layout.toggle", { id: node }))
        .child(svg(`${ICONS}/${icon}.svg`).size(13))
        .child(label),
    );
  }

  /** The «⋯» menu: what hangs from the title bar besides tickets (hub, catalog, look). */
  renderMenu() {
    const t = theme();
    const p = props() ?? {};
    const active = activeTheme(themes() ?? [], t);
    const close = () => closeOverlay(p.overlay);
    const head = (text) => div().px(10).pt(8).pb(3).text_size(UI.text.tiny).font_semibold().text_color(t.dim).child(text);
    const item = (id, icon, label, enabled, action, hint) => h_flex().id(id).w_full().h(30).px(10).gap(10).items_center().rounded(UI.radius)
      .text_size(UI.text.small).text_color(enabled ? t.foreground : t.dim)
      .when(enabled, (el) => el.cursor_pointer().hover((st) => st.bg(t.hover)).on_click((_e, cx) => { cx.stop_propagation(); action(cx); }))
      .child(svg(icon).size(15).flex_none().text_color(enabled ? t.muted : t.dim))
      .child(div().flex_1().min_w(0).truncate().child(label))
      .when(Boolean(hint), (el) => el.child(div().flex_none().px(6).rounded(UI.radius).bg(t.raised).text_size(UI.text.tiny).text_color(t.dim).child(hint)));
    return v_flex_menu(t, this.handle, (e, cx) => { if (e.key === "escape") { close(); cx.stop_propagation(); } })
      .child(item("menu-dockerless", "icons/shell.svg", tr("bond-titlebar.menu.dockerless"), true, () => {
        close();
        openOverlay({ mod: "bond-board", kind: "dialog", modal: true, width: 540, height: 390, props: { view: "create-dockerless" } });
      }))
      .child(item("menu-hubs", `${ICONS}/hubs.svg`, tr("bond-titlebar.menu.hub"), true, () => { close(); openOverlay(hubNewOverlay()); }))
      .child(item("menu-catalogs", `${ICONS}/catalogs.svg`, tr("bond-titlebar.menu.catalog"), true, () => { close(); openOverlay(catalogNewOverlay()); }))
      .child(item("menu-theme", `${ICONS}/palette.svg`, tr("bond-titlebar.menu.theme"), true, () => {
        close();
        openOverlay({ mod: "bond-titlebar", kind: "dialog", modal: true, width: 780, height: 0.88, props: { view: "themes", before: active ?? "bond", beforeMode: currentMode(settings()) } });
      }));
  }

  // ---- «Tema»: mode and themes -------------------------------------------------------------------

  initThemes(cx) {
    this.th = { previews: {}, failed: {}, filter: "all", picked: null, busy: false, error: null, offline: false };
    // The cards show each theme's real colors: its file (~2 KB) is fetched when the dialog opens.
    for (const [slug] of THEME_PICKS) {
      cx.spawn(async (cx) => {
        try {
          const preview = await this.fetchTheme(slug);
          this.th.previews[slug] = preview;
        } catch {
          this.th.failed[slug] = true;
          if (Object.keys(this.th.failed).length === THEME_PICKS.length) this.th.offline = true;
        }
        cx.notify();
      });
    }
  }

  async fetchTheme(slug) {
    if (!/^[a-z0-9-]{1,80}$/.test(slug)) throw new Error(tr("bond-titlebar.error.bad_theme"));
    const res = await fetch(themeDownloadUrl(slug));
    if (!res.ok) throw new Error(tr("bond-titlebar.error.download", { status: res.status }));
    const theme = themeFromAlacritty(await res.text());
    if (!theme) throw new Error(tr("bond-titlebar.error.colors"));
    return theme;
  }

  /** Save the theme in bond-app's themes/ (replacing an earlier import) and show it now. */
  pickTheme(slug, cx) {
    const th = this.th;
    if (th.busy) return;
    th.busy = true;
    th.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const theme = th.previews[slug] ?? (await this.fetchTheme(slug));
        th.previews[slug] = theme;
        const path = `${appHome()}/themes/${slug}.json`;
        const before = await readTextFile(path).catch(() => null);
        await writeTextFile(path, JSON.stringify(theme, null, 2) + "\n", before ?? null);
        const mode = appearanceFor({ light: isLightTheme(theme) });
        useTheme(slug);
        await writeAppearance(mode);
        th.picked = slug;
        th.mode = mode;
      } catch (e) {
        th.error = tr("bond-titlebar.error.use", { theme: slug, error: String(e?.message ?? e) });
      }
      th.busy = false;
      cx.notify();
    });
  }

  /** «Cancelar»: the theme and the mode from before the dialog; «Usar» keeps the picked one. */
  closeThemes(keep, cx) {
    const p = props() ?? {};
    if (!keep && this.th?.picked) useTheme(p.before ?? "bond", cx, p.beforeMode ?? "system");
    closeOverlay(p.overlay);
  }

  renderThemes() {
    const t = theme();
    const th = this.th;
    const mode = th.mode ?? currentMode(settings());
    const installed = (themes() ?? []).slice().sort((a, b) => a.name.localeCompare(b.name));
    const activeName = activeTheme(installed, t);
    const pretty = new Map(THEME_PICKS.map(([slug, family, variant]) => [slug, variant ? `${family} ${variant}` : family]));
    const fromColors = (c) => ({ background: c?.background, foreground: c?.foreground, ansi: [0, 1, 2, 3, 4, 5, 6, 7].map((i) => c?.[`ansi${i}`]).filter(Boolean) });
    const bondDark = installed.find((x) => x.name === "bond-dark");
    // One grid: bond's pair, the installed themes, and the known ones still to download.
    const cards = [
      { id: "bond", label: "bond", light: false, both: true, preview: bondDark ? fromColors(bondDark.colors) : null,
        on: !activeName || activeName === "bond-light" || activeName === "bond-dark", pick: (cx) => { th.mode = appearanceFor({ both: true }); useTheme("bond", cx, th.mode); th.picked = "bond"; cx.notify(); } },
      ...installed.filter((x) => x.name !== "bond-light" && x.name !== "bond-dark").map((x) => ({
        id: x.name, label: pretty.get(x.name) ?? x.name, light: Boolean(x.light), preview: fromColors(x.colors),
        on: activeName === x.name, pick: (cx) => { th.mode = appearanceFor({ light: Boolean(x.light) }); useTheme(x.name, cx, th.mode); th.picked = x.name; cx.notify(); },
      })),
      ...THEME_PICKS.filter(([slug]) => !installed.some((x) => x.name === slug)).map(([slug]) => ({
        id: slug, label: pretty.get(slug), light: th.previews[slug] ? isLightTheme(th.previews[slug]) : false, preview: th.previews[slug] ?? null,
        loading: !th.previews[slug] && !th.failed[slug], offline: Boolean(th.failed[slug]),
        on: th.picked === slug, pick: (cx) => this.pickTheme(slug, cx),
      })),
    ].filter((c) => th.filter === "all" || c.both || (th.filter === "light") === c.light);
    const card = (c) => v_flex().id(`theme-${c.id}`).w(168).gap(6).p(6).rounded(UI.radius).border_1()
      .border_color(c.on ? t.accent : t.border).bg(t.surface).cursor_pointer().hover((st) => st.border_color(t.accent))
      .on_click((_e, cx) => c.pick(cx))
      .child(v_flex().h(60).p(8).gap(6).rounded(UI.radius).bg(c.preview?.background ?? t.raised)
        .child(div().text_size(UI.text.small).font_family("JetBrains Mono").text_color(c.preview?.foreground ?? t.dim)
          .child(c.preview ? "$ bond team" : c.offline ? tr("bond-titlebar.themes.offline") : tr("bond-titlebar.themes.loading")))
        .child(h_flex().gap(2).children((c.preview?.ansi ?? []).slice(0, 8).map((col, i) => div().id(`sw-${c.id}-${i}`).w(14).h(10).rounded(2).bg(col)))))
      .child(h_flex().gap(4).items_center()
        .child(div().flex_1().min_w(0).text_size(UI.text.small).font_semibold().text_color(t.foreground).truncate().child(c.label))
        .child(div().flex_none().text_size(UI.text.tiny).text_color(t.dim).child(c.both ? tr("bond-titlebar.themes.both") : c.light ? tr("bond-titlebar.themes.light") : tr("bond-titlebar.themes.dark")))
        .when(c.on, (el) => el.child(div().flex_none().text_size(UI.text.tiny).text_color(t.accent).child("✓"))));
    const seg = (id, label, value) => h_flex().id(id).flex_1().h(26).items_center().justify_center().rounded(UI.radius)
      .text_size(UI.text.small).font_semibold().cursor_pointer()
      .bg(mode === value ? t.selected : t.raised).text_color(mode === value ? t.foreground : t.dim)
      .border_1().border_color(mode === value ? t.accent : t.raised)
      .hover((st) => st.text_color(t.foreground))
      .on_click((_e, cx) => { th.mode = value; setAppearance(cx, value); cx.notify(); })
      .child(label);
    const chip = (id, label, value) => h_flex().id(id).h(24).px(10).items_center().rounded(UI.radius).border_1()
      .border_color(th.filter === value ? t.accent : t.input).bg(th.filter === value ? t.selected : t.surface).text_size(UI.text.small)
      .text_color(th.filter === value ? t.foreground : t.muted).cursor_pointer().hover((st) => st.bg(t.hover))
      .on_click((_e, cx) => { th.filter = value; cx.notify(); }).child(label);
    const button = (id, text, primary, action) => h_flex().id(id).h(28).px(14).items_center().rounded(UI.radius)
      .text_size(UI.text.small).font_semibold().border_1()
      .border_color(primary ? t.solid : t.border).bg(primary ? t.solid : t.surface).text_color(primary ? t.solid_foreground : t.foreground)
      .cursor_pointer().hover((st) => st.opacity(0.85)).on_click((_e, cx) => action(cx)).child(text);
    const heading = (text) => div().text_size(UI.text.small).font_semibold().text_color(t.muted).child(text);
    return v_flex().id("bond-themes").track_focus(this.handle)
      .on_key_down((e, cx) => { if (e.key === "escape") { this.closeThemes(false, cx); cx.stop_propagation(); } })
      .size_full().p(18).gap(10).bg(t.popover).text_color(t.foreground).font_family(UI.fontSans)
      .child(h_flex().w_full().items_center()
        .child(div().flex_1().text_size(16).font_semibold().child(tr("bond-titlebar.themes.title")))
        .child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .child(heading(tr("bond-titlebar.mode.title")))
      .child(h_flex().id("theme-mode").w(360).p(2).gap(2).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border)
        .child(seg("mode-system", tr("bond-titlebar.mode.system"), "system"))
        .child(seg("mode-light", tr("bond-titlebar.mode.light"), "light"))
        .child(seg("mode-dark", tr("bond-titlebar.mode.dark"), "dark")))
      .child(h_flex().w_full().items_center().pt(6)
        .child(div().flex_1().child(heading(tr("bond-titlebar.themes.heading"))))
        .child(h_flex().flex_none().gap(6)
          .child(chip("themes-all", tr("bond-titlebar.filter.all"), "all"))
          .child(chip("themes-dark", tr("bond-titlebar.filter.dark"), "dark"))
          .child(chip("themes-light", tr("bond-titlebar.filter.light"), "light"))))
      .child(div().text_size(UI.text.tiny).text_color(t.dim)
        .child(tr("bond-titlebar.themes.help")))
      .child(div().id("themes-scroll").flex_1().min_h(0).overflow_y_scrollbar()
        .child(h_flex().flex_wrap().gap(8).children(cards.map(card))))
      .when(Boolean(th.error), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(th.error)))
      .child(h_flex().w_full().gap(8).justify_end()
        .child(button("themes-cancel", tr("bond-titlebar.themes.cancel"), false, (cx) => this.closeThemes(false, cx)))
        .child(button("themes-use", tr("bond-titlebar.themes.use"), true, (cx) => this.closeThemes(true, cx))));
  }

  render() {
    if (this.view === "menu") return this.renderMenu();
    if (this.view === "themes") return this.renderThemes();
    const t = theme();
    const w = win() ?? { platform: null, buttons: false, maximized: false, active: true };
    const mac = w.platform === "macos";
    const l = logo(t);
    const wordH = LOGO_H * 0.8;

    const stats = shared("bond.board_stats") ?? null;
    // Sin una carga exitosa no hay estadísticas: «—», nunca ceros que parecen reales
    // (decisión 2026-11-19).
    const hasStats = Boolean(stats);
    const totalTickets = Number(stats?.total ?? 0);
    const counts = stats?.counts ?? { ready: 0, running: 0, waiting: 0, finished: 0, error: 0 };
    const costText = `$${Number(stats?.cost ?? 0).toFixed(2)}`;
    const budgetText = `/ $${Number(stats?.budget ?? 0).toFixed(2)}`;
    // One chip per state with its name (no bare dots): a click filters the board to that
    // column (shared FILTER_KEY.column), a second click clears it. Error only when it has some.
    const filter = shared(FILTER_KEY) ?? {};
    const countsBlock = hasStats
      ? h_flex().gap(2).items_center()
          .children(COUNT_CHIPS.filter((id) => id !== "error" || counts.error > 0).map((id) => {
            const n = Number(counts[id] ?? 0);
            const on = filter.column === id;
            const color = stateColor(t, id);
            return own(h_flex().id(`count-${id}`).h(20).px(6).gap(4).items_center().rounded(UI.radius).cursor_pointer()
              .bg(on ? t.selected : t.raised).border_1().border_color(on ? color : t.raised)
              .hover((s) => s.bg(t.hover))
              .tooltip(on ? tr("bond-titlebar.filter.clear") : tr(`bond-titlebar.only.${id}`))
              .on_click((_e, cx) => {
                setShared(FILTER_KEY, { ...(shared(FILTER_KEY) ?? {}), column: on ? null : id });
                cx.notify();
              })
              .child(div().size(6).rounded(3).flex_none().bg(n > 0 ? color : t.dim))
              .child(div().text_color(n > 0 ? t.foreground : t.dim).child(tr(`bond-titlebar.count.${id}`, { count: n }))));
          }))
      : div().px(2).text_color(t.dim).child("—");

    return h_flex().id("bond-titlebar").size_full().items_center().bg(t.chrome).px(10).gap(8)
      .border_b(1).border_color(t.border).font_family("JetBrains Mono")
      .when(mac, (el) => el.pl(80))
      // Left: Brand Logo + version chip
      .child(
        h_flex().id("bond-logo").flex_none().items_center().gap(7).opacity(w.active ? 1 : 0.7)
          .child(image(l.isotype).w(LOGO_H * l.isotypeRatio).h(LOGO_H).flex_none())
          .child(image(l.wordmark).w(wordH * l.wordmarkRatio).h(wordH).flex_none())
          .child(div().px(5).py(1).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border)
            .text_size(UI.text.tiny).font_family("JetBrains Mono").font_medium().text_color(t.accent).child(`v${VERSION}`))
      )
      .child(div().flex_1())
      // Center: Global Metrics Banner
      .child(
        h_flex().id("bond-metrics-banner").flex_none().items_center().gap(8).px(10).h(28).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border)
          .font_family("JetBrains Mono").text_size(UI.text.small)
          .child(
            h_flex().gap(3).items_center()
              .child(div().text_color(t.muted).child(tr("bond-titlebar.board")))
              .child(hasStats
                ? div().font_bold().font_family(UI.fontSans).text_color(t.foreground).child(tr("bond-titlebar.tickets", { count: totalTickets }))
                : div().font_bold().font_family(UI.fontSans).text_color(t.dim).child("—"))
          )
          .child(div().text_color(t.border).child("|"))
          .child(countsBlock)
          // Gasto fuera por defecto (CONFIG.costs): el orquestador registra costes,
          // pero la UI no los muestra hasta que una configuración lo active.
          .when(COSTS, (el) => el
            .child(div().text_color(t.border).child("|"))
            .child(
              h_flex().gap(3).items_center()
                .child(div().text_color(t.muted).child(tr("bond-titlebar.cost")))
                .child(hasStats
                  ? h_flex().gap(3).items_center()
                    .child(div().font_semibold().text_color(t.working).child(costText))
                    .child(div().text_color(t.dim).text_size(UI.text.tiny).child(budgetText))
                  : div().text_color(t.dim).child("—"))
            ))
      )
      .child(div().flex_1())
      // Right: Search, Nuevo Ticket, Theme Switcher & Settings
      .child(
        h_flex().flex_none().items_center().gap(6)
          // Search box
          .child(
            own(
              div().child(
                Input.new(this.search).w(180).h(26).px(8).rounded(UI.radius).border_1().border_color(t.border)
                  .bg(t.raised).text_size(UI.text.small).font_family("JetBrains Mono")
              )
            )
          )
          // + Nuevo Ticket (blue/sky primary button)
          .child(
            own(
              h_flex().id("btn-new-ticket").h(26).px(10).items_center().gap(4).rounded(UI.radius).border_1()
                .border_color(t.solid).bg(t.solid).text_color(t.solid_foreground)
                .text_size(UI.text.small).font_family(UI.fontSans).font_semibold()
                .cursor_pointer().hover((s) => s.opacity(0.85))
                .on_click(() => {
                  openOverlay(createOverlay());
                })
                .child(tr("bond-titlebar.new_ticket"))
            )
          )
          // The «⋯» menu (was the sun): new hub, new catalog, mode and theme.
          .child(
            own(
              div().id("btn-menu").size(26).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border)
                .flex().items_center().justify_center().cursor_pointer()
                .hover((s) => s.bg(t.hover))
                .tooltip(tr("bond-titlebar.menu.tooltip"))
                .on_click(() => openOverlay({ mod: "bond-titlebar", kind: "popup", width: 240, height: 136, props: { view: "menu" } }))
                .child(svg(`${ICONS}/menu.svg`).size(14).text_color(t.muted))
            )
          )
          // Settings button
          .child(this.settingsButton())
          // Agentes button (keeps layout.toggle agents)
          .child(this.panelButton("bt-agents", "agents", tr("bond-titlebar.agents"), "agents"))
      )
      // Window buttons
      .when(Boolean(w.buttons), (el) => el.child(
        h_flex().flex_none().gap(4).pl(6)
          .child(this.windowButton("bt-min", "min", "window.minimize", false))
          .child(this.windowButton("bt-max", w.maximized ? "restore" : "max", "window.maximize", false))
          .child(this.windowButton("bt-close", "close", "window.close", true)),
      ));
  }
}

/** The menu's frame: a focusable column (Esc closes it). */
function v_flex_menu(t, handle, onKey) {
  return v_flex().id("bond-menu").track_focus(handle).on_key_down(onKey)
    .size_full().p(4).gap(1).bg(t.popover).text_color(t.foreground).font_family(UI.fontSans);
}
