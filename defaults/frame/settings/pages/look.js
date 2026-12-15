import { div, svg, image } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, Popup } from "gpui-base";
import { run, theme, themes, fonts, settings, layout, layoutOptions, unavailableLayoutOptions, layouts, shared, appHome, readTextFile, pickFiles, writeTextFile } from "herdr";
import { starterTheme, themeFile } from "./theme-import.js";

const I = (name) => `frame/settings/${name}.svg`;

const LOOKS = { megamind: "Megamind", main: "Herdr", terminals: "Terminals", win98: "Herdr 98" };
const WALLPAPERS = ["Dusk", "Relief", "Obsidian", "Dunes", "Copper", "Silk", "Iris", "Terraces", "Boreal", "Petals", "Filament"];
const wallpaper = id => `mods/mm-desk/${id === "dusk" ? "" : "wallpapers/"}${id}.webp`;
const APPEARANCES = [
  [null, "System"],
  ["light", "Light"],
  ["dark", "Dark"],
];

// What the app uses when settings.json names no font (settings.rs).
const DEFAULT_FONT = "JetBrains Mono";
const DEFAULT_UI_FONT = "Geist";

export const lookPage = {
  initLook() {
    this.deskColor = InputState.new({ placeholder: "#RRGGBB" });
    this.deskColor.on("submit", (_e, cx) => this.applyDeskColor(cx));
    this.filter = "";
    this.previews = Object.create(null);
    this.previewsOf = "";
    this.layoutTitles = Object.create(null);
    this.fontInput = InputState.new({ placeholder: "Type to search fonts" });
    this.fontInput.on("change", (_e, cx) => { this.filter = this.fontInput.value(); cx.notify(); });
  },

  // Each layout file may name itself and a picture of itself.
  loadPreviews(names, cx) {
    const key = names.join("\n");
    this.previewsOf = key;
    cx.spawn(async (cx) => {
      const previews = Object.create(null);
      const titles = Object.create(null);
      for (const name of names) {
        try {
          const { title, preview } = JSON.parse((await readTextFile(`${appHome()}/layouts/${name}.json`)) ?? "{}");
          if (typeof preview === "string" && preview) previews[name] = preview;
          if (typeof title === "string" && title.trim()) titles[name] = title.trim();
        } catch {}
      }
      if (this.previewsOf !== key) return;
      this.previews = previews;
      this.layoutTitles = titles;
      cx.notify();
    });
  },

  preview(t, name) {
    const row = () => div().flex().flex_row();
    const col = () => div().flex().flex_col();
    const term = (bg = t.background, edge = t.border) => div().flex_1().rounded(2).bg(bg).border_1().border_color(edge);
    const line = (w, c = t.dim) => div().h(3).w(w).flex_none().rounded(2).bg(c);
    const lines = (n, c) => col().gap(4).p(5).children([...Array(n)].map((_, i) => line(i % 2 ? 22 : 32, c)));
    const frame = (el) => el.size_full().rounded(6).overflow_hidden().border_1().border_color(t.border).bg(t.surface);
    if (name === "main")
      return frame(row()).bg(t.chrome)
        .child(col().w(36).child(lines(4)))
        .child(col().flex_1().min_w(0).pr(5).pb(6)
          .child(row().h(14).items_end().gap(4).pl(8)
            .child(div().w(24).h(10).rounded_t(3).bg(t.background))
            .child(line(14).self_center()))
          .child(row().flex_1().rounded(3).overflow_hidden().bg(t.background)
            .child(col().flex_1().border_r(1).border_color(t.border).child(lines(2)))
            .child(col().flex_1().child(lines(2)))));
    if (name === "terminals") {
      const card = () => col().flex_1().rounded(4).border_1().border_color("#2c2f34").bg("#17191c").child(row().h(7).px(3).items_center().border_b(1).border_color("#25282c").child(line(14, "#5d6168")));
      return frame(col())
        .bg("#131619")
        .p(4)
        .gap(4)
        .child(row().h(10).gap(3).p(1).rounded(4).bg("#1d1f22").child(div().w(30).rounded(3).bg("#34373c").border_1().border_color("#4a4d53")).child(div().w(30)))
        .child(row().flex_1().gap(4).child(card()).child(card()));
    }
    // A layout of the person's own: a plain frame.
    return frame(col()).child(row().h(11).border_b(1).border_color(t.border)).child(row().flex_1().p(4).child(term()));
  },

  pickerTile(t, selected) {
    return v_flex().gap(4).p(3).rounded(8).border_2()
      .border_color(selected ? t.accent : "#00000000")
      .cursor_pointer()
      .hover((s) => s.bg(t.controlHover));
  },

  layoutTitle(name) {
    return this.layoutTitles?.[name] || (Object.hasOwn(LOOKS, name) ? LOOKS[name] : name);
  },

  layoutThumbnail(t, name, height) {
    const preview = this.previews[name];
    return div().w_full().h(height).overflow_hidden()
      .child(preview ? image(preview).w_full().h(height).rounded(6).border_1().border_color(t.border) : this.preview(t, name));
  },

  layoutTile(t, name, selected, title) {
    return this.pickerTile(t, selected)
      .id(`st-l-${name}`)
      .role("button")
      .accessibility_label(selected ? `${title}, in use` : title)
      .tooltip(title)
      .on_click((_e, cx) => {
        run("layout.switch", { name });
        cx.notify();
      });
  },

  layoutPicker(t, cx) {
    const current = shared("layout") ?? "main";
    // Shipped looks in the welcome's order, then the person's own; new files show up by themselves.
    const shipped = Object.keys(LOOKS);
    const rank = (n) => (shipped.includes(n) ? shipped.indexOf(n) : shipped.length);
    const names = [...layouts()].sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
    const details = names.includes(current) ? names : [...names, current];
    if (details.join("\n") !== this.previewsOf) this.loadPreviews(details, cx);
    const others = names.filter((name) => name !== current);
    const title = layout()?.title?.trim() || this.layoutTitle(current);
    const options = this.layoutOptionRows(t);
    const active = h_flex().w_full().px(16).py(14).gap(16).items_center().flex_wrap()
      .child(this.layoutTile(t, current, true, title).w(162).max_w_full().child(this.layoutThumbnail(t, current, 86)))
      .child(v_flex().flex_grow(1).flex_basis(125).min_w(0).gap(5)
        .child(h_flex().items_center().flex_wrap().gap(8)
          .child(div().text_size(15).font_semibold().text_color(t.foreground).child(title))
          .child(div().px(7).py(2).rounded(6).bg(t.control).text_size(11).font_medium().text_color(t.accent).child("In use")))
        .when(!options, (el) => el.child(div().text_size(12).text_color(t.muted).child("This layout has no options."))));
    return v_flex().w_full().gap(20)
      .child(this.group(t, "Layout", options ? [active, options] : [active]))
      .when(others.length > 0, (el) => el.child(v_flex().w_full()
        .child(this.heading(t, "Other layouts", others.length))
        .child(h_flex().w_full().flex_wrap().gap(6)
          .children(others.map((name) => {
            const title = this.layoutTitle(name);
            return this.layoutTile(t, name, false, title)
              .w(98)
              .max_w_full()
              .child(this.layoutThumbnail(t, name, 50))
              .child(div().w_full().truncate().text_size(12).text_color(t.muted).child(title));
          })))));
  },

  // The Images mode (formerly Dusk) leaves the desk's saved background unmasked.
  // Re-read after the native picker: focus, layout and pane sizes may have changed.
  setDeskImage(path, cx) {
    if (shared("layout") !== "megamind" || layoutOptions().desk_background !== "dusk") return;
    const tree = layout();
    const desk = tree?.children?.find(n => n.id === "desk");
    if (!desk) return;
    desk.background = { image: path, fit: "cover" };
    run("layout.set", { layout: tree });
    this.wallpaperError = null;
    cx.notify();
  },

  pickDeskImage(cx) {
    if (this.pickingWallpaper) return;
    this.pickingWallpaper = true;
    cx.spawn(async cx => {
      try {
        const [path] = await pickFiles({ prompt: "Choose wallpaper" }) ?? [];
        if (!path) return;
        if (!/\.(png|jpe?g|webp)$/i.test(path)) throw Error("Choose a PNG, JPEG or WebP image.");
        this.setDeskImage(path, cx);
      } catch (e) {
        this.wallpaperError = String(e?.message ?? e);
      } finally {
        this.pickingWallpaper = false;
        cx.notify();
      }
    });
  },

  wallpaperRow(t, path) {
    const current = WALLPAPERS.find(label => wallpaper(label.toLowerCase()) === path) ?? path?.split(/[\\/]/).pop();
    return v_flex().w_full().px(14).py(10).gap(6)
      .child(h_flex().w_full().items_center().gap(8)
        .child(div().flex_1().min_w(0).truncate().text_size(13).text_color(t.foreground).child(current || "Wallpaper"))
        .child(this.button(t, "st-wallpaper-file", "Choose file…", (_e, cx) => this.pickDeskImage(cx))))
      .child(h_flex().w_full().flex_wrap().gap(3).children(WALLPAPERS.map(label => {
        const id = label.toLowerCase(), src = wallpaper(id), selected = src === path;
        return this.pickerTile(t, selected).id(`st-wallpaper-${id}`).w(78).role("button")
          .accessibility_label(label).aria_selected(selected).tooltip(label)
          .on_click((_e, cx) => this.setDeskImage(src, cx))
          .child(image(`mods/mm-desk/wallpapers/${id}-sm.webp`).w(68).h(42).rounded(4));
      })))
      .child(this.wallpaperError ? this.notice(t, this.wallpaperError)
        : div().text_size(11.5).text_color(t.muted).child("PNG, JPEG or WebP. Keep your file in place; it isn't copied."));
  },

  applyDeskColor(cx) {
    const color = this.deskColor.value().trim();
    this.change(p => {
      if (!/^#[0-9a-f]{6}$/i.test(color)) throw Error("Use #RRGGBB, for example #343850.");
      if (p.colors !== undefined && (!p.colors || typeof p.colors !== "object" || Array.isArray(p.colors))) throw Error("colors must be an object");
      p.colors = { ...p.colors, mm_desk: color };
    }, cx, "desk-color");
  },

  deskColorRow(t) {
    const color = this.person.colors?.mm_desk ?? t.accent;
    return this.row(t, "Custom color", color, h_flex().items_center().gap(8)
      .child(div().size(18).rounded(4).bg(color).border_1().border_color(t.border))
      .child(Input.new(this.deskColor).w(104).h(30).px(8).rounded(6).bg(t.rail).text_color(t.foreground))
      .child(this.button(t, "st-desk-apply", "Apply", (_e, cx) => this.applyDeskColor(cx))), "desk-color");
  },

  layoutOptionRows(t) {
    const shown = layout();
    const unavailable = unavailableLayoutOptions();
    const entries = Object.entries(shown?.options ?? {}).filter(([, option]) => option.kind === "switch" || option.kind === "choice");
    if (!entries.length) return null;

    const name = shared("layout");
    const title = shown.title?.trim() || this.layoutTitle(name);
    const active = layoutOptions();
    const change = (key, edit, cx) => this.change((p) => {
      const layouts = p.layouts;
      const previous = layouts && Object.hasOwn(layouts, name) ? layouts[name] : undefined;
      const ensureMap = (object, path) => {
        if (object !== undefined && (!object || typeof object !== "object" || Array.isArray(object)))
          throw new Error(`${path} must be an object`);
      };
      ensureMap(layouts, "layouts");
      ensureMap(previous, `layouts.${name}`);
      const saved = previous && Object.hasOwn(previous, key) ? previous[key] : undefined;
      const value = edit(saved);
      // Supply the named color with the first Custom pick, in the same settings write.
      if (name === "megamind" && key === "desk_background" && value === "custom" && !p.colors?.mm_desk) {
        ensureMap(p.colors, "colors");
        p.colors = { ...p.colors, mm_desk: t.accent.slice(0, 7) };
      }
      p.layouts = { ...layouts, [name]: { ...previous, [key]: value } };
    }, cx, `layout:${name}:${key}`);

    return v_flex()
      .w_full()
      .child(h_flex().px(16).pt(10).gap(8).flex_wrap().items_center()
        .child(div().text_size(12).font_medium().text_color(t.muted).child(`${title} options`))
        .child(div().text_size(12).text_color(t.muted).child("Only affects this layout.")))
      .child(this.rows(t, entries.flatMap(([key, option]) => {
        const id = `st-opt-${key}`;
        const value = Object.hasOwn(active, key) ? active[key] : option.default;
        const availability = Object.hasOwn(unavailable, key) ? unavailable[key] : null;
        const blocked = availability?.blocked ?? {};
        const missing = [...new Set(Object.values(blocked).flat())].join(", ");
        const description = [option.description, missing && `Requires mod: ${missing}.`].filter(Boolean).join(" ");
        const isSwitch = option.kind === "switch";
        const choose = (value, cx) => change(key, () => isSwitch ? value === "on" : value, cx);
        if (isSwitch && !availability) {
          const control = this.toggle(t, id, value, (_e, cx) => change(key, (saved) => !(typeof saved === "boolean" ? saved : option.default), cx));
          return this.row(t, option.label, description, control, `layout:${name}:${key}`);
        }
        const choices = isSwitch ? [{ value: "off", label: "Off" }, { value: "on", label: "On" }] : option.choices;
        const control = this.layoutOptionPicker(t, id, choices, availability ? availability.active : value, choose, blocked);
        const row = this.row(t, option.label, description, control, `layout:${name}:${key}`);
        if (name === "megamind" && key === "desk_background") {
          if (value === "custom") return [row, this.deskColorRow(t)];
          if (value === "dusk") return [row, this.wallpaperRow(t, shown.children?.find(n => n.id === "desk")?.background?.image)];
        }
        return row;
      })));
  },

  layoutOptionPicker(t, id, choices, selected, choose, blocked) {
    return h_flex()
      .max_w(256)
      .flex_wrap()
      .p(2)
      .gap(2)
      .rounded(8)
      .border_1()
      .border_color(t.subtleBorder)
      .bg(t.rail)
      .children(
        choices.map(({ value, label }, index) => {
          const enabled = !Object.hasOwn(blocked, value);
          return div()
            .id(`${id}-${index}`)
            .max_w(240)
            .truncate()
            .tooltip(label)
            .px(12)
            .py(4)
            .rounded(6)
            .text_size(13)
            .when(selected === value, (el) => el.bg(t.control).text_color(t.foreground).border_1().border_color(t.border))
            .when(selected !== value, (el) => el.text_color(enabled ? t.muted : t.dim))
            .when(enabled, (el) => el.cursor_pointer()
              .hover((s) => s.bg(t.controlHover).text_color(t.foreground))
              .on_click((_e, cx) => choose(value, cx)))
            .child(label);
        }),
      );
  },


  appearancePicker(t) {
    return this.segmented(t, "st-ap", APPEARANCES, this.person.appearance ?? null, (value, cx) =>
      this.change((p) => {
        if (value === null) delete p.appearance;
        else p.appearance = value;
      }, cx, "appearance"),
    );
  },

  importTheme(cx) {
    if (this.importing) return;
    this.importing = true;
    cx.spawn(async (cx) => {
      try {
        const [path] = await pickFiles({ prompt: "Import a Megamind theme (.json)" }) ?? [];
        if (!path) return;
        const file = themeFile(path, await readTextFile(path), [...layouts(), ...themes().map(t => t.name)]);
        await writeTextFile(`${appHome()}/themes/${file.name}.json`, file.text, null);
        this.importNote = `Imported ${file.name}. Select it above to use it.`;
      } catch (e) {
        this.importNote = String(e?.message ?? e);
      } finally {
        this.importing = false;
        cx.notify();
      }
    });
  },

  themePicker(t, light) {
    const s = settings();
    const current = light ? s.theme_light : s.theme_dark;
    return h_flex()
      .max_w_full()
      .flex_wrap()
      .gap(6)
      .children(
        // A theme named like a layout (themes/win98.json) is that layout's own.
        themes()
          .filter((x) => Boolean(x.light) === light && (x.name === shared("layout") || !layouts().includes(x.name)))
          .map(({ name, colors: c }) => {
          const on = name === current;
          const label = name.replace(/[-_]+/g, " ").replace(/(^|\s)\p{L}/gu, (initial) => initial.toUpperCase()).replace(/^Mm /, "MM ");
          const dot = (color) => div().w(6).h(6).rounded(3).bg(color);
          return this.pickerTile(t, on)
            .id(`st-t-${name}`)
            .role("button")
            .accessibility_label(label)
            .aria_selected(on)
            .tooltip(label)
            .w(name.startsWith("mm-") || name.startsWith("megamind-") ? 114 : 90)
            .on_click((_e, cx) => {
              run("app.theme", { name });
              cx.notify();
            })
            .child(
              v_flex()
                .h(30)
                .w_full()
                .p(5)
                .justify_end()
                .gap(3)
                .rounded(6)
                .border_1()
                .border_color(t.border)
                .bg(c.background)
                .child(div().h(3).w(36).rounded(2).bg(c.terminal_foreground))
                .child(h_flex().gap(4).child(dot(c.accent)).child(dot(c.ansi1)).child(dot(c.ansi2)).child(dot(c.ansi3)).child(dot(c.ansi5))),
            )
            .child(
              div().w_full().truncate().text_center().text_size(11).text_color(on ? t.foreground : t.muted).child(label),
            );
        }),
      );
  },

  // The font in use, written in itself; a click opens the list.
  fontButton(t, which, family, def) {
    const open = this.picking === which;
    const trigger = div()
      .id(`st-f-${which}`)
      .w(200)
      .max_w_full()
      .px(12)
      .py(6)
      .rounded(7)
      .border_1()
      .border_color(open ? t.accent : t.border)
      .bg(t.control)
      .cursor_pointer()
      .hover((s) => s.bg(t.controlHover))
      .on_click((_e, cx) => {
        this.picking = open ? null : which;
        this.filter = "";
        this.fontInput.set_value("");
        if (this.picking) this.fontInput.focus();
        else this.handle.focus();
        cx.notify();
      })
      .child(div().font_family(family).text_size(13.5).text_color(t.foreground).child(family));
    return Popup.new(`st-fp-${which}`, trigger)
      .when(open, (el) => el.content(this.fontList(t, which, def)));
  },

  fontList(t, which, def) {
    const q = this.filter.toLowerCase();
    const matches = fonts().filter((f) => f.toLowerCase().includes(q)).slice(0, 200);
    const choose = (name, cx) => {
      this.change((p) => {
        if (name === null) delete p[which];
        else p[which] = name;
      }, cx, which);
      this.picking = null;
      this.handle.focus();
      cx.notify();
    };
    const item = (id, label, family, onClick) =>
      div()
        .id(id)
        .px(10)
        .py(5)
        .rounded(6)
        .cursor_pointer()
        .hover((s) => s.bg(t.rowHover))
        .on_click(onClick)
        .child(div().font_family(family).text_size(13.5).text_color(t.foreground).child(label));
    return v_flex()
      .id(`st-font-list-${which}`)
      .w(360)
      .on_mouse_down_out((_e, cx) => {
        this.picking = null;
        this.handle.focus();
        cx.notify();
      })
      .rounded(8)
      .border_1()
      .border_color(t.border)
      .bg(t.card)
      // Let the child's native scroll run before stopping the page's wheel event.
      .on_scroll_wheel((_e, cx) => cx.stop_propagation())
      .child(
        div()
          .px(12)
          .py(8)
          .border_b(1)
          .border_color(t.border)
          .text_size(13)
          .child(Input.new(this.fontInput).h(28).text_color(t.foreground)),
      )
      .child(
        div()
          .id(`st-fl-${which}`)
          .h(200)
          .p(4)
          .overflow_y_scrollbar()
          .when(!q, (el) => el.child(item(`st-fd-${which}`, `Default (${def})`, def, (_e, cx) => choose(null, cx))))
          .children(matches.map((f, i) => item(`st-fi-${which}-${i}`, f, f, (_e, cx) => choose(f, cx)))),
      );
  },

  look(t, cx) {
    const s = settings();
    const p = this.person;
    const override = "This layout overrides your saved value.";
    // Numbers come back from the host as 32-bit floats: 1.1 reads as 1.100000023841858.
    const same = (a, b) => (typeof a === "number" && typeof b === "number" ? Math.abs(a - b) < 1e-4 : a === b);
    const own = (key, composed, def) => !same(p[key] ?? def, composed);
    const size = (key, value, d, cx) => this.change((q) => (q[key] = Math.max(8, Math.min(32, (q[key] ?? value) + d))), cx, key);
    const step = (key, value, d, lo, hi, cx) => this.change((q) => (q[key] = Math.round(Math.max(lo, Math.min(hi, (q[key] ?? value) + d)) * 100) / 100), cx, key);
    const fontRow = (which, sizeKey, title, family, def, sizeNow) =>
      this.row(
        t,
        title,
        own(which, family, def) || (sizeKey && own(sizeKey, sizeNow, 14)) ? override : null,
        h_flex()
          .max_w_full()
          .flex_wrap()
          .gap(8)
          .items_center()
          .child(this.fontButton(t, which, p[which] ?? def, def))
          // The panels' text follows zoom: they size their rows to it.
          .when(Boolean(sizeKey), (el) => el.child(this.stepper(t, `st-${sizeKey}`, `${Math.round(fontSize)}`, (_e, cx) => size(sizeKey, fontSize, -1, cx), (_e, cx) => size(sizeKey, fontSize, 1, cx))))
          .when(Boolean(sizeKey && this.settingsErrors?.[sizeKey]), el => el.child(this.notice(t, this.settingsErrors[sizeKey]))),
        which,
      );
    const fontSize = p.font_size ?? 14;
    const fontWeight = p.font_weight ?? 500;
    const typography = [
      this.row(
        t,
        "Zoom",
        "Everything: terminals, panels, text.",
        h_flex()
          .gap(8)
          .items_center()
          .child(this.stepper(t, "st-zoom", `${Math.round(s.zoom * 100)}%`, () => run("app.zoom_out"), () => run("app.zoom_in")))
          .child(this.button(t, "st-zoom-reset", "Reset", () => run("app.zoom_reset"))),
      ),
      fontRow("font", "font_size", "Terminal font", s.font_family, DEFAULT_FONT, s.font_size),
      this.row(
        t,
        "Terminal font weight",
        own("font_weight", s.font_weight, 500) ? override : `Bold text is ${s.font_weight_bold ?? 700} (font_weight_bold in settings.json).`,
        this.stepper(t, "st-font_weight", `${fontWeight}`, (_e, cx) => step("font_weight", fontWeight, -100, 100, 900, cx), (_e, cx) => step("font_weight", fontWeight, 100, 100, 900, cx)),
        "font_weight",
      ),
      ...[
        ["terminal_line_height", "Terminal line height", 0.8, 2, 0.1],
        ["terminal_cell_width", "Terminal cell width", 0.8, 2, 0.05],
        ["terminal_scroll_speed", "Terminal scroll speed", 0.1, 5, 0.1],
      ].map(([key, title, min, max, step]) => {
        const by = (d) => (_e, cx) => this.change((q) => (q[key] = Math.max(min, Math.min(max, Math.round(Math.round(((q[key] ?? 1) + d) / step) * step * 100) / 100))), cx, key);
        return this.row(
          t, title,
          own(key, s[key], 1) ? override : null,
          this.stepper(t, `st-${key}`, `${Math.round((p[key] ?? 1) * 100)}%`, by(-step), by(step)),
          key,
        );
      }),
      fontRow("ui_font", null, "Interface font", s.ui_font_family, DEFAULT_UI_FONT),
    ];
    return v_flex()
      .w_full()
      .gap(20)
      .child(this.layoutPicker(t, cx))
      .child(this.group(t, "Appearance", [
        this.row(t, "Color mode", "Applies across layouts.", this.appearancePicker(t), "appearance"),
      ]))
      .child(this.group(t, "Theme", [
        this.row(t, "Dark", null, this.themePicker(t, false)),
        this.row(t, "Light", null, this.themePicker(t, true)),
        this.row(t, "Custom theme", this.importNote ?? "Add your own or a downloaded theme file.",
          h_flex().gap(6).flex_wrap()
            .child(this.button(t, "st-theme-copy", "Copy template", (_e, cx) => {
              cx.write_to_clipboard(starterTheme(theme()));
              this.importNote = "Copied the current palette. Edit it, save as a new .json file, then import it.";
              cx.notify();
            }))
            .child(this.button(t, "st-theme-import", "Import JSON…", (_e, cx) => this.importTheme(cx)))),
      ], "For the layout you're in: each layout keeps its own light and dark theme."))
      .child(this.group(t, "Size and fonts", typography));
  },
};
