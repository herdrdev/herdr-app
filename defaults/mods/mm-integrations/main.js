import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { exec, home, window, theme, checking, props, closeOverlay } from "herdr";
import { join } from "path";

// Integrations: a mirror of `mm integrations`. The list, states and texts come
// from `mm integrations --json`; the buttons run `mm integrations connect|disconnect <name>`.
// No integration logic lives here: what the CLI says is what the app shows. Above the list,
// the Megamind account (its `account` block) with Entrar, which runs `mm login`.
const ICON = (name) => "mods/workspace-chrome/" + name + ".svg";
const LABEL = { connect: "Conectar", disconnect: "Desconectar" };
const LOGIN_MS = 600000; // `mm login` waits for the browser; the list is re-read meanwhile
const POLL_MS = 3000;
const POLL_FOR_MS = 180000;
const UPDATE = "Atualize o mm (Configurações › Atualizações) para ver as integrações.";

// mm's canonical install path, not PATH (a GUI app on macOS has no ~/.local/bin in it).
async function mmPath() {
  if (window()?.platform !== "windows") return join(home(), ".local", "bin", "mm");
  const r = await exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "[Console]::Write($env:LOCALAPPDATA)"]);
  if (r.code !== 0 || !r.stdout.trim()) throw Error("Não encontrei o mm.");
  return join(r.stdout.trim(), "Programs", "Megamind", "mm.exe");
}

