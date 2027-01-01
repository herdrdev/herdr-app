import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { MONO } from "../ui.js";
import { pickFiles, playSound, run, window } from "herdr";

export const alertsPage = {
  // Herdr plays MP3 on every system, so that is all a pick can be.
  chooseSound(kind, cx) {
    if (this.choosingSound) return;
    const control = "sounds." + kind;
    delete (this.settingsErrors ??= {})[control];
    this.choosingSound = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const file = (await pickFiles({ prompt: "Choose" }))?.[0];
        if (!file) return;
        if (!/\.mp3$/i.test(file)) this.settingsErrors[control] = "Choose an MP3 file.";
        else this.change((p) => (p.sounds = { ...(p.sounds ?? {}), [kind]: file }), cx, control);
      } catch (error) {
        this.settingsErrors[control] = `Cannot open the file picker. ${error?.message ?? error}`;
      } finally {
        this.choosingSound = false;
        cx.notify();
      }
    });
  },

  resetSound(kind, cx) {
    this.change((p) => {
      if (p.sounds) delete p.sounds[kind];
    }, cx, "sounds." + kind);
  },

  soundRow(t, kind, title) {
    const file = this.person.sounds?.[kind];
    const own = typeof file === "string" && file !== "";
    return this.row(
      t,
      title,
      own ? div().font_family(MONO).child(file.split(/[\\/]/).pop()) : "Herdr's sound",
      h_flex().max_w_full().flex_wrap().gap(6).items_center()
        .child(this.button(t, `st-play-${kind}`, "Play", () => playSound(kind)))
        .child(this.button(t, `st-choose-${kind}`, "Choose…", this.choosingSound ? null : (_e, cx) => this.chooseSound(kind, cx)))
        .when(own, el => el.child(this.button(t, `st-reset-${kind}`, "Reset", (_e, cx) => this.resetSound(kind, cx)))),
      "sounds." + kind,
    );
  },

  alerts(t) {
    const sounds = this.person.sounds ?? {};
    const on = sounds.enabled !== false;
    return v_flex().w_full().gap(26)
      .child(this.group(t, "Sounds", [
        this.row(
          t,
          "Play sounds",
          "When an agent needs you, and when one finishes while you're not looking.",
          this.toggle(t, "st-sounds", on, (_e, cx) => this.change((p) => (p.sounds = { ...(p.sounds ?? {}), enabled: !on }), cx, "sounds")),
          "sounds",
        ),
        this.soundRow(t, "blocked", "An agent needs you"),
        this.soundRow(t, "done", "An agent finished"),
      ], "Choose an MP3 to use your own sound."))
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
