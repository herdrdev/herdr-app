// First-run welcome over the live app; records finished/skipped in frame.welcomed.
// Bond's tour: the board and its runs, the runner image (built here, early, because it
// takes minutes), the terminals that outlive the window, and how to make Bond yours.
// The board's setup (agent accounts, GitHub, integrations) waits until this closes.

import { View, div, svg, image } from "gpui-kit";
import { v_flex, h_flex, Scrollbar } from "gpui-base";
import { run, theme, themes, props, closeOverlay, setShared, home, appHome, readTextFile, writeTextFile, settings, keys, window, language, t as tr } from "herdr";
import { THEME_PICKS, themeDownloadUrl, themeFromAlacritty, isLightTheme, activeTheme, appearanceFor } from "./themes.js";

const I = (name) => `frame/welcome/${name}.svg`;
const W = (name) => `mods/workspace-chrome/${name}.svg`;
const PAGES = 3;
// The languages Bond speaks, each by its own name (not translated).
const LANGUAGES = [
  ["en", "English"],
  ["es", "Español"],
];
const SETUP = "npx -y @bond-labs-hq/bond-orchestrator@latest setup";
// The agents a runner image can carry (bond-orchestrator's SETUP_AGENTS), in its order.
const AGENTS = [
  ["pi", "pi"],
  ["claude", "Claude Code"],
  ["codex", "Codex"],
  ["copilot", "GitHub Copilot"],
  ["agy", "Antigravity"],
];

// bond-orchestrator's local API, as the bond-* mods reach it (their config.js and api.js:
// a frame mod can't import them). The token is read from its 0600 file when needed.
const API = "http://127.0.0.1:6969/api/v1";

async function api(path, opts = {}) {
  const token = ((await readTextFile(`${home()}/.bond-app/token`)) ?? "").trim();
  if (!token) throw new Error(tr("frame-welcome.error.no_token"));
  const headers = { Authorization: `Bearer ${token}`, "Accept-Language": language() };
  const init = { method: opts.method || "GET", headers };
  if (opts.body !== undefined) {
    headers["Content-Type"] = "application/json";
    init.body = JSON.stringify(opts.body);
  }
  const res = await fetch(`${API}${path}`, init);
  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {}
  if (!res.ok) throw new Error((data && data.error) || `HTTP ${res.status}`);
  return data;
}

/** Bond's isotype that suits theme `t` (the dark version on dark bars), and its width per height. */
function logo(t) {
  const c = String(t.chrome ?? t.background ?? "#ffffff").replace("#", "");
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(c.slice(i, i + 2), 16) / 255 || 0);
  return { path: I(0.2126 * r + 0.7152 * g + 0.0722 * b < 0.4 ? "bond-dark" : "bond-light"), ratio: 415 / 312 };
}

function formatShortcut(keys, mac) {
  const labels = mac
    ? { control: "⌃", alt: "⌥", shift: "⇧", platform: "⌘", function: "Fn" }
    : { control: "Ctrl", alt: "Alt", shift: "⇧", platform: "Super", function: "Fn" };
  const modifier = new Map([
    ["ctrl", "control"], ["alt", "alt"], ["shift", "shift"], ["fn", "function"],
    ["cmd", "platform"], ["super", "platform"], ["win", "platform"],
    ["secondary", mac ? "platform" : "control"],
  ]);
  const keyLabels = new Map([...Object.entries(labels), ["escape", "Esc"], ["pageup", "Page Up"], ["pagedown", "Page Down"]]);
  const lowerAscii = text => text.replace(/[A-Z]/g, letter => letter.toLowerCase());

  return (keys ?? "").split(/\p{White_Space}+/u).filter(Boolean).map(stroke => {
    const parts = stroke.split("-");
    const held = new Set();
    let key;
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const lower = lowerAscii(part);
      const mod = modifier.get(lower);
      if (mod) {
        held.add(mod);
      } else if (i === parts.length - 1) {
        if (/^[A-Z]$/.test(part)) held.add("shift");
        key = lower;
      } else if (parts[i + 1] === "" && stroke.endsWith("-")) {
        key = "-";
        break;
      } else if (parts[i + 1].length > 1 && parts[i + 1].startsWith(">")) {
        key = part;
        i++;
      } else {
        return stroke;
      }
    }
    // A modifier-only stroke presses the first held key in GPUI's priority order.
    if (key === undefined) {
      key = ["shift", "control", "alt", "platform", "function"].find(mod => held.has(mod));
      if (key === undefined) return stroke;
      held.delete(key);
    }
    const first = [...key][0] ?? "";
    const label = keyLabels.get(key) ?? first.toUpperCase() + key.slice(first.length);
    return [...Object.keys(labels).filter(mod => held.has(mod)).map(mod => labels[mod]), label].join(mac ? "" : " ");
  }).join(", ");
}

