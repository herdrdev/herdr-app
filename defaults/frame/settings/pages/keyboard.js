import { div } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { settings, window } from "herdr";

export const keyboardPage = {
  keyboard(t) {
    return v_flex()
      .w_full()
      .gap(26)
      .when(window()?.platform === "macos", (el) => el.child(this.optionKey(t)))
      .child(this.blockSelect(t));
  },

  // block_select_modifiers: one chip per key, as settings.rs parses it. The last
  // key that's on stays on: the setting can't be empty.
  blockSelect(t) {
    const platform = window()?.platform;
    const keys = [
      ["ctrl", platform === "macos" ? "Control" : "Ctrl"],
      ["alt", platform === "macos" ? "Option" : "Alt"],
      [platform === "macos" ? "cmd" : platform === "windows" ? "win" : "super", platform === "macos" ? "Command" : platform === "windows" ? "Win" : "Super"],
    ];
    const kind = (name) => (["cmd", "super", "win"].includes(name) ? "platform" : name);
    const held = new Set(String(settings().block_select_modifiers ?? "").split("-").map(kind));
    const chips = keys.map(([name, label]) => {
      const on = held.has(kind(name));
      const locked = on && held.size === 1;
      return div()
        .id(`st-block-${kind(name)}`)
        .px(12)
        .py(5)
        .rounded(7)
        .border_1()
        .border_color(on ? t.accent : t.border)
        .bg(on ? t.accent : t.control)
        .text_size(12.5)
        .font_medium()
        .text_color(on ? t.accent_foreground : t.foreground)
        .when(!locked, (el) => el.cursor_pointer().hover((s) => s.bg(on ? t.accent : t.controlHover)).on_click((_e, cx) => {
          const next = keys.map(([n]) => n).filter((n) => (n === name ? !on : held.has(kind(n))));
          this.change((p) => { p.block_select_modifiers = next.join("-"); }, cx, "block");
        }))
        .child(label);
    });
    return this.group(
      t,
      "Block selection",
      [this.row(t, "Keys to hold", "Hold these while dragging in a terminal to select a block of columns.", h_flex().gap(6).children(chips), "block")],
      "Add Shift to select a block in programs that use the mouse.",
    );
  },

  optionKey(t) {
    const choices = [
      ["auto", "Automatic (Alt on US keyboards)"],
      ["on", "Alt"],
      ["off", "Types characters"],
      ["left", "Left Option is Alt"],
      ["right", "Right Option is Alt"],
    ];
    const rows = choices.map(([value, label], i) => {
      const on = (this.person.option_as_alt ?? "auto") === value;
      return h_flex()
        .id(`st-option-${value}`)
        .gap(10)
        .min_h(52)
        .px(16)
        .py(12)
        .items_center()
        .when(i === 0, (el) => el.rounded_t(10))
        .when(i === choices.length - 1, (el) => el.rounded_b(10))
        .cursor_pointer()
        .hover((s) => s.bg(t.rowHover))
        .on_click((_e, cx) => this.change((p) => { p.option_as_alt = value; }, cx, "option"))
        .child(div().text_color(on ? t.accent : t.muted).child(on ? "◉" : "○"))
        .child(div().text_size(13.5).font_medium().text_color(t.foreground).child(label));
    });
    if (this.settingsErrors?.option) rows.push(div().px(16).py(8).child(this.notice(t, this.settingsErrors.option)));
    return this.group(t, "Option key", rows, "Use Option for terminal shortcuts or to type accents and special characters.");
  },
};
