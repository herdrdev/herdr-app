// bond-status: the bond layout's status bar (P6 criterion 4). At a glance: whether the
// orchestrator's API answers, the GitHub credential (D20), Azure DevOps and Jira when they
// are configured, bond-app's and hc's versions against the minimums bond-app is tested
// with (and a newer bond-app waiting for a restart), and how many runs are active.
// Clicking the API, GitHub, Azure or Jira item opens its section of Settings.
// It only reads: GET /health (no token), /settings/{github,azure-devops,jira} and /runs,
// every 5 s. A token problem (no token file, a rotated token: 401) is told apart from the
// API being down.
import { View, div } from "gpui-kit";
import { h_flex } from "gpui-base";
import { theme, updates, openOverlay, run, exec, checking, t } from "herdr";
import { api, health, updateCommand } from "./api.js";
import { UI, settingsOverlay, stateColor } from "./brand.js";
import { statusSummary, updateNotice, compareVersions, MIN_HERDR_APP, MIN_HC, POLL_MS } from "./model.js";

/** A text of this mod (defaults/i18n/<language>/bond-status.json). */
const tr = (key, vars) => t(`bond-status.${key}`, vars);

export default class BondStatus extends View {
  init(_props, cx) {
    this.state = { api: null, github: null, runs: null }; // null: not known yet
    this.appInstalled = null; // bond-app on disk, when newer than the running window
    if (!checking()) {
      cx.spawn(async (cx) => {
        try {
          const r = await exec("bond-app", ["--version"], { on: null, timeout: 5000 });
          this.appInstalled = /(\d+\.\d+\.\d+)/.exec(String(r?.stdout ?? ""))?.[1] ?? null;
          cx.notify();
        } catch {}
      });
    }
    this.refresh(cx);
    cx.timer.every(POLL_MS, (cx) => this.refresh(cx));
  }

  refresh(cx) {
    if (this.refreshing) return;
    this.refreshing = true;
    cx.spawn(async (cx) => {
      const next = { api: null, github: null, runs: null, error: null };
      try {
        await health();
        next.api = { ok: true };
        try {
          const [github, runs, azure, jira, updates] = await Promise.all([
            api("/settings/github"), api("/runs"),
            api("/settings/azure-devops").catch(() => null), api("/settings/jira").catch(() => null),
            api("/system/updates").catch(() => null),
          ]);
          next.updates = updates;
          next.github = github ?? { configured: false };
          next.runs = runs ?? [];
          next.azure = azure;
          next.jira = jira;
        } catch (e) {
          next.error = String(e?.message ?? e);
        }
      } catch (e) {
        next.api = { ok: false, error: String(e?.message ?? e) };
      } finally {
        this.refreshing = false;
      }
      this.state = next;
      cx.notify();
    });
  }

  /** «Update»: `bond-app update` in a space of its own on this computer (never a run's). */
  runUpdate() {
    try {
      run("space.new", { name: "bond-orchestrator update", machine: "", argv: updateCommand() });
    } catch {}
  }

  openSettings(section) {
    openOverlay(settingsOverlay(section ? { section } : {}));
  }

  item(id, dot, text, color, onClick) {
    const t = theme();
    return h_flex().id(id).flex_none().gap(6).items_center().px(6).h(20).rounded(UI.radius)
      .font_family("JetBrains Mono")
      .when(Boolean(onClick), (el) => el.cursor_pointer().hover((s) => s.bg(t.hover)).on_click(() => onClick()))
      .when(Boolean(dot), (el) => el.child(div().size(6).rounded(3).flex_none().bg(dot)))
      .child(div().text_color(color ?? t.muted).child(text));
  }

  render() {
    const t = theme();
    const u = updates();
    const s = statusSummary(this.state, { app: u?.app?.version ?? null, core: u?.core?.version ?? null, appReady: u?.app?.ready ?? null, appInstalled: this.appInstalled }, tr);
    const upd = updateNotice(this.state.updates, tr);
    const tone = { ok: stateColor(t, "running"), warn: t.bond_blocked ?? t.blocked, bad: t.blocked, unknown: t.dim };
    const version = (name, have, min) => {
      const ok = have && compareVersions(have, min) >= 0;
      return this.item(`st-${name}`, null, ok ? `${name} ${have}` : tr("version.below_min", { name, version: have ?? "?", min }), ok ? t.dim : t.blocked);
    };
    return h_flex().id("bond-status").size_full().px(8).gap(4).items_center().bg(t.chrome)
      .border_t(1).border_color(t.border).text_size(UI.text.small).font_family("JetBrains Mono").text_color(t.muted)
      .child(this.item("st-api", tone[s.api.tone], s.api.text, null, () => this.openSettings("orchestrator")))
      .child(this.item("st-github", tone[s.github.tone], s.github.text, null, () => this.openSettings("github")))
      .when(Boolean(s.azure), (el) => el.child(this.item("st-azure", tone[s.azure.tone], s.azure.text, null, () => this.openSettings("azure"))))
      .when(Boolean(s.jira), (el) => el.child(this.item("st-jira", tone[s.jira.tone], s.jira.text, null, () => this.openSettings("jira"))))
      .child(this.item("st-runs", s.runs.active > 0 ? stateColor(t, "running") : t.dim, s.runs.text, null, null))
      .child(div().flex_1())
      .when(Boolean(upd), (el) => el.child(this.item("st-bond-update", t.accent, upd.text, t.accent, () => this.runUpdate())))
      .when(Boolean(s.versions.appNewer), (el) => el.child(this.item("st-app-update", t.accent,
        tr(s.versions.appRestart ? "app.restart" : "app.installed", { version: s.versions.appNewer }),
        t.accent, s.versions.appRestart ? () => run("app.update") : null)))
      .child(version("bond-app", s.versions.app, MIN_HERDR_APP))
      .child(version("hc", s.versions.core, MIN_HC));
  }
}