function bound(action) {
  const k = keys().find((b) => b.section === "global" && b.action === action);
  return formatShortcut(k?.keys, window()?.platform === "macos");
}

export default class Welcome extends View {
  init(_props, cx) {
    this.page = 1;
    this.copied = null;
    this.appearance = null;
    // The orchestrator, as last seen: null until asked, then "ok" or "down".
    this.orch = null;
    this.setup = null; // GET /setup: the agent selection and the image it has
    this.rebuild = null; // GET /system/rebuild: the build in flight, or how the last one ended
    this.agents = null; // the agents picked here (null: not touched, follow the setup)
    this.starting = false;
    this.startedAt = 0;
    // «Your Bond»: the themes to download show their colors once that page opens.
    this.th = { previews: {}, failed: {}, loading: false, busy: false, error: null };
    this.error = null;
    this.handle = cx.focus_handle();
    this.handle.focus();
    // It opens while the window is still starting, which takes the keyboard
    // back for its first pane: take it again once that's done.
    cx.timer.after(600, () => this.handle.focus());
    cx.spawn(async (cx) => {
      try {
        this.appearance = JSON.parse((await readTextFile(`${appHome()}/settings.json`)) ?? "{}").appearance ?? null;
      } catch {}
      await this.loadOrchestrator();
      cx.notify();
    });
    // While a build runs, or on the image page, follow it.
    cx.timer.every(2000, (cx) => {
      if (this.page !== 2 && !this.rebuild?.running && !this.starting) return;
      cx.spawn(async (cx) => {
        await this.loadOrchestrator();
        cx.notify();
      });
    });
  }

  async loadOrchestrator() {
    try {
      const [setup, rebuild] = await Promise.all([api("/setup"), api("/system/rebuild")]);
      this.setup = setup;
      this.rebuild = rebuild;
      this.orch = "ok";
      // A build started here: done starting once it shows as running or as ended after it.
      const ended = rebuild?.finished_at && Date.parse(rebuild.finished_at) >= (this.startedAt ?? 0);
      if (this.starting && (rebuild?.running || ended || Date.now() - this.startedAt > 30000)) this.starting = false;
    } catch {
      this.orch = "down";
    }
  }

  done(outcome) {
    setShared("frame.welcomed", outcome);
    closeOverlay(props().overlay);
  }

  start() {
    this.done("finished");
  }

  /** The agents ticked: the ones picked here, else the setup's selection, else the image's, else pi. */
  picked() {
    if (this.agents) return this.agents;
    const sel = this.setup?.agents_selected;
    if (Array.isArray(sel) && sel.length) return sel;
    const img = this.setup?.image?.agents;
    return Array.isArray(img) && img.length ? img : ["pi"];
  }

  toggleAgent(id, cx) {
    const now = this.picked();
    const next = now.includes(id) ? now.filter((a) => a !== id) : AGENTS.map(([a]) => a).filter((a) => a === id || now.includes(a));
    this.agents = next;
    this.error = null;
    cx.notify();
  }

