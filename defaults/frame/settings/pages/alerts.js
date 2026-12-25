import { div } from "gpui-kit";
import { v_flex } from "gpui-base";
import { MONO } from "../ui.js";
import { playSound, run, window } from "herdr";

export const alertsPage = {
  alerts(t) {
    const sounds = this.person.sounds ?? {};
    const on = sounds.enabled !== false;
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
        this.agentNotificationRow(t, "blocked", "An agent needs you", "Notify when an agent asks for you."),
        this.agentNotificationRow(t, "done", "An agent finished", "Notify when an agent finishes while you're not looking."),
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

  // Each is on unless settings.json says false, so only what's off is written.
  agentNotificationRow(t, kind, title, about) {
    const control = "agent_notifications." + kind;
    return this.row(
      t,
      title,
      about,
      this.toggle(t, `st-notify-${kind}`, this.person.agent_notifications?.[kind] !== false, (_e, cx) => this.change((p) => {
        const next = { ...(p.agent_notifications ?? {}) };
        if (next[kind] === false) delete next[kind];
        else next[kind] = false;
        if (Object.keys(next).length) p.agent_notifications = next;
        else delete p.agent_notifications;
      }, cx, control)),
      control,
    );
  },
};