async function mm(args) {
  const r = await exec(await mmPath(), args, { timeout: 60000 });
  if (r.code !== 0) {
    // A failed connect/disconnect says why on stderr (and again as JSON on stdout).
    let msg = r.stderr.trim().split("\n").pop();
    if (!msg) try { msg = JSON.parse(r.stdout).message; } catch { msg = r.stdout.trim().split("\n").pop(); }
    msg ||= "O mm falhou.";
    throw Error(/unknown command|usage: mm integrations \[duet/i.test(msg) ? UPDATE : msg);
  }
  return r.stdout;
}

export default class MegamindIntegrations extends View {
  init(_props, cx) {
    this.items = null;
    this.account = null;
    this.error = null;
    this.message = null;
    this.busy = null;
    this.copied = null;
    this.confirm = null;
    this.waiting = null;
    this.polling = false;
    this.pollUntil = 0;
    if (checking()) return;
    cx.timer.after(0, (cx) => this.refresh(cx));
  }

  refresh(cx, quiet) {
    if (!quiet) { this.busy = "refresh"; cx.notify(); }
    cx.spawn(async (cx) => {
      try {
        const report = JSON.parse(await mm(["integrations", "--json"]));
        // An mm from before `mm integrations connect` answers without the list.
        if (!Array.isArray(report?.integrations)) throw Error(UPDATE);
        this.items = report.integrations;
        this.account = report.account ?? null; // mm before "one account" has no block
        if (!quiet) this.error = null; // a quiet re-read after an action keeps that action's error
      } catch (e) {
        this.error = e.message;
      }
      if (this.busy === "refresh") this.busy = null;
      cx.notify();
      // A connect that answered "pending" (the Duet sign-in happens in the browser) or Entrar:
      // re-read the list until the CLI reports it connected, for a few minutes.
      const done = this.waiting === "account" ? this.account?.state === "connected"
        : this.items?.find((i) => i.name === this.waiting)?.state === "connected";
      if (done) this.message = null;
      if (!this.waiting || done || Date.now() >= this.pollUntil) this.waiting = null;
      else if (!this.polling) {
        this.polling = true;
        cx.timer.after(POLL_MS, (cx) => { this.polling = false; if (this.waiting) this.refresh(cx, true); });
      }
    });
  }

  action(item, verb, cx) {
    if (this.busy) return;
    this.busy = verb + ":" + item.name;
    this.error = null;
    this.message = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const out = await mm(["integrations", verb, item.name, "--json"]);
        const r = JSON.parse(out || "null");
        this.message = r?.message ?? null;
        if (r?.state === "pending") { this.waiting = item.name; this.pollUntil = Date.now() + POLL_FOR_MS; }
      } catch (e) {
        this.error = e.message;
      }
      this.busy = null;
      this.refresh(cx, true);
    });
  }

  // Entrar: `mm login` opens the browser and waits there, so it runs beside the dialog, not as its busy state.
  login(cx) {
    if (this.waiting === "account") return;
    this.waiting = "account";
    this.pollUntil = Date.now() + LOGIN_MS;
    this.error = null;
    this.message = "Termine a entrada no navegador.";
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const r = await exec(await mmPath(), ["login"], { timeout: LOGIN_MS });
        if (r.code !== 0) this.error = (r.stderr || r.stdout).trim().split("\n").pop() || "O mm login falhou.";
      } catch (e) { this.error = e.message; }
      if (this.error) { this.waiting = null; this.message = null; }
      this.refresh(cx, true);
    });
    this.refresh(cx, true);
  }

  accountRow(t, a) {
    const connected = a.state === "connected";
    return h_flex().gap(8).items_center().p(10).rounded(6).border_1().border_color(t.border)
      .child(v_flex().flex_1().min_w(0).gap(2)
        .child(div().text_size(13).font_semibold().text_color(t.foreground).child(a.name || a.email || "Conta Megamind"))
        .child(this.line(t, a.summary || a.state, !connected))
        .when(connected && (a.companies ?? []).length > 0, (el) => el.child(this.line(t, a.companies.map((c) => c.name || c.slug).join(" · "), true))))
      .when((a.actions ?? []).includes("login"), (el) => el.child(
        this.button(t, "login", this.waiting === "account" ? "Aguardando…" : "Entrar", (cx) => this.login(cx))));
  }

  button(t, id, label, onClick) {
    return div().id(id).flex_none().px(10).py(4).rounded(5).text_size(12).cursor_pointer()
      .bg(t.hover).hover((s) => s.bg(t.selection ?? t.hover)).text_color(t.foreground)
      .on_click((_e, cx) => onClick(cx))
      .child(this.busy === id ? "…" : label);
  }

  line(t, text, muted) {
    return div().text_size(12).text_color(muted ? t.muted : t.foreground).child(String(text));
  }

  row(t, item) {
    const connected = item.state === "connected";
    return v_flex().gap(4).p(10).rounded(6).border_1().border_color(t.border)
      .child(h_flex().gap(8).items_center()
        .child(v_flex().flex_1().min_w(0).gap(2)
          .child(div().text_size(13).font_semibold().text_color(t.foreground).child(item.title || item.name))
          .child(this.line(t, item.summary || item.state, !connected)))
        .children((item.actions ?? []).filter((a) => LABEL[a]).map((a) => {
          // Disconnect takes a second click: it undoes what the person set up (for the Duet, a sign-in).
          const id = a + ":" + item.name;
          const label = this.confirm === id ? "Confirmar" : a === "connect" && this.waiting === item.name ? "Aguardando…" : LABEL[a];
          return this.button(t, id, label, (cx) => {
            if (a === "disconnect" && this.confirm !== id) { this.confirm = id; cx.notify(); return; }
            this.confirm = null;
            this.action(item, a, cx);
          });
        })))
      .when((item.details ?? []).length > 0, (el) => el.child(this.line(t, item.details.join(" · "), true)))
      .when(!!item.url, (el) => el.child(h_flex().gap(8).items_center()
        .child(div().flex_1().min_w(0).text_size(12).text_color(t.foreground).selectable().child(item.url))
        .child(this.button(t, "copy:" + item.name, this.copied === item.name ? "Copiado" : "Copiar", (cx) => {
          cx.write_to_clipboard(item.url);
          this.copied = item.name;
          cx.notify();
        }))));
  }

  render() {
    const t = theme();
    return v_flex().size_full().bg(t.popover).p(18).gap(10)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(16).font_semibold().text_color(t.foreground).child("Integrações"))
        .child(div().id("integrations-refresh").p(5).rounded(5).cursor_pointer().hover((s) => s.bg(t.hover)).tooltip("Atualizar")
          .on_click((_e, cx) => this.refresh(cx))
          .child(this.busy === "refresh" ? svg(ICON("spinner")).size(13).text_color(t.muted).spin(900) : div().text_size(12).text_color(t.muted).child("↻")))
        .child(div().id("integrations-close").p(5).rounded(5).cursor_pointer().hover((s) => s.bg(t.hover)).tooltip("Fechar")
          .on_click(() => closeOverlay(props().overlay)).child(svg(ICON("x")).size(13).text_color(t.muted))))
      .when(!!this.error, (el) => el.child(this.line(t, this.error)))
      .when(!!this.message, (el) => el.child(this.line(t, this.message)))
      .child(v_flex().flex_1().min_h(0).gap(10).overflow_y_scrollbar()
        .when(!!this.account, (el) => el.child(this.accountRow(t, this.account)))
        .when(this.items?.length === 0 && !this.error, (el) => el.child(this.line(t, "O mm não listou integrações.", true)))
        .children((this.items ?? []).map((item) => this.row(t, item))));
  }
}