  /** Save the selection and start the build; the timer follows it. The request lasts the
   *  whole build, so nothing waits on it: GET /system/rebuild says how it goes. */
  buildImage(cx) {
    const agents = this.picked();
    if (!agents.length) {
      this.error = tr("frame-welcome.error.pick_agent");
      cx.notify();
      return;
    }
    this.starting = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.setup = await api("/setup", { method: "PUT", body: { agents_selected: agents } });
        this.startedAt = Date.now();
        api("/system/rebuild", { method: "POST", body: { agents } }).catch((e) => {
          this.error = String(e?.message ?? e);
          this.starting = false;
        });
        // The timer sees the build start (or end) and clears `starting`.
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.starting = false;
      }
      cx.notify();
    });
  }

  /** Write `appearance` into settings.json (null: follow the system). Awaitable inside a task. */
  async saveAppearance(value) {
    this.appearance = value;
    await this.saveSetting("appearance", value);
  }

  /** Pick Bond's language: settings.json's `language`. Bond repaints every view in it. */
  pickLanguage(lang, cx) {
    this.lang = lang;
    cx.notify();
    cx.spawn(async (cx) => {
      await this.saveSetting("language", lang);
      cx.notify();
    });
  }

  /** Write one field into settings.json (null: remove it), keeping the rest. */
  async saveSetting(key, value) {
    const file = `${appHome()}/settings.json`;
    for (let i = 0; i < 3; i++) {
      const raw = await readTextFile(file);
      let p = {};
      try {
        p = raw ? JSON.parse(raw) : {};
      } catch {
        return;
      }
      if (value === null) delete p[key];
      else p[key] = value;
      try {
        await writeTextFile(file, JSON.stringify(p, null, 2) + "\n", raw);
        return;
      } catch {}
    }
  }

  // «Your Bond»: the themes ----------------------------------------------

  /** The downloadable themes' colors (~2 KB each), fetched when the page first shows. */
  loadThemes(cx) {
    if (this.th.loading) return;
    this.th.loading = true;
    for (const [slug] of THEME_PICKS) {
      if ((themes() ?? []).some((x) => x.name === slug)) continue;
      cx.spawn(async (cx) => {
        try {
          this.th.previews[slug] = await this.fetchTheme(slug);
        } catch {
          this.th.failed[slug] = true;
        }
        cx.notify();
      });
    }
  }

  async fetchTheme(slug) {
    if (!/^[a-z0-9-]{1,80}$/.test(slug)) throw new Error(tr("frame-welcome.theme.not_a_theme"));
    const res = await fetch(themeDownloadUrl(slug));
    if (!res.ok) throw new Error(tr("frame-welcome.theme.http", { status: res.status }));
    const theme = themeFromAlacritty(await res.text());
    if (!theme) throw new Error(tr("frame-welcome.theme.lacks_colors"));
    return theme;
  }

  /** Show a theme and set the appearance it calls for (a pair follows the system). A theme to
   *  download is saved in themes/ first, as the title bar's «Tema» does. */
  pickTheme(card, cx) {
    if (this.th.busy) return;
    this.th.busy = true;
    this.th.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        if (card.download) {
          const theme = this.th.previews[card.id] ?? (await this.fetchTheme(card.id));
          const path = `${appHome()}/themes/${card.id}.json`;
          const before = await readTextFile(path).catch(() => null);
          await writeTextFile(path, JSON.stringify(theme, null, 2) + "\n", before ?? null);
        }
        if (card.id === "bond") {
          run("app.theme", { name: "bond-light" });
          run("app.theme", { name: "bond-dark" });
        } else {
          run("app.theme", { name: card.id });
        }
        const mode = appearanceFor(card);
        await this.saveAppearance(mode === "system" ? null : mode);
        this.th.picked = card.id;
      } catch (e) {
        this.th.error = tr("frame-welcome.theme.error", { name: card.label, error: String(e?.message ?? e) });
      }
      this.th.busy = false;
      cx.notify();
    });
  }

  /** Bond's pair, the installed themes and the known ones still to download. */
  themeCards(t) {
    const installed = (themes() ?? []).slice().sort((a, b) => a.name.localeCompare(b.name));
    const active = activeTheme(installed, t);
    const pretty = new Map(THEME_PICKS.map(([slug, family, variant]) => [slug, variant ? `${family} ${variant}` : family]));
    const fromColors = (c) => ({ background: c?.background, foreground: c?.foreground, ansi: [0, 1, 2, 3, 4, 5, 6, 7].map((i) => c?.[`ansi${i}`]).filter(Boolean) });
    const bondDark = installed.find((x) => x.name === "bond-dark");
    const picked = this.th.picked;
    return [
      { id: "bond", label: "Bond", both: true, preview: bondDark ? fromColors(bondDark.colors) : null,
        on: picked ? picked === "bond" : !active || active === "bond-light" || active === "bond-dark" },
      ...installed.filter((x) => x.name !== "bond-light" && x.name !== "bond-dark").map((x) => ({
        id: x.name, label: pretty.get(x.name) ?? x.name, light: Boolean(x.light), preview: fromColors(x.colors),
        on: picked ? picked === x.name : active === x.name })),
      ...THEME_PICKS.filter(([slug]) => !installed.some((x) => x.name === slug)).map(([slug]) => ({
        id: slug, label: pretty.get(slug), download: true, light: this.th.previews[slug] ? isLightTheme(this.th.previews[slug]) : false,
        preview: this.th.previews[slug] ?? null, offline: Boolean(this.th.failed[slug]), on: picked === slug })),
    ];
  }

  themeCard(t, c) {
    const unavailable = c.download && !c.preview;
    return v_flex()
      .id(`w-theme-${c.id}`)
      .w(142)
      .gap(5)
      .p(5)
      .rounded(9)
      .border_1()
      .border_color(c.on ? t.accent : t.border)
      .bg(t.background)
      .when(!unavailable, (el) => el.cursor_pointer().hover((s) => s.border_color(t.accent)).on_click((_e, cx) => this.pickTheme(c, cx)))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .child(
        v_flex()
          .h(42)
          .p(7)
          .gap(5)
          .rounded(6)
          .bg(c.preview?.background ?? t.raised)
          .child(div().text_size(11).font_family("JetBrains Mono").text_color(c.preview?.foreground ?? t.dim).child(c.preview ? "$ bond" : c.offline ? tr("frame-welcome.theme.offline") : tr("frame-welcome.theme.loading")))
          .child(h_flex().gap(2).children((c.preview?.ansi ?? []).slice(1, 7).map((col, i) => div().id(`w-sw-${c.id}-${i}`).w(12).h(6).rounded(2).bg(col)))),
      )
      .child(
        h_flex()
          .gap(4)
          .items_center()
          .child(div().flex_1().min_w(0).truncate().text_size(12).font_medium().text_color(t.foreground).child(c.label))
          .child(div().flex_none().text_size(10.5).text_color(c.on ? t.accent : t.dim).child(c.on ? "\u2713" : tr(c.both ? "frame-welcome.theme.both" : c.light ? "frame-welcome.theme.light" : "frame-welcome.theme.dark"))),
      );
  }

  // Pieces -------------------------------------------------------------

  para(t, text) {
    return div().w_full().text_size(13).line_height("20px").text_color(t.muted).child(text);
  }

  title(t, text, sub) {
    return v_flex()
      .gap(6)
      .child(div().text_size(18).font_semibold().text_color(t.foreground).child(text))
      .when(Boolean(sub), (el) => el.child(this.para(t, sub)));
  }

  button(t, id, label, primary, onClick, icon) {
    return h_flex()
      .id(id)
      .h(34)
      .px(14)
      .gap(8)
      .items_center()
      .rounded(9)
      .cursor_pointer()
      .text_size(13)
      .font_medium()
      .when(primary, (el) => el.bg(t.solid).text_color(t.solid_foreground).hover((s) => s.opacity(0.88)))
      .when(!primary, (el) => el.text_color(t.muted).hover((s) => s.text_color(t.foreground).bg(t.hover)))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click(onClick)
      .child(label)
      .when(Boolean(icon), (el) => el.child(svg(I(icon)).size(14)));
  }

  sizeControl(t) {
    const step = (id, label, cmd) =>
      div()
        .id(id)
        .w(28)
        .h(26)
        .rounded(6)
        .flex()
        .items_center()
        .justify_center()
        .text_size(14)
        .text_color(t.muted)
        .cursor_pointer()
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .on_click(() => run(cmd))
        .child(label);
    return h_flex()
      .p(2)
      .gap(2)
      .items_center()
      .rounded(8)
      .border_1()
      .border_color(t.border)
      .bg(t.chrome)
      .child(step("w-zoom-out", "\u2212", "app.zoom_out"))
      .child(div().w(44).text_size(12.5).text_color(t.foreground).flex().justify_center().child(`${Math.round((settings().zoom ?? 1) * 100)}%`))
      .child(step("w-zoom-in", "+", "app.zoom_in"));
  }

  feature(t, icon, title, body) {
    return h_flex()
      .gap(12)
      .items_start()
      .child(div().flex_none().w(32).h(32).rounded(9).bg(t.raised).border_1().border_color(t.border).flex().items_center().justify_center().child(svg(I(icon)).size(16).text_color(t.accent)))
      .child(v_flex().flex_1().min_w(0).gap(3).child(div().text_size(13.5).font_semibold().text_color(t.foreground).child(title)).child(this.para(t, body)));
  }

  copyLine(t, text, id = "w-copy") {
    const copied = this.copied === id;
    return v_flex()
      .gap(10)
      .p(12)
      .rounded(10)
      .bg(t.background)
      .border_1()
      .border_color(t.input)
      .child(div().text_size(13).line_height("20px").text_color(t.foreground).child(text))
      .child(
        h_flex().child(
          div()
            .id(id)
            .px(12)
            .py(5)
            .rounded(7)
            .cursor_pointer()
            .text_size(12.5)
            .font_medium()
            .bg(copied ? t.ansi2 + "22" : t.raised)
            .text_color(copied ? t.ansi2 : t.foreground)
            .border_1()
            .border_color(t.border)
            .hover((s) => s.bg(t.hover))
            .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
            .on_click((_e, cx) => {
              cx.write_to_clipboard(text);
              this.copied = id;
              cx.notify();
            })
            .child(copied ? tr("frame-welcome.copy.copied") : tr("frame-welcome.copy.copy")),
        ),
      );
  }

  // Pieces only Bond's pages use ------------------------------------------

  orchestratorDown(t) {
    return v_flex()
      .gap(10)
      .p(14)
      .rounded(12)
      .border_1()
      .border_color(t.border)
      .bg(t.raised)
      .child(div().text_size(13.5).font_semibold().text_color(t.foreground).child(tr("frame-welcome.orch.down.title")))
      .child(this.para(t, tr("frame-welcome.orch.down.body", { url: API.replace("/api/v1", "") })))
      .child(this.copyLine(t, SETUP, "w-setup-copy"));
  }

  agentChip(t, id, label) {
    const on = this.picked().includes(id);
    return h_flex()
      .id(`w-agent-${id}`)
      .h(32)
      .px(12)
      .gap(8)
      .items_center()
      .rounded(8)
      .border_1()
      .border_color(on ? t.accent : t.input)
      .when(on, (el) => el.bg(t.accent + "10"))
      .cursor_pointer()
      .text_size(13)
      .text_color(on ? t.foreground : t.muted)
      .hover((s) => s.border_color(on ? t.accent : t.ring))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => this.toggleAgent(id, cx))
      .when(on, (el) => el.child(svg(I("check")).size(13).text_color(t.accent)))
      .child(label);
  }

  /** What the image is doing: building, failed, ready, or not there yet. */
  imageState(t) {
    const rb = this.rebuild ?? {};
    const img = this.setup?.image ?? {};
    const box = (color, title, body) =>
      v_flex()
        .id("w-image-state")
        .gap(4)
        .p(12)
        .rounded(10)
        .bg(t.raised)
        .border_1()
        .border_color(color)
        .child(div().text_size(13).font_semibold().text_color(t.foreground).child(title))
        .when(Boolean(body), (el) => el.child(this.para(t, body)));
    if (rb.running || this.starting) {
      const step = rb.total ? tr("frame-welcome.image.step", { step: rb.step, total: rb.total }) : tr("frame-welcome.image.starting");
      return box(t.accent, tr("frame-welcome.image.building.title", { step }), tr("frame-welcome.image.building.body", { detail: rb.detail ?? "" }).trim());
    }
    if (rb.ok === false) return box(t.blocked, tr("frame-welcome.image.failed.title"), tr("frame-welcome.image.failed.body", { error: String(rb.error ?? "").slice(0, 200) }).trim());
    const want = this.picked();
    const has = Array.isArray(img.agents) ? img.agents : [];
    if (img.present && want.every((a) => has.includes(a))) {
      return box(t.ansi2, tr("frame-welcome.image.ready.title"), tr("frame-welcome.image.ready.body", { agents: has.join(", ") }));
    }
    if (img.present) return box(t.border, tr("frame-welcome.image.lacks.title"), tr("frame-welcome.image.lacks.body", { agents: has.join(", ") || tr("frame-welcome.image.none") }));
    return box(t.border, tr("frame-welcome.image.missing.title"), tr("frame-welcome.image.missing.body"));
  }

  // Pages ---------------------------------------------------------------

  /** English or Español: the one Bond shows is ticked. */
  languagePicker(t) {
    const current = this.lang ?? language();
    const option = (id, label) => {
      const on = current === id;
      return h_flex()
        .id(`w-lang-${id}`)
        .h(28)
        .px(12)
        .gap(6)
        .items_center()
        .rounded(7)
        .border_1()
        .border_color(on ? t.accent : t.input)
        .when(on, (el) => el.bg(t.accent + "10"))
        .cursor_pointer()
        .text_size(12.5)
        .text_color(on ? t.foreground : t.muted)
        .hover((s) => s.border_color(on ? t.accent : t.ring))
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .on_click((_e, cx) => this.pickLanguage(id, cx))
        .when(on, (el) => el.child(svg(I("check")).size(12).text_color(t.accent)))
        .child(label);
    };
    return h_flex()
      .id("w-lang")
      .gap(10)
      .items_center()
      .child(div().text_size(13).font_semibold().text_color(t.foreground).child(tr("frame-welcome.language")))
      .child(h_flex().gap(6).children(LANGUAGES.map(([id, label]) => option(id, label))));
  }

  pageOne(t) {
    return v_flex()
      .gap(18)
      .child(this.languagePicker(t))
      .child(this.title(t, tr("frame-welcome.page1.title"), tr("frame-welcome.page1.sub")))
      .child(this.feature(t, "layers", tr("frame-welcome.page1.board.title"), tr("frame-welcome.page1.board.body")))
      .child(this.feature(t, "terminal", tr("frame-welcome.page1.console.title"), tr("frame-welcome.page1.console.body")))
      .child(this.feature(t, "bot", tr("frame-welcome.page1.agents.title"), tr("frame-welcome.page1.agents.body")))
      .when(this.orch === "down", (el) => el.child(this.orchestratorDown(t)));
  }

  pageTwo(t) {
    const down = this.orch === "down";
    const busy = this.starting || Boolean(this.rebuild?.running);
    return v_flex()
      .gap(16)
      .child(this.title(t, tr("frame-welcome.page2.title"), tr("frame-welcome.page2.sub")))
      .when(down, (el) => el.child(this.orchestratorDown(t)))
      .when(!down, (el) =>
        el
          .child(div().text_size(13).text_color(t.muted).child(tr("frame-welcome.page2.agents")))
          .child(h_flex().flex_wrap().gap(8).children(AGENTS.map(([id, label]) => this.agentChip(t, id, label))))
          .child(this.orch === null ? this.para(t, tr("frame-welcome.page2.asking")) : this.imageState(t))
          .when(Boolean(this.error), (el) => el.child(div().text_size(12.5).text_color(t.blocked).child(this.error)))
          .child(
            h_flex().when(!busy && this.orch === "ok", (el) =>
              el.child(this.button(t, "w-build", tr(this.setup?.image?.present ? "frame-welcome.page2.build_again" : "frame-welcome.page2.build"), true, (_e, cx) => this.buildImage(cx))),
            ),
          )
          .child(this.para(t, tr("frame-welcome.page2.docker"))),
      );
  }

  pageThree(t) {
    const pal = bound("app.palette");
    return v_flex()
      .gap(16)
      .child(this.title(t, tr("frame-welcome.page3.title"), tr("frame-welcome.page3.sub")))
      .child(div().text_size(13).font_semibold().text_color(t.foreground).child(tr("frame-welcome.page3.theme")))
      .child(this.para(t, tr("frame-welcome.page3.theme_help")))
      .child(h_flex().flex_wrap().gap(8).children(this.themeCards(t).map((c) => this.themeCard(t, c))))
      .when(Boolean(this.th.error), (el) => el.child(div().text_size(12.5).text_color(t.blocked).child(this.th.error)))
      .child(h_flex().gap(10).items_center().child(div().w(84).text_size(13).font_semibold().text_color(t.foreground).child(tr("frame-welcome.page3.size"))).child(this.sizeControl(t)))
      .child(div().h(1).bg(t.border))
      .child(this.feature(t, "bot", tr("frame-welcome.page3.keep.title"), tr("frame-welcome.page3.keep.body")))
      .when(Boolean(pal), (el) =>
        el.child(
          h_flex()
            .gap(12)
            .items_center()
            .p(12)
            .rounded(10)
            .border_1()
            .border_color(t.accent)
            .bg(t.accent + "10")
            .child(div().flex_none().px(8).py(3).rounded(6).border_1().border_color(t.border).bg(t.raised).text_size(13).font_semibold().text_color(t.foreground).child(pal))
            .child(
              v_flex()
                .flex_1()
                .min_w(0)
                .gap(2)
                .child(div().text_size(13.5).font_semibold().text_color(t.foreground).child(tr("frame-welcome.page3.key.title")))
                .child(this.para(t, tr("frame-welcome.page3.key.body"))),
            ),
        ),
      );
  }

  render() {
    const t = theme();
    const go = (page, cx) => {
      this.page = Math.max(1, Math.min(PAGES, page));
      if (this.page === 3) this.loadThemes(cx);
      cx.notify();
    };
    const dots = h_flex()
      .gap(5)
      .children([...Array(PAGES)].map((_, i) => i + 1).map((p) => div().w(p === this.page ? 16 : 6).h(6).rounded(3).bg(p === this.page ? t.foreground : t.input)));
    return v_flex()
      .id("welcome")
      .track_focus(this.handle)
      .size_full()
      .bg(t.popover)
      .on_key_down((e, cx) => {
        const k = e.key;
        const m = e.modifiers;
        if (k === "escape") return this.done("skipped");
        if (m.control || m.alt || m.platform) return;
        if (k === "enter" || k === "right") {
          if (this.page === PAGES) return k === "enter" ? this.start() : undefined;
          go(this.page + 1, cx);
        } else if (k === "left") go(this.page - 1, cx);
        else return;
        cx.stop_propagation();
      })
      .child(
        h_flex()
          .flex_none()
          .h(52)
          // Only the header drags the window, and only it shows the grab hand.
          .cursor_grab()
          .pl(20)
          .pr(12)
          .gap(10)
          .items_center()
          .border_b(1)
          .border_color(t.border)
          .child(image(logo(t).path).w(22 * logo(t).ratio).h(22).flex_none())
          .child(div().text_size(14).font_semibold().text_color(t.foreground).child(tr("frame-welcome.header.title")))
          .child(div().flex_1())
          .child(div().text_size(11.5).text_color(t.dim).child(tr("frame-welcome.header.drag")))
          .child(
            div()
              .id("w-close")
              .w(26)
              .h(26)
              .rounded(7)
              .flex()
              .items_center()
              .justify_center()
              .text_color(t.muted)
              .cursor_pointer()
              .hover((s) => s.bg(t.hover).text_color(t.foreground))
              .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
              .on_click(() => this.done("skipped"))
              .child(svg(W("x")).size(14)),
          ),
      )
      // A bar that always shows: a page taller than the window should look it.
      .child(
        div()
          .relative()
          .flex_1()
          .min_h(0)
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .child(
            div()
              .id("w-body")
              .size_full()
              .overflow_y_scroll()
              // Padding inside, not on the scroll area: there it counts as
              // content and a page that fits still shows a bar.
              .child(div().px(22).pt(22).pb(20).child([this.pageOne, this.pageTwo, this.pageThree][this.page - 1].call(this, t))),
          )
          .child(Scrollbar.vertical("w-body").mode("always").absolute().inset_0()),
      )
      .child(
        h_flex()
          .flex_none()
          .px(16)
          .py(12)
          .gap(6)
          .items_center()
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .border_t(1)
          .border_color(t.border)
          .child(div().pl(6).child(dots))
          .child(div().flex_1())
          .when(this.page > 1, (el) => el.child(this.button(t, "w-back", tr("frame-welcome.nav.back"), false, (_e, cx) => go(this.page - 1, cx))))
          .child(
            this.page < PAGES
              ? this.button(t, "w-next", tr("frame-welcome.nav.next"), true, (_e, cx) => go(this.page + 1, cx), "arrow-right")
              : this.button(t, "w-start", tr("frame-welcome.nav.start"), true, () => this.start(), "arrow-right"),
          ),
      );
  }
}
