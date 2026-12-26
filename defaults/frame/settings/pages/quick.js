import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { layout, run } from "herdr";

// keys.json's key names as a Mac keyboard prints them, in the order macOS writes modifiers.
const MAC_MODIFIERS = [["ctrl", "Control"], ["alt", "Option"], ["shift", "Shift"], ["cmd", "Command"]];
const MAC_KEYS = { escape: "Esc", space: "Space", enter: "Return", backspace: "Delete", tab: "Tab", delete: "Forward Delete", up: "↑", down: "↓", left: "←", right: "→", pageup: "Page Up", pagedown: "Page Down", home: "Home", end: "End" };

export const quickPage = {
  quickKeyAbout(t) {
    if (this.keyError) return div().text_color(t.danger).child(this.keyError);
    if (this.recording) return "Escape stops recording. Tap Shift, Control, Option or Command twice for a double-tap key.";
    return "From any app: brings Herdr to the front, or drops it down in the Drop-down layout. Other apps no longer get this key.";
  },

  // A key in keys.json's spelling ("cmd-shift-.") in words ("Shift + Command + ."): a lone ⇧ sign reads as no modifier at this size.
  keyLabel(key) {
    const twice = MAC_MODIFIERS.find(([m]) => key === `${m}-${m}`);
    if (twice) return `Double-tap ${twice[1]}`;
    const parts = key.split(/-(?=.)/);
    const name = parts.pop();
    const mods = MAC_MODIFIERS.filter(([m]) => parts.includes(m)).map(([, word]) => word);
    return [...mods, MAC_KEYS[name] ?? name.toUpperCase()].join(" + ");
  },

  // A key press while recording: its keys.json spelling, why it can't be the key, or null to keep waiting (a modifier alone).
  // A system-wide key needs a modifier (or is an F key or §), so it can't take a plain key from typing in every app.
  recordedKey(e) {
    const m = e.modifiers;
    if (/^(shift|control|ctrl|alt|cmd|platform|fn|function)$/.test(e.key)) return null;
    if (m.function) return { error: "The Fn key can't be part of it." };
    // Every app loses the key, so it can't be one that types (shift-a, or ? which macOS reports without its shift).
    const fKey = /^f([1-9]|1\d|20)$/.test(e.key);
    if (/^f\d+$/.test(e.key) && !fKey) return { error: "macOS takes F keys up to F20." };
    if (!m.control && !m.alt && !m.platform && !(e.key === "escape" && m.shift) && e.key !== "§" && e.key !== "±" && !fKey) return { error: "Hold Command, Control or Option with it, or use Shift+Esc, §, or an F key from F1 to F20." };
    if (e.key === "escape" && m.control && m.alt && m.shift && !m.platform) return { error: "That's Herdr's reset key." };
    return { key: e.keystroke };
  },

  // A modifier change while recording: the double-tap key ("shift-shift") once one modifier went down alone, up, and down again soon after, else null.
  tapped(modifiers, now = Date.now()) {
    const held = [["shift", "shift"], ["control", "ctrl"], ["alt", "alt"], ["platform", "cmd"]].filter(([m]) => modifiers[m]).map(([, name]) => name);
    const tap = this.tap;
    if (held.length === 0) {
      this.tap = tap?.down != null && now - tap.down <= 300 ? { name: tap.name, up: now } : null;
      return null;
    }
    if (held.length > 1 || !tap || tap.spoiled || tap.down != null) {
      this.tap = held.length === 1 && !tap ? { name: held[0], down: now } : { spoiled: true };
      return null;
    }
    this.tap = { spoiled: true };
    return tap.name === held[0] && now - tap.up <= 300 ? `${tap.name}-${tap.name}` : null;
  },

  // While recording, every key press is the new key's (Escape alone stops).
  record(e, cx) {
    this.tap = { spoiled: true };
    const m = e.modifiers;
    if (e.key === "escape" && !m.shift && !m.control && !m.alt && !m.platform) {
      this.recording = false;
      this.keyError = null;
      return;
    }
    const got = this.recordedKey(e);
    if (!got) return;
    this.keyError = got.error ?? null;
    if (got.key) {
      this.recording = false;
      this.change((p) => { p.quick_terminal = { ...(p.quick_terminal ?? {}), key: got.key }; }, cx, "quick:key");
    }
  },

  // The quick terminal's key: what it is, and a click records a new one.
  shortcut(t, q) {
    const recording = this.recording;
    const label = recording ? "Press the keys…" : q?.key ? this.keyLabel(q.key) : "Record shortcut";
    const recorder = div()
      .id("st-qt-key")
      .min_w(140)
      .px(10)
      .h(26)
      .rounded(6)
      .border_1()
      .border_color(recording ? t.accent : t.border)
      .bg(t.control)
      .flex()
      .items_center()
      .justify_center()
      .text_size(12)
      .font_medium()
      .text_color(recording || !q?.key ? t.muted : t.foreground)
      .cursor_pointer()
      .role("button")
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .hover((s) => s.bg(t.controlHover))
      .on_click((_e, cx) => {
        this.recording = !recording;
        this.keyError = null;
        this.tap = null;
        this.handle.focus();
        cx.notify();
      })
      .child(label);
    return h_flex()
      .gap(8)
      .items_center()
      .child(recorder)
      .when(Boolean(q?.key) && !recording, (el) =>
        el.child(this.button(t, "st-qt-key-clear", "Clear", (_e, cx) => this.change((p) => { if (p.quick_terminal) delete p.quick_terminal.key; }, cx, "quick:key"))),
      );
  },

  // One stepper click on a setting counted in whole 1/scale units, so repeated clicks don't drift (0.1 + 0.05 is 0.15000000000000002).
  stepped(value, scale, lo, hi, d) {
    // A value outside the stepper's range (written by hand) only moves toward it, never away.
    const now = Math.round(value * scale);
    return Math.max(Math.min(lo, now), Math.min(Math.max(hi, now), now + d)) / scale;
  },

  quick(t) {
    const q = this.person.quick_terminal ?? null;
    // The drop-down's options shape any layout with "dropdown": true, and the scratch space.
    const inUse = layout()?.dropdown === true || q?.scratch === true;
    const flip = (key, on) => inUse && ((_e, cx) => this.change((p) => { p.quick_terminal = { ...(p.quick_terminal ?? {}), [key]: !on }; }, cx, `quick:${key}`));
    const step = (key, fallback, scale, lo, hi, d) => inUse && ((_e, cx) =>
      this.change((p) => {
        p.quick_terminal = { ...(p.quick_terminal ?? {}), [key]: this.stepped(p.quick_terminal?.[key] ?? fallback, scale, lo, hi, d) };
      }, cx, `quick:${key}`));
    const height = Math.round((q?.height ?? 0.5) * 100);
    const resize = (d) => step("height", 0.5, 100, 10, 100, d);
    const opacity = Math.round((q?.opacity ?? 1) * 100);
    const blur = Math.round(q?.blur ?? 50);
    return v_flex().w_full().gap(26)
      .child(this.group(t, "Quick terminal", [
        this.row(t, "Shortcut", this.quickKeyAbout(t), this.shortcut(t, q), "quick:key"),
        this.row(
          t,
          "Drop down from the top of the screen",
          inUse
            ? "In use: the Drop-down layout. Herdr's window comes down over any app, on the Space you're in."
            : "With the Drop-down layout, Herdr's window comes down over any app, on the Space you're in. Switching layouts in or out of it reopens Herdr; your terminals keep running.",
          inUse ? this.pill(t, "In use", "accent") : this.button(t, "st-qt-use", "Use Drop-down", () => run("layout.switch", { name: "dropdown" })),
        ),
      ]))
      .child(this.group(t, "Drop-down", [
        this.row(t, "Height", q?.fullscreen ? "Full screen covers it all." : "Share of the screen. Dragging its bottom edge sets it too.", this.stepper(t, "st-qt-height", `${height}%`, resize(-5), resize(5)), "quick:height"),
        this.row(t, "Full screen", "Cover the whole screen, menu bar and Dock too.", this.toggle(t, "st-qt-full", q?.fullscreen === true, flip("fullscreen", q?.fullscreen === true)), "quick:fullscreen"),
        this.row(t, "Slide", "Slide down and up, instead of appearing at once.", this.toggle(t, "st-qt-slide", q?.slide !== false, flip("slide", q?.slide !== false)), "quick:slide"),
        this.row(t, "Hide when you click away", "Goes away when you click another app or it takes the keys.", this.toggle(t, "st-qt-autohide", q?.auto_hide !== false, flip("auto_hide", q?.auto_hide !== false)), "quick:auto_hide"),
        this.row(t, "See-through", "Below 100%, the desktop shows behind the terminals. Text, mods and panels stay solid.", this.stepper(t, "st-qt-opacity", `${opacity}%`, step("opacity", 1, 100, 10, 100, -10), step("opacity", 1, 100, 10, 100, 10)), "quick:opacity"),
        this.row(t, "Blur", opacity < 100 || (q?.active_opacity ?? 1) < 1 ? "How far the desktop behind is blurred." : "Blurs the desktop when it's see-through.", this.stepper(t, "st-qt-blur", `${blur} px`, step("blur", 50, 1, 0, 100, -10), step("blur", 50, 1, 0, 100, 10)), "quick:blur"),
      ]).when(!inUse, (el) => el.opacity(0.4)));
  },
};
