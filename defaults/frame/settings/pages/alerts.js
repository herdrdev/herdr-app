import { div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { MONO } from "../ui.js";
import { playSound, run, window } from "herdr";

export const alertsPage = {
  alerts(t) {
    const sounds = this.person.sounds ?? {};
    const on = sounds.enabled !== false;
    const volume = typeof sounds.volume === "number" && Number.isFinite(sounds.volume)
      ? Math.max(0, Math.min(1, sounds.volume)) : null;
    // Step from the saved value, not the rendered one, so a second click before the first save lands.
    const step = (d) => (_e, cx) => this.change((p) => {
      const now = p.sounds?.volume;
      const from = typeof now === "number" && Number.isFinite(now) ? Math.max(0, Math.min(1, now)) : 1;
      p.sounds = { ...(p.sounds ?? {}), volume: Math.max(0, Math.min(1, Math.round((from + d) * 10) / 10)) };
    }, cx, "sounds-volume");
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
          this.stepper(t, "st-sounds-volume", volume === null ? "Default" : `${Math.round(volume * 100)}%`, step(-0.1), step(0.1)),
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
