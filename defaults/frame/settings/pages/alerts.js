import { div } from "gpui-kit";
import { v_flex, SliderState } from "gpui-base";
import { MONO } from "../ui.js";
import { playSound, run, window } from "herdr";

const level = (v) => (typeof v === "number" && Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : null);
// The slider moves in 5% steps; 0.15000000000000002 must be saved as 0.15.
const snap = (v) => Math.round(Math.max(0, Math.min(1, v)) * 20) / 20;

export const alertsPage = {
  initAlerts() {
    this.volumeShown = null;
    this.volumeSlider = SliderState.new({ min: 0, max: 1, step: 0.05, value: 1 });
    // `change` arrives on every pixel of a drag: redraw only when the shown percent changes.
    this.volumeSlider.on("change", (value, cx) => {
      const next = snap(value);
      if (next === this.volumeShown) return;
      this.volumeShown = next;
      cx.notify();
    });
    // `release` arrives once, when the pointer is let go: the only write.
    this.volumeSlider.on("release", (value, cx) => {
      if (typeof value !== "number" || !Number.isFinite(value)) return;
      this.volumeShown = null;
      const next = snap(value);
      this.change((p) => { p.sounds = { ...(p.sounds ?? {}), volume: next }; }, cx, "sounds-volume");
    });
  },

  alerts(t) {
    const sounds = this.person.sounds ?? {};
    const on = sounds.enabled !== false;
    const saved = level(sounds.volume);
    const shown = this.volumeShown ?? saved;
    if (this.volumeShown === null && this.volumeSlider.value() !== (saved ?? 1)) this.volumeSlider.set_value(saved ?? 1);
    const file = (f) => (f ? div().font_family(MONO).child(f.split(/[\\/]/).pop()) : "Herdr's sound");
    return v_flex().w_full().gap(26)
      .child(this.group(t, "Sounds", [
        this.row(
          t,
          "Play sounds",
          "When an agent needs you, and when one finishes while you're not looking.",
          this.toggle(t, "st-sounds", on, (_e, cx) => this.change((p) => (p.sounds = { ...(p.sounds ?? {}), enabled: !on }), cx, "sounds")),
          "sounds",
        ),
        this.row(
          t,
          "Volume",
          "How loud every Herdr sound plays, including the Play buttons. Default leaves the player's own level.",
          this.slider(t, this.volumeSlider, shown === null ? "Default" : `${Math.round(shown * 100)}%`),
          "sounds-volume",
        ),
        this.row(t, "An agent needs you", file(sounds.blocked), this.button(t, "st-play-blocked", "Play", () => playSound("blocked"))),
        this.row(t, "An agent finished", file(sounds.done), this.button(t, "st-play-done", "Play", () => playSound("done"))),
      ], "Want your own sounds? Ask your agent to set sounds.done and sounds.blocked in settings.json to an MP3."))
      .child(this.group(t, "Notifications", [
        this.row(
          t,
          "Show notifications",
          "Choose where Herdr shows app and agent alerts.",
          this.segmented(t, "st-notifications", [
            ["in_app", "In-app"], ["system", "System"],
          ], this.person.notifications ?? "in_app", (value, cx) => this.change((p) => {
            if (value === "in_app") delete p.notifications;
            else p.notifications = value;
          }, cx, "notifications")),
          "notifications",
        ),
        this.row(
          t,
          "Send a test notification",
          window()?.platform === "macos"
            ? "macOS may ask for permission the first time."
            : "See how a notification shows outside Herdr.",
          this.button(t, "st-test-notification", "Send", () => run("app.test_notification")),
        ),
      ]));
  },
};
