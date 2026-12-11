import { div } from "gpui-kit";
import { MONO } from "../ui.js";
import { playSound } from "herdr";

export const alertsPage = {
  alerts(t) {
    const sounds = this.person.sounds ?? {};
    const on = sounds.enabled !== false;
    const file = (f) => (f ? div().font_family(MONO).child(f.split(/[\\/]/).pop()) : "Herdr's sound");
    return this.group(t, "Sounds", [
      this.row(
          t,
          "Play sounds",
          "When an agent needs you, and when one finishes while you're not looking. A note shows in the corner either way.",
          this.toggle(t, "st-sounds", on, (_e, cx) => this.change((p) => (p.sounds = { ...(p.sounds ?? {}), enabled: !on }), cx, "sounds")),
          "sounds",
      ),
      this.row(t, "An agent needs you", file(sounds.blocked), this.button(t, "st-play-blocked", "Play", () => playSound("blocked"))),
      this.row(t, "An agent finished", file(sounds.done), this.button(t, "st-play-done", "Play", () => playSound("done"))),
    ], "Want your own sounds? Ask your agent to set sounds.done and sounds.blocked in settings.json to an MP3.");
  },
};
