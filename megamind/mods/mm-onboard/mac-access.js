import { div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { checking, exec, window } from "herdr";

// Use the running bundle, not a guessed install path or a second copy on PATH.
const launch = `host=$(/bin/ps -ww -p "$PPID" -o comm=) || exit 1
case "$host" in
  /*.app/Contents/MacOS/Megamind) exec "$(/usr/bin/dirname "$host")/MacPermissions" ;;
  *) exit 1 ;;
esac`;

export function macAccess(el, owner, t) {
  if (window()?.platform !== "macos") return el;
  const open = (_e, cx) => {
    if (checking() || owner.macOpen) return;
    owner.macOpen = true;
    owner.macError = false;
    cx.notify();
    cx.spawn(async (cx) => {
      const result = await exec("/bin/sh", ["-c", launch], { timeout: 600000 }).catch(() => null);
      owner.macError = result?.code !== 0;
      owner.macOpen = false;
      cx.notify();
    });
  };
  return el.child(h_flex().items_center().gap(10).p(10).rounded(10).bg(t.raised).flex_none()
    .child(svg("mods/workspace-chrome/settings.svg").size(19).text_color(t.muted))
    .child(v_flex().flex_1().gap(3)
      .child(div().text_size(13).font_semibold().text_color(t.foreground).child("Mac permissions"))
      .child(div().text_size(12).text_color(owner.macError ? t.blocked : t.muted)
        .child(owner.macError ? "Couldn’t open the guide. Reopen the latest Megamind.app and try again." : "Screen and control access for Megamind and Agent.")))
    .child(owner.button(t, "mm-mac-access", owner.macOpen ? "Guide open" : "Set up…", false, open)));
}
