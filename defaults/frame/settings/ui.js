import { div, svg } from "gpui-kit";
import { v_flex, h_flex, Slider, SliderTrack, SliderIndicator, SliderThumb } from "gpui-base";

export const MONO = "JetBrains Mono";

function rgb(hex) {
  const value = hex.slice(1, 7);
  return [0, 2, 4].map(offset => parseInt(value.slice(offset, offset + 2), 16));
}

function mix(from, to, amount) {
  const end = rgb(to);
  return "#" + rgb(from).map((value, i) =>
    Math.round(value + (end[i] - value) * amount).toString(16).padStart(2, "0")
  ).join("");
}

function luminance(color) {
  const [r, g, b] = rgb(color).map(value => {
    const channel = value / 255;
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a, b) {
  const light = Math.max(a, b);
  const dark = Math.min(a, b);
  return (light + 0.05) / (dark + 0.05);
}

// Keep the surface and text colors in sync with machine-add, which loads separately.
export function palette(t) {
  // Some layouts use a terminal background that cannot carry chrome text.
  const foregroundLuminance = luminance(t.foreground);
  const base = [t.background, t.popover, t.surface].find(color =>
    color && contrast(foregroundLuminance, luminance(color)) >= 4.5
  ) ?? t.background;
  const dark = luminance(base) < 0.179;
  const tintInk = contrast(foregroundLuminance, luminance(base)) >= 4.5
    ? t.foreground : dark ? "#ffffff" : "#000000";
  const tint = amount => mix(base, tintInk, amount);
  const canvas = dark ? base : tint(0.033);
  const card = dark ? tint(0.055) : base;
  const canvasLuminance = luminance(canvas);
  const cardLuminance = luminance(card);
  const ink = cardLuminance < 0.179 ? "#ffffff" : "#000000";
  const readable = color => {
    if (!color) return ink;
    for (let step = 0; step < 10; step++) {
      const candidate = step === 0 ? color : mix(color, ink, step / 10);
      const light = luminance(candidate);
      if (contrast(light, canvasLuminance) >= 4.5 && contrast(light, cardLuminance) >= 4.5) return candidate;
    }
    return ink;
  };
  const foreground = readable(t.foreground);
  const muted = readable(t.muted);
  const dim = readable(tint(dark ? 0.55 : 0.61));
  const danger = readable(t.blocked);
  const control = tint(dark ? 0.11 : 0.055);
  const controlHover = tint(dark ? 0.17 : 0.095);
  const rail = dark ? mix(base, "#000000", 0.18) : mix(tint(0.045), "#b8ad9b", 0.04);
  return {
    rail, canvas, card, control, controlHover, foreground, muted, dim, danger,
    border: tint(dark ? 0.13 : 0.15),
    subtleBorder: tint(dark ? 0.08 : 0.10),
    navActive: dark ? tint(0.11) : card,
    rowHover: tint(dark ? 0.085 : 0.035),
    navHover: tint(dark ? 0.065 : 0.08),
    switchOff: tint(dark ? 0.2 : 0.32),
    switchOffHover: tint(dark ? 0.25 : 0.37),
    dangerFill: mix(t.blocked, "#000000", 0.38),
  };
}

export const ui = {
  notice(t, message) {
    return div().text_size(12.5).text_color(t.danger).child(message);
  },

  confirmStrip(t, id, message, cancel, confirm) {
    return h_flex().id(id).w_full().gap(12).justify_between().items_center().flex_wrap()
      .child(message ? div().flex_grow(1).flex_basis(185).min_w(0)
        .text_size(12).line_height("17px").text_color(t.muted).child(message) : div().flex_grow(1))
      .child(h_flex().flex_none().gap(8).items_center()
        .child(this.button(t, id + "-cancel", "Cancel", cancel))
        .child(this.button(t, id + "-confirm", "Confirm", confirm, "confirm")));
  },

  heading(t, title, hint) {
    return h_flex().items_center().justify_between().gap(8).flex_wrap().px(2).pb(6)
      .child(div().text_size(12).line_height("16px").font_medium().text_color(t.dim).child(title))
      .when(hint !== undefined, el => el.child(div().text_size(11.5).text_color(t.dim).child(String(hint))));
  },

  caption(t, text) {
    return div().px(2).pt(8).text_size(12).line_height("17px").text_color(t.muted).child(text);
  },

  rows(t, rows) {
    return v_flex().w_full().children(rows.map((row, i) => i ? row.border_t(1).border_color(t.subtleBorder) : row));
  },

  card(t, rows) {
    return this.rows(t, rows).rounded(8).border_1().border_color(t.subtleBorder).bg(t.card);
  },

  group(t, title, rows, caption, hint) {
    return v_flex().w_full()
      .child(this.heading(t, title, hint))
      .child(this.card(t, rows))
      .when(Boolean(caption), el => el.child(this.caption(t, caption)));
  },

  pill(t, label, tone = "muted") {
    const color = tone === "accent" ? t.accent : tone === "warn" ? t.working : t.muted;
    const bg = tone === "warn" ? t.working + "1a" : tone === "accent" ? t.accent + "1a" : t.control;
    return div().flex_none().px(6).py(1).rounded(4).bg(bg)
      .text_size(10.5).font_medium().text_color(color).child(label);
  },

  iconBox(t, name) {
    const dir = name === "smartphone" ? "frame/settings/" : "mods/workspace-chrome/";
    return div().size(20).flex_none().flex().items_center().justify_center()
      .child(svg(dir + name + ".svg").size(15).text_color(t.dim));
  },

  row(t, title, about, control, errorKey) {
    const error = this.settingsErrors?.[errorKey];
    return h_flex().w_full().min_h(44).px(14).py(9).gap(12).items_center().flex_wrap()
      .child(v_flex().flex_grow(1).flex_basis(130).min_w(0).gap(2)
        .child(div().text_size(13).font_medium().text_color(t.foreground).child(title))
        .when(Boolean(about), el => el.child(div().text_size(11.5).line_height("16px").text_color(t.muted).child(about)))
        .when(Boolean(error), el => el.child(this.notice(t, error))))
      .when(Boolean(control), el => el.child(div().flex_none().max_w_full().child(control)));
  },

  button(t, id, label, onClick, kind = "secondary") {
    const primary = kind === "primary";
    const danger = kind === "danger";
    const confirm = kind === "confirm";
    return div().id(id).flex_none().px(10).h(26).rounded(6).flex().items_center().justify_center()
      .text_size(12).font_medium().whitespace_nowrap()
      .when(primary, el => el.bg(t.solid ?? t.foreground).text_color(t.solid_foreground ?? t.canvas).font_semibold())
      .when(confirm, el => el.bg(t.dangerFill).text_color("#ffffff").font_semibold())
      .when(danger, el => el.text_color(t.danger))
      .when(kind === "secondary", el => el.border_1().border_color(t.border).bg(t.control).text_color(t.foreground))
      .when(Boolean(onClick), el => el.role("button").cursor_pointer()
        .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
        .hover(s => primary || confirm ? s.opacity(0.88) : s.bg(danger ? t.blocked + "16" : t.controlHover))
        .on_click(onClick))
      .when(!onClick, el => el.opacity(0.6))
      .child(label);
  },

  primaryButton(t, id, label, onClick) {
    return this.button(t, id, label, onClick, "primary");
  },

  stepper(t, id, value, onMinus, onPlus) {
    const button = (key, label, action) =>
      div().id(`${id}-${key}`).w(28).h(28).flex().items_center().justify_center()
        .cursor_pointer().text_size(15).text_color(t.dim)
        .hover(s => s.bg(t.controlHover).text_color(t.foreground))
        .on_click(action).child(label);
    return h_flex().items_center().rounded(7).border_1().border_color(t.border).bg(t.control).overflow_hidden()
      .child(button("minus", "−", onMinus))
      .child(div().w(54).text_size(12).font_family(MONO).text_color(t.foreground)
        .border_x(1).border_color(t.subtleBorder).flex().justify_center().child(value))
      .child(button("plus", "+", onPlus));
  },

  slider(t, state, label) {
    return h_flex().items_center().gap(10)
      .child(Slider.new(state).w(150)
        .child(SliderTrack.new(state).flex().items_center().h(24).w_full().cursor_pointer()
          .child(SliderIndicator.new(state).relative().w_full().h(4).rounded(2).bg(t.switchOff)
            .range_style((fill) => fill.rounded(2).bg(t.accent))
            .child(SliderThumb.new(state).size(14).rounded_full().bg("#ffffff").border_1().border_color(t.accent).ml(-7).mt(-5)))))
      .child(div().w(54).text_size(12).font_family(MONO).text_color(t.foreground).child(label));
  },

  toggle(t, id, on, onClick) {
    return div().id(id).w(36).h(20).rounded_full().p(2).flex()
      .bg(on ? t.accent : t.switchOff)
      .when(on, el => el.justify_end())
      .when(Boolean(onClick), el => el.cursor_pointer().on_click(onClick)
        .when(!on, track => track.hover(s => s.bg(t.switchOffHover))))
      .when(!onClick, el => el.opacity(0.55))
      .child(div().size(16).rounded_full().bg(on ? t.accent_foreground : "#ffffff"));
  },

  segmented(t, id, options, current, select) {
    return h_flex().p(2).gap(2).rounded(8).border_1().border_color(t.subtleBorder).bg(t.rail)
      .children(options.map(([value, label]) => {
        const selected = current === value;
        return div().id(`${id}-${label}`).px(10).h(24).flex().items_center().rounded(6)
          .text_size(12.5).font_medium().text_color(selected ? t.foreground : t.muted).cursor_pointer()
          .when(selected, el => el.bg(t.control).border_1().border_color(t.border))
          .hover(s => s.bg(t.controlHover).text_color(t.foreground))
          .on_click((_e, cx) => select(value, cx)).child(label);
      }));
  },
};
