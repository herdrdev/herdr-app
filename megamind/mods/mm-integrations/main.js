import { View, div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { exec, home, theme, checking, props, closeOverlay } from "herdr";
import { join } from "path";

// Integrations: the Duet connector (owner permission per company, expiry,
// renewal) and mm as the MCP server of Codex and Muse Code. Everything goes
// through `mm integrations`, the same steps as the CLI.
const ICON = (name) => "mods/workspace-chrome/" + name + ".svg";
const GRANT = { active: "ativa", expiring: "vence em breve", expired: "vencida", revoked: "revogada", none: "não concedida", unavailable: "não consultada" };
const CLIENT = { configured: "configurado", not_configured: "não configurado", error: "erro", unknown: "?" };

async function mmPath() {
  const r = await exec("/usr/bin/which", ["mm"], { timeout: 1500 }).catch(() => null);
  return r?.code === 0 ? r.stdout.trim() : join(home(), ".local", "bin", "mm");
}

async function mm(args) {
  const r = await exec(await mmPath(), args, { timeout: 30000 });
  if (r.code !== 0) throw Error((r.stderr || r.stdout || "mm failed").trim().split("\n").pop());
  return r.stdout;
}

export default class MegamindIntegrations extends View {
  init(_props, cx) {
    this.report = null;
    this.error = null;
    this.busy = null;
    if (checking()) return;
    cx.timer.after(0, (cx) => this.refresh(cx));
  }

  refresh(cx) {
    this.busy = "refresh";
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.report = JSON.parse(await mm(["integrations", "--json"]));
      } catch (e) {
        this.error = /unknown command|usage/i.test(e.message) ? "Atualize o mm para ver as integrações." : e.message;
      }
      this.busy = null;
      cx.notify();
    });
  }

  action(id, args, cx) {
    if (this.busy) return;
    this.busy = id;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try { await mm(args); } catch (e) { this.error = e.message; }
      this.busy = null;
      this.refresh(cx);
    });
  }

  button(t, id, label, onClick) {
    return div().id(id).flex_none().px(10).py(4).rounded(5).text_size(12).cursor_pointer()
      .bg(t.hover).hover((s) => s.bg(t.selection ?? t.hover)).text_color(t.foreground)
      .on_click((_e, cx) => onClick(cx))
      .child(this.busy === id ? "…" : label);
  }

  section(t, title, ...rows) {
    return v_flex().gap(4).p(10).rounded(6).border_1().border_color(t.border)
      .child(div().text_size(13).font_semibold().text_color(t.foreground).child(title))
      .children(rows);
  }

  line(t, text, muted) {
    return div().text_size(12).text_color(muted ? t.muted : t.foreground).child(text);
  }

  render() {
    const t = theme();
    const r = this.report;
    const duet = r?.duet;
    const grants = duet?.grants ?? [];
    const client = (key, title) => {
      const c = r?.[key];
      const state = c?.state ?? "unknown";
      return this.section(t, title,
        h_flex().gap(8).items_center()
          .child(div().flex_1().text_size(12).text_color(state === "configured" ? t.foreground : t.muted).child("mm como servidor MCP: " + (CLIENT[state] ?? state)))
          .when(state !== "configured", (el) => el.child(this.button(t, "install-" + key, "Configurar", (cx) => this.action("install-" + key, ["integrations", key, "--install"], cx)))),
        ...(c?.files ?? []).slice(0, 2).map((f) => this.line(t, f.File, true)));
    };
    return v_flex().size_full().bg(t.popover).p(18).gap(10)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(16).font_semibold().text_color(t.foreground).child("Integrações"))
        .child(div().id("integrations-refresh").p(5).rounded(5).cursor_pointer().hover((s) => s.bg(t.hover)).tooltip("Atualizar")
          .on_click((_e, cx) => this.refresh(cx))
          .child(this.busy === "refresh" ? svg(ICON("spinner")).size(13).text_color(t.muted).spin(900) : div().text_size(12).text_color(t.muted).child("↻")))
        .child(div().id("integrations-close").p(5).rounded(5).cursor_pointer().hover((s) => s.bg(t.hover)).tooltip("Fechar")
          .on_click(() => closeOverlay(props().overlay)).child(svg(ICON("x")).size(13).text_color(t.muted))))
      .when(!!this.error, (el) => el.child(this.line(t, this.error)))
      .child(v_flex().flex_1().min_h(0).gap(10).overflow_y_scrollbar()
        .child(this.section(t, "Duet (Claude) · conector Megamind",
          this.line(t, "1. No Claude: Settings › Connectors › Add custom connector, nome Megamind:", true),
          this.line(t, duet?.connector ?? "https://mainframe.ogtecnologia.com.br/megamind/mcp"),
          this.line(t, "2. No login, vincule cada empresa e a Conta Megamind (sessões pessoais).", true),
          this.line(t, "3. Permissão de dono por empresa (o Duet age como você):", true),
          ...grants.map((g) => this.line(t, `${g.name || g.company}: ${GRANT[g.state] ?? g.state}` +
            (g.expires_at && (g.state === "active" || g.state === "expiring") ? `, vence ${new Date(g.expires_at).toLocaleDateString()} (${g.days_left} dias)` : ""), g.state !== "active")),
          h_flex().pt(4).child(this.button(t, "renew-duet", "Renovar permissão de dono", (cx) => this.action("renew-duet", ["integrations", "duet", "--renew"], cx)))))
        .child(client("codex", "Codex"))
        .child(client("muse", "Muse Code")));
  }
}
