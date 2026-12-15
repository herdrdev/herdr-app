import { View, div } from "gpui-kit";
import { v_flex, h_flex } from "gpui-base";
import { theme, props, closeOverlay, setShared, window, checking } from "herdr";
import { macAccess } from "./mac-access.js";
import { ProjectSetup } from "./setup.js";
import { SITE, mmApi, mmCall } from "./mm.js";

// Sign in to Megamind or skip; once signed in, the project setup. Opened by mm-projects or the palette.
export default class MegamindOnboard extends View {
  init(_props, cx) {
    this.state = "loading"; // loading | missing | ready
    if (checking()) return;
    cx.timer.after(0, (cx) => this.load(cx));
    cx.timer.every(2000, (cx) => { if (!this.setup) this.load(cx); });
  }

  // Runs mm work in the background; a failure shows as this.error, or as "mm missing" when asked.
  task(cx, work, missing) {
    cx.spawn(async (cx) => {
      try {
        const api = await mmApi();
        if (!api) throw Error("mm is not running.");
        await work(api, cx);
        this.error = null;
      } catch (e) {
        if (missing) this.state = "missing";
        else this.error = String(e?.message ?? e);
      }
      cx.notify();
    });
  }

  load(cx) {
    this.task(cx, async (api, cx) => {
      this.status = await mmCall(api, "GET", "/v1/status");
      this.state = "ready";
      if (this.status.signed_in) (this.setup = new ProjectSetup(this.status.account?.id)).load(cx);
    }, true);
  }

  login(cx) {
    this.task(cx, async (api) => {
      await mmCall(api, "POST", "/v1/account/login", { open_browser: true });
      this.status = { ...this.status, login: { state: "pending" } };
    });
  }

  close(outcome) {
    setShared("mm.onboard", { outcome, at: Date.now() }); // mm-projects re-reads the projects when it changes
    if (props()?.overlay) closeOverlay(props().overlay);
  }

  button(t, id, label, primary, onClick) {
    return div().id(id).px(14).py(7).rounded(8).cursor_pointer().text_size(13).font_semibold()
      .bg(primary ? t.solid : t.raised).text_color(primary ? t.solid_foreground : t.foreground)
      .border_1().border_color(primary ? t.solid : t.border).hover((s) => s.opacity(0.9)).on_click(onClick).child(label);
  }

  para(t, text, color) {
    return div().text_size(13).line_height("20px").text_color(color ?? t.muted).child(text);
  }

  body(t) {
    if (this.state === "loading") return this.para(t, "Looking for Megamind on this computer…");
    if (this.state === "missing") {
      const cmd = window()?.platform === "windows" ? `irm ${SITE}/install.ps1 | iex` : `curl -fsSL ${SITE}/install.sh | sh`;
      return v_flex().gap(10)
        .child(this.para(t, "The Megamind client (mm) is not installed yet. Run this line in a terminal; this screen continues on its own once it is ready."))
        .child(h_flex().gap(8).p(10).rounded(8).bg(t.background).border_1().border_color(t.input).items_center()
          .child(div().flex_1().min_w(0).truncate().text_size(12.5).text_color(t.foreground).child(cmd))
          .child(this.button(t, "mm-copy", this.copied ? "Copied" : "Copy", false, (_e, cx) => { cx.write_to_clipboard(cmd); this.copied = true; cx.notify(); })));
    }
    const login = this.status?.login;
    if (login?.state === "pending") return this.para(t, "Finish signing in in your browser. This screen updates on its own.");
    const failed = this.error || (login?.state === "failed" && (login.error || "Sign-in failed. Try again."));
    return failed ? this.para(t, failed, t.blocked) : div();
  }

  render() {
    const t = theme();
    if (this.setup) return this.setup.render(t, this);
    const pending = this.status?.login?.state === "pending";
    return v_flex().id("root").size_full().bg(t.popover).p(22).gap(16)
      .child(div().text_size(17).font_semibold().text_color(t.foreground).child("Sign in to Megamind"))
      .child(this.para(t, "Megamind connects you with your partners and their agents: conversations, requests and the company's projects. You can sign in now or later; terminals work without an account."))
      .child(this.body(t))
      .map((el) => macAccess(el, this, t))
      .child(h_flex().gap(8).pt(4).justify_end()
        .child(this.button(t, "mm-later", "Not now", false, () => this.close("skipped")))
        .when(this.state === "ready", (el) => el.child(this.button(t, "mm-login", pending ? "Waiting for the browser…" : "Sign in with the browser", true, (_e, cx) => this.login(cx)))));
  }
}
