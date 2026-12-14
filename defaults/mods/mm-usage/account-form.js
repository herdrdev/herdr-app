import { div, svg } from "gpui-kit";
import { h_flex, v_flex, InputState, Input } from "gpui-base";
import { exec, home, window, run, spaces, props, closeOverlay } from "herdr";
import { join } from "path";

// This is a local, interactive command, never a prompt for a running agent.
// mm starts Agent's browser sign-in in an isolated profile. The mod only
// handles a display name; no password, OAuth callback or token goes through it.
async function executable() {
  let path = join(home(), ".local", "bin", "mm");
  if (window()?.platform === "windows") {
    const r = await exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "[Console]::Write($env:LOCALAPPDATA)"]);
    if (r.code !== 0 || !r.stdout.trim()) throw Error("Could not locate mm.");
    path = join(r.stdout.trim(), "Programs", "Megamind", "mm.exe");
  }
  const help = await exec(path, ["help"]).catch(() => null);
  if (!help?.stdout.includes("mm usage login")) throw Error("Update Megamind CLI in Settings → Updates first.");
  return path;
}

export class AccountForm {
  constructor() {
    this.input = InputState.new({ placeholder: "Account name, e.g. work" });
    this.input.on("change", (_e, cx) => { this.error = null; cx.notify(); });
  }

  start(cx, meta, provider, refresh) {
    if (this.busy) return;
    const name = this.input.value().trim();
    if (!/^[a-zA-Z0-9][\w.@+-]{0,63}$/.test(name) || ["constructor", "prototype"].includes(name)) {
      this.error = "Start with a letter or number. Use up to 64 letters, numbers or . @ + - _.";
    } else if (provider?.accounts.some((a) => a.name === name)) {
      this.error = "Choose a different name for this account.";
    } else {
      this.busy = true;
      this.error = null;
      cx.spawn(async (cx) => {
        try {
          const mm = await executable();
          if (provider?.unsaved) {
            const result = await exec(mm, ["usage", "save", meta.id, name]);
            if (result.code !== 0) throw Error("Could not save this login. Refresh accounts and try again.");
            this.input.set_value("");
            refresh(cx);
          } else {
            const args = { name: `${meta.name} sign-in`, folder: home(), argv: [mm, "usage", "login", meta.id, name] };
            const local = spaces().find((s) => s.active && !s.machine);
            if (local) run("tab.new", { ...args, space: local.id });
            else run("space.new", { ...args, machine: "" });
            closeOverlay(props().overlay);
          }
        } catch (e) { this.error = e.message; }
        this.busy = false;
        cx.notify();
      });
    }
    cx.notify();
  }

  render(t, meta, provider, refresh, disabled) {
    if (provider?.drift) return div().pt(12).text_size(12).text_color(t.blocked)
      .child("Agent’s current login differs from its saved account. Review /accounts in Agent, then refresh before adding or switching accounts.");
    const save = provider?.unsaved;
    const blocked = this.busy || disabled;
    return v_flex().pt(12).gap(8).border_t_1().border_color(t.border)
      .child(div().text_size(12).text_color(t.muted).child(save
        ? "Name your current Agent login before switching or adding another account."
        : "Finish sign-in in a local terminal and your browser. Then reopen this list and select the new account."))
      .child(h_flex().h(34).px(10).rounded(7).bg(t.background).border_1().border_color(t.input).items_center()
        .child(Input.new(this.input).flex_1().text_color(t.foreground)))
      .when(Boolean(this.error), (el) => el.child(div().text_size(12).text_color(t.blocked).child(this.error)))
      .child(h_flex().id("account-add").gap(6).h(32).rounded(7).bg(t.solid).justify_center().items_center().text_size(13).font_medium().text_color(t.solid_foreground)
        .when(blocked, (el) => el.opacity(0.6))
        .when(!blocked, (el) => el.cursor_pointer().hover((s) => s.opacity(0.9)).on_click((_e, cx) => this.start(cx, meta, provider, refresh)))
        .child(svg(`mods/workspace-chrome/${save ? "check" : "plus"}.svg`).size(13))
        .child(save ? "Save current login" : `Add ${meta.name} account`));
  }
}
