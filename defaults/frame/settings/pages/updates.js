import { div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { run, updates } from "herdr";
import { MONO } from "../ui.js";

export const updatesPage = {
  stopUpdateCheck() {
    this.updateCheck?.cancel();
    this.updateCheck = null;
    this.asked = null;
  },

  followUpdateCheck(cx) {
    this.updateCheck = cx.timer.after(300, (cx) => {
      if (updates().checking) this.asked = Date.now();
      if (Date.now() - this.asked < 3000) this.followUpdateCheck(cx);
      else this.stopUpdateCheck();
      cx.notify();
    });
  },


  updates(t) {
    const u = updates();
    const a = u.app;
    const c = u.core;
    const checks = !u.off_because && u.checks !== false;
    const at = (secs) => {
      const d = new Date(secs * 1000);
      return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
    };
    const asked = this.asked && Date.now() - this.asked < 3000;
    const current = !a.ready && !a.available && !c.ready;
    const result = u.checking ? null : u.checked
      ? `${current ? `${asked ? "✓ " : ""}Up to date. ` : ""}Checked at ${at(u.checked)}.`
      : u.check_failed
        ? "No successful check. Check your connection and try again."
        : u.mode === "off" ? "Automatic checks are off." : "Checks for updates every hour.";
    const check = u.checking
      ? div().px(12).py(5).text_size(13).text_color(t.dim).child("Checking…")
      : this.button(t, "st-check-updates", "Check now", (_e, cx) => {
          this.stopUpdateCheck();
          this.asked = Date.now();
          run("app.check_updates");
          this.followUpdateCheck(cx);
          cx.notify();
        });
    const disabled = "Updates are turned off by HERDR_APP_NO_UPDATE.";
    const ready = !u.off_because && a.updates && a.ready;
    const staged = !ready ? null : u.mode === "auto"
      ? `${ready} is ready. It installs when you quit or restart.`
      : `${ready} is ready. Restart to install it.`;
    const appCanDownload = !u.off_because && a.updates && !a.downloading && Boolean(a.available);
    const primaryId = ready ? "st-app-update" : appCanDownload ? "st-app-download" : c.error ? "st-core-retry" : "st-core-update";
    const action = (id, label, callback) =>
      this.button(t, id, label, callback, id === primaryId ? "primary" : "secondary");
    let app;
    if (u.off_because) {
      app = [disabled, null];
    } else if (!a.updates) {
      app = ["This build updates with git.", null];
    } else if (a.downloading) {
      app = [a.available ? `Downloading ${a.available}…` : "Downloading…", null];
    } else if (a.available || a.error) {
      app = [
        a.error ? `Download failed. ${a.error}` : `${a.available} is available.`,
        a.available ? action("st-app-download", a.error ? "Try again" : "Download", () => run("app.download_update")) : null,
      ];
    } else {
      app = [null, null];
    }
    const core = u.off_because
      ? ["In-app core updates are off.", null]
      : c.managed
        ? [`Managed by ${c.managed}.${c.ready ? ` ${c.ready} is available.` : ""}`, null]
        : c.updating
          ? ["Updating… your terminals keep running.", null]
          : c.error
            ? [`The update failed: ${c.error}`, action("st-core-retry", "Try again", () => run("app.update_core"))]
            : c.ready
              ? [`${c.ready} is available. Your terminals keep running through the update.`, action("st-core-update", "Update herdr-core", () => run("app.update_core"))]
              : checks
                ? [null, null]
                : ["This build does not check for new core releases.", null];

    const version = (label, value) => h_flex().items_center().gap(6).child(label)
      .when(Boolean(value), el => el.child(div().font_family(MONO).text_size(12).text_color(t.dim).child(value)));
    const descriptions = {
      auto: "Checks hourly and installs downloaded updates when you quit or restart.",
      notify: "Checks hourly. You choose when to download and restart.",
      off: "Checks only when you choose Check now.",
    };
    return v_flex().w_full().gap(20)
      .when(checks, (el) => el.child(this.group(t, "Update mode", [
        this.row(t, "App updates", descriptions[u.mode], this.segmented(t, "st-updates", [
          ["auto", "Automatic"], ["notify", "Notify only"], ["off", "Off"],
        ], u.mode, (value, cx) => this.change((p) => {
          if (value === "auto") delete p.updates;
          else p.updates = value;
        }, cx, "updates")), "updates"),
        this.row(t, "Check for updates", result, check),
      ])))
      .child(this.group(t, "Herdr", [
        this.row(t, version("Herdr", a.version), [app[0], staged].filter(Boolean).join(" "), h_flex().max_w_full().flex_wrap().gap(8)
          .child(this.button(t, "st-whats-new", "What's new", () => run("app.whats_new")))
          .when(Boolean(app[1]), (el) => el.child(app[1]))
          .when(Boolean(ready), (el) => el.child(action("st-app-update", "Restart to update", () => run("app.update"))))),
      ]))
      .child(this.group(t, "herdr-core", [
        this.row(t, version("herdr-core", c.version), core[0], core[1]),
      ]));
  },
};
