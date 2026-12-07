// bond-settings: bond-app's settings in bond-app (P3 criterion 5, D7). Which agents have
// a credential and which don't, renewing one, and rebuilding the runner image, with the
// same API the web board of P2 used.
//
// P6: a side panel of the bond layout that folds away (node `settings`, toggled from the
// title bar or the status bar; its ✕ hides it). The versions moved to the status bar.
//
// W-P2: the setup wizard lives here too (D-W1): { view: "wizard", step } opened as an
// overlay — 1 agents, 2 credentials, 3 GitHub, 4 image — and the panel gained a
// «Configuración» section (GET/PUT /setup) with «Reabrir asistente» (D-W2).
//
// W-P3: pi's credential dialog is a builder, not a JSON paste: «modelo local /
// OpenAI-compatible» asks provider name, base URL, optional API key and model ids and
// builds the models.json itself (pi-models.js); the full-JSON paste stays as «modo
// avanzado», and any pasted JSON is parsed before saving.
//
// W-P4: nobody types model ids. With a base URL, «Cargar del provider» asks the
// orchestrator to proxy GET {base}/models (POST /setup/models — the key never goes to
// the log) and the ids arrive as a checkbox list; if the network fails the textarea
// stays the way in. Among the checked ones one model is picked «para sugerencias»
// (heuristic free → cheap → first, or «sin sugerencias»); the choice is saved with
// PUT /setup { suggestions_model } and the orchestrator injects it per run as
// ~/.pi/agent/supi/config.json next to the models.json.
//
// Plan bond-app-ajustes-imagen P1: Ajustes is no longer a side panel of the layout but a
// modal dialog with a section list on the left (Orquestador · Agentes · GitHub · Imagen ·
// Avanzado), each with a mark when something needs the person. The wizard is the same
// dialog walked step by step (Agentes → GitHub → Imagen): one interface, not two.
//
// Props: { view: "settings", section? } (the dialog, the default), { view: "wizard", step }
// (first launch), { view: "credential", agent, provider } or { view: "agy-login", agent }
// for the dialogs each agent row opens on top.
import { View, div, svg, image } from "gpui-kit";
import { v_flex, h_flex, InputState, Input, TextareaState, Textarea } from "gpui-base";
import { props, theme, openOverlay, closeOverlay, notify, shared, setShared, exec, run, t } from "herdr";
import { api, diagnose, health, resetToken, startCommand, updateCommand, diagnoseCommand, apiUrl } from "./api.js";
import { UI, stateColor } from "./brand.js";
import { buildPiModelsDoc, validateConfigJson, normalizeBaseUrl, parseModelIds, suggestSuggestionModel, suggestDefaultModel, toggleModelLine } from "./pi-models.js";

const RELOAD_KEY = "bond.settings.reload";

/** A text of this mod (defaults/i18n/<language>/bond-settings.json). Module-level, so the
 *  views' `const t = theme()` never shadows it. */
const tr = (key, vars) => t(`bond-settings.${key}`, vars);

/** DOM-safe id fragment for a provider model id (they carry :, / and spaces). */
const slug = (s) => String(s).replace(/[^A-Za-z0-9_.-]/g, "_");

/**
 * Agents whose credential comes from a login driven in a throwaway container (the
 * orchestrator's /settings/<agent>/login/* API) instead of a pasted config.
 */
const LOGIN_AGENTS = ["agy", "claude", "codex", "copilot", "azure"];
const isLogin = (agent) => LOGIN_AGENTS.includes(agent);

/** The texts of an agent's login dialog, in Bond's language. */
function loginText(agent) {
  const k = (name, vars) => tr(`login.${agent}.${name}`, vars);
  return {
    title: k("title"),
    intro: k("intro"),
    starting: k("starting"),
    startingSub: k("starting_sub"),
    placeholder: agent === "codex" ? "http://127.0.0.1:1455/auth/callback?code=…" : agent === "agy" || agent === "claude" ? k("placeholder") : "",
    step2: k("step2"),
    authenticating: k("authenticating"),
    success: (email) => (agent === "claude"
      ? k("success", { date: new Date(Date.now() + 365 * 86400000).toISOString().slice(0, 10) })
      : email ? k("success_email", { email }) : k("success")),
    successSub: k("success_sub"),
  };
}

/** The dialog's sections, in order; the wizard walks WIZARD_STEPS of them. */
export const SECTIONS = [
  { id: "orchestrator" },
  { id: "agents" },
  { id: "github" },
  { id: "azure" },
  { id: "jira" },
  { id: "image" },
  { id: "advanced" },
];
/** A section's name in the navigation (and the wizard's «integrations» step). */
const sectionLabel = (id) => tr(`section.${id}`);
export const WIZARD_STEPS = ["agents", "github", "integrations", "image"];

/** Agents whose tickets block without a credential (their login is driven here). */
const BLOCKING = new Set(["agy", "claude"]);
const DAY = 86400000;

/** Program icon of an agent (herdr's icons), as in the Agentes panel; null → initials. */
const AGENT_ICONS = { pi: true, antigravity: false, claude: false, codex: false, copilot: true };
const ICON_ALIASES = { agy: "antigravity" };
function agentIcon(agent) {
  const name = ICON_ALIASES[agent] ?? agent;
  return Object.prototype.hasOwnProperty.call(AGENT_ICONS, name) ? { icon: `icons/${name}.svg`, tint: AGENT_ICONS[name] } : null;
}

/** Debian package names, as the orchestrator and setup.sh accept them. */
const APT_RE = /^[a-z0-9][a-z0-9+.-]{1,62}$/;

/** Selected agents the image does not carry (the image needs a rebuild to run them). */
export function missingInImage(setup) {
  const img = setup?.image;
  if (!img?.present || !Array.isArray(img.agents)) return [];
  return (setup.agents_selected ?? []).filter((a) => !img.agents.includes(a));
}

/** «⚠ n» / «⟳» marks of each section from the loaded state; null when nothing is pending. */
export function sectionMarks({ conn, setup, creds, jira, now = Date.now() }) {
  const marks = {};
  if (conn && conn.state !== "ok") marks.orchestrator = { mark: "⚠", tone: "error" };
  if (setup) {
    const byAgent = new Map((creds ?? []).map((c) => [c.agent, c]));
    const pending = (setup.agents_selected ?? []).filter((a) => {
      const st = (setup.agents ?? []).find((x) => x.agent === a);
      const exp = byAgent.get(a)?.expires_at;
      return !st?.configured || (exp && Date.parse(exp) - now < 30 * DAY);
    }).length + missingInImage(setup).length;
    if (!(setup.agents_selected ?? []).length) marks.agents = { mark: "⚠", tone: "error" };
    else if (pending) marks.agents = { mark: `⚠ ${pending}`, tone: "waiting" };
    if (!setup.github?.configured) marks.github = { mark: "⚠", tone: "error" };
    if (!setup.image?.present) marks.image = { mark: "⚠", tone: "error" };
    else if (setup.image.stale || missingInImage(setup).length) marks.image = { mark: "⟳", tone: "waiting" };
  }
  if (jira?.invalid) {
    marks.jira = { mark: "⚠", tone: "error" };
  }
  return marks;
}

export default class BondSettings extends View {
  init(_props, cx) {
    const p = props() ?? {};
    this.view = p.view ?? "settings";
    this.busy = false;
    this.error = null;
    this.handle = cx.focus_handle();
    if (this.view === "credential") {
      // W-P3: pi gets the provider builder by default (the user rejected making people
      // hand-write models.json); the raw JSON paste stays as «modo avanzado». The other
      // agents only have the paste, as before.
      this.isPi = p.agent === "pi";
      this.advanced = !this.isPi;
      this.piName = InputState.new({ placeholder: tr("pi.name_placeholder"), value: p.provider ?? "" });
      this.piUrl = InputState.new({ placeholder: tr("pi.url_placeholder") });
      this.piKey = InputState.new({ placeholder: tr("pi.key_placeholder") });
      this.piModels = TextareaState.new({ placeholder: tr("pi.models_placeholder") });
      this.piModels.set_rows(4);
      // W-P4: the model multiselector. The textarea stays the source of truth of the
      // checked ids (criterion 2: only the marked models reach models.json); «Cargar del
      // provider» fills the list through the orchestrator's proxy.
      this.piModelList = null; // ids loaded from the provider
      this.piListBusy = false;
      this.piListError = null; // network problems: aviso, and manual entry stays open
      this.piSuggest = undefined; // undefined = untouched (the heuristic proposes); "" = «sin sugerencias»
      this.piSavedSuggestions = null; // suggestions_model as the orchestrator has it (GET /setup)
      this.piDefault = undefined; // undefined = untouched; "" = «sin modelo por defecto»
      this.piSavedDefault = null; // default_model as the orchestrator has it (GET /setup)
      this.piProviderName = String(p.provider ?? "").trim(); // fallback prefix for full ids
      // W-P5: the list loads by itself when the URL field loses focus (no button), and
      // a small animated line marks the wait.
      this.piLoadedUrl = null; // base URL the current list (or its error) reflects
      this.piSpin = 0;
      this.piUrl.on("blur", (_ev, cx) => {
        const url = normalizeBaseUrl(this.piUrl.value());
        if (!url || url === this.piLoadedUrl || this.piListBusy) return;
        this.loadPiModels(cx);
      });
      cx.timer.every(220, (cx) => {
        if (!this.piListBusy) return;
        this.piSpin = (this.piSpin + 1) % 4;
        cx.notify();
      });
      cx.spawn(async (cx) => {
        try {
          const s = await api("/setup");
          if (typeof s?.suggestions_model === "string") this.piSavedSuggestions = s.suggestions_model;
          if (typeof s?.default_model === "string") this.piSavedDefault = s.default_model;
          if (Array.isArray(s?.models) && s.models.length > 0 && !this.piModels.value().trim()) {
            let currentProv = this.piName.value().trim() || this.piProviderName;
            if (!currentProv) {
              const firstSlash = s.models[0].indexOf("/");
              if (firstSlash > 0) {
                currentProv = s.models[0].slice(0, firstSlash);
                this.piName.set_value(currentProv);
                this.piProviderName = currentProv;
              }
            }
            const bareModels = s.models.map((m) => {
              if (currentProv && m.startsWith(`${currentProv}/`)) {
                return m.slice(currentProv.length + 1);
              }
              const slash = m.indexOf("/");
              return slash >= 0 ? m.slice(slash + 1) : m;
            });
            this.piModels.set_value(bareModels.join("\n"));
          }
          cx.notify();
        } catch {
          /* orchestrator unreachable: the form works without the saved choice */
        }
      });
      this.provider = InputState.new({ placeholder: tr("cred.provider_placeholder"), value: p.provider ?? "" });
      this.config = TextareaState.new({ placeholder: tr("cred.config_placeholder") });
      this.config.set_rows(8);
      if (this.advanced) this.config.focus();
      else this.piName.focus();
      return;
    }
    if (this.view === "agy-login") {
      this.loginAgent = isLogin(p.agent) ? p.agent : "agy";
      this.agyUserCode = null;
      this.agyDevice = false;
      this.agyAuto = false; // codex: the orchestrator catches the browser's return
      this.agyShowPaste = false; // the paste fallback, opened on demand
      this.agyStatus = "starting";
      this.agyUrl = null;
      this.agyEmail = null;
      this.agyError = null;
      this.agyCode = InputState.new({ placeholder: loginText(this.loginAgent).placeholder });
      this.agyBusy = false;
      this.startAgyLogin(cx);
      cx.timer.every(800, (cx) => {
        if (this.agyStatus === "success" || this.agyStatus === "error") return;
        this.pollAgyStatus(cx);
      });
      return;
    }

    this.creds = [];
    this.toolSelection = null; // the tool groups while their PUT /setup is in flight
    // Plan bond-app-azure-jira P1: Azure DevOps (Azure Repos). The PAT field never shows the
    // stored one; an empty PAT with a stored credential only changes the switch.
    this.azureDevOps = null;
    this.azureTenant = InputState.new({ placeholder: tr("azure.tenant_placeholder") });
    this.azureTenantLoaded = false;
    this.azureOrg = InputState.new({ placeholder: tr("azure.org_placeholder") });
    this.azurePat = InputState.new({ placeholder: tr("azure.pat_placeholder") });
    this.azurePat.set_masked(true);
    this.azureAgents = true;
    this.azureBusy = false;
    this.azureOrgLoaded = false;
    this.rbStatus = null; // GET /system/rebuild: { running, step, total, detail, ok, error }
    this.aptInput = InputState.new({ placeholder: tr("image.apt_placeholder") });
    this.aptLoaded = null; // what the field was filled with, so polling never overwrites typing
    this.loadError = null;
    this.github = null; // what the orchestrator has stored: { configured, login }
    this.ghLocal = null; // the host's gh session: { installed, login, ok }
    this.ghBusy = false;
    this.jira = null;
    this.favorites = null; // ★ repos of the new-ticket dialog (GET /repos/favorites)
    this.favBusy = false;
    this.jiraSite = InputState.new({ placeholder: tr("jira.site_placeholder") });
    this.jiraEmail = InputState.new({ placeholder: tr("jira.email_placeholder") });
    this.jiraToken = InputState.new({ placeholder: tr("jira.token_placeholder") });
    this.jiraAgentsEnabled = true;
    this.jiraBusy = false;
    this.jiraError = null;
    this.setup = null; // W-P2 «Configuración»: el agregado de GET /setup
    this.conn = null; // «Orquestador»: { state, detail } de diagnose()
    this.connBusy = null; // "reconnect" | "restart" | "start" mientras dura la acción
    // LOOP P1 (issue #2): the loop defaults (GET/PUT /settings/loop).
    this.loopMax = InputState.new({ value: "10", placeholder: "10" });
    this.loopStall = InputState.new({ value: "3", placeholder: "3" });
    this.loopMsg = null;
    this.loopLoaded = false;
    this.doctor = null; // GET /doctor: informe de doctor sin secretos
    this.doctorBusy = false;
    this.doctorError = null;
    this.doctorLoaded = false;
    this.cleanup = null;
    this.cleanupBusy = false;
    this.cleanupMsg = null;
    this.cleanupLoaded = false;
    // Every piece of progress lives in the orchestrator (selection, credentials, gh), so
    // Esc never loses anything: the dialog reopens showing the real state (D-W2).
    this.wizSelection = null; // the selection while its PUT /setup is in flight
    this.rbBusy = false;
    // Wizard: steps 1..4 over WIZARD_STEPS; settings: the asked section, else the first
    // one with something pending once the state arrives (null until then).
    this.step = Math.min(WIZARD_STEPS.length, Math.max(1, Number(p.step) || 1));
    this.section = SECTIONS.some((x) => x.id === p.section) ? p.section : null;
    this.seenReload = shared(RELOAD_KEY) ?? null;
    this.load(cx);
    cx.timer.every(1000, (cx) => {
      if (this.rbBusy || this.rbStatus?.running) this.loadRebuildStatus(cx);
      const marker = shared(RELOAD_KEY) ?? null;
      if (marker !== this.seenReload) {
        this.seenReload = marker;
        this.load(cx);
      }
    });
    cx.timer.every(5000, (cx) => this.load(cx));
  }

  // Re-reads everything the dialog shows (the aggregate, the credential dates, gh), so a
  // credential saved in its own dialog on top shows up here without reopening.
  load(cx) {
    if (!this.doctorLoaded) {
      this.doctorLoaded = true;
      this.loadDoctor(cx);
      this.loadUpdates(cx);
    }
    if (!this.hbLoaded) {
      this.hbLoaded = true;
      this.loadHostBrowser(cx, false);
    }
    if (!this.cleanupLoaded) {
      this.cleanupLoaded = true;
      this.loadCleanup(cx);
    }
    if (!this.loopLoaded) {
      this.loopLoaded = true;
      cx.spawn(async (cx) => {
        try {
          const d = await api("/settings/loop");
          if (d) {
            this.loopMax.set_value(String(d.max_iterations));
            this.loopStall.set_value(String(d.stall_iterations));
          }
        } catch {}
        cx.notify();
      });
    }
    cx.spawn(async (cx) => {
      if (!this.connBusy) this.conn = await diagnose();
      try {
        this.creds = (await api("/settings/credentials")) ?? [];
        this.github = (await api("/settings/github")) ?? { configured: false };
        this.azureDevOps = (await api("/settings/azure-devops")) ?? { configured: false };
        this.azureLogin = (await api("/settings/azure-login")) ?? { configured: false };
        this.jira = (await api("/settings/jira")) ?? { configured: false };
        if (!this.favBusy) this.favorites = (await api("/repos/favorites"))?.favorites ?? [];
        if (this.jira?.configured) {
          if (!this.jiraSite.value()) this.jiraSite.set_value(this.jira.site ?? "");
          if (!this.jiraEmail.value()) this.jiraEmail.set_value(this.jira.email ?? "");
          this.jiraAgentsEnabled = this.jira.agents_enabled !== false;
        }
        if (!this.wizSelection && !this.toolSelection) this.setup = (await api("/setup")) ?? null;
        if (this.setup && this.aptLoaded === null) {
          this.aptLoaded = (this.setup.apt_extra ?? []).join(" ");
          this.aptInput.set_value(this.aptLoaded);
        }
        this.loadError = null;
      } catch (e) {
        this.loadError = String(e?.message ?? e);
      }
      this.ghLocal = await this.ghSession();
      try {
        this.rbStatus = (await api("/system/rebuild")) ?? null;
      } catch {}
      if (!this.section) {
        const marks = sectionMarks({ conn: this.conn, setup: this.setup, creds: this.creds });
        this.section = ["orchestrator", "agents", "github", "image"].find((id) => marks[id]) ?? "agents";
      }
      cx.notify();
    });
  }

  /** «Hay versión nueva»: what the orchestrator learnt from npm; «Comprobar ahora» asks again. */
  loadUpdates(cx, force = false) {
    this.updatesBusy = force;
    cx.spawn(async (cx) => {
      try {
        this.updates = await api("/system/updates", force ? { method: "POST", body: {} } : undefined);
      } catch {}
      this.updatesBusy = false;
      cx.notify();
    });
  }

  /** `bond-app update` in a space of its own on this computer: bond-app, bond, mods and service. */
  runUpdate() {
    this.runInSpace("bond-orchestrator update", updateCommand(), tr("versions.updating"));
  }

  /**
   * A bond-app command in a space of its own on this computer. Ajustes closes first: the space
   * would open behind the dialog (and `diagnose --issue` asks there before sending anything).
   */
  runInSpace(name, argv, message) {
    const overlay = props()?.overlay;
    try {
      if (overlay) closeOverlay(overlay);
      run("space.new", { name, machine: "", argv, focus: true });
      notify({ title: name, body: message, level: "info" });
    } catch (e) {
      notify({ title: tr("space.open_failed", { name }), body: String(e?.message ?? e), level: "error" });
    }
  }

  /** «Exportar diagnóstico» / «Abrir issue»: bond-app diagnose in a space of its own (works with the orchestrator down). */
  runDiagnose(issue) {
    this.runInSpace(issue ? "bond-orchestrator issue" : "bond-orchestrator diagnose", diagnoseCommand(issue), issue
      ? tr("diagnose.issue_hint")
      : tr("diagnose.zip_hint"));
  }

  /** «Navegador del host»: its state, and «Abrir» (POST) starts its Chrome to sign in. */
  loadHostBrowser(cx, open) {
    this.hbBusy = open;
    this.hbError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.hb = await api(open ? "/host-browser/open" : "/host-browser", open ? { method: "POST", body: {} } : {});
      } catch (e) {
        this.hbError = String(e?.message ?? e);
      }
      this.hbBusy = false;
      cx.notify();
    });
  }

  loadCleanup(cx) {
    if (this.cleanupBusy) return;
    this.cleanupBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.cleanup = (await api("/cleanup")) ?? null;
      } catch (e) {
        this.cleanupMsg = { text: String(e?.message ?? e), error: true };
      } finally {
        this.cleanupBusy = false;
      }
      cx.notify();
    });
  }

  runCleanupNow(cx, includeDanglingImages) {
    if (this.cleanupBusy) return;
    this.cleanupBusy = true;
    this.cleanupMsg = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await api("/cleanup", {
          method: "POST",
          body: { include_dangling_images: Boolean(includeDanglingImages) },
        });
        const r = res?.removed ?? {};
        const parts = [];
        for (const [field, name] of [["containers", "containers"], ["volumes", "volumes"], ["networks", "networks"], ["machines", "machines"], ["captures", "captures"], ["dangling_images", "images"]]) {
          if (r[field]) parts.push(tr(`cleanup.count.${name}`, { count: r[field] }));
        }
        const errors = res?.errors?.length ?? 0;
        const items = parts.join(", ");
        this.cleanupMsg = {
          text: parts.length
            ? (errors ? tr("cleanup.removed_errors", { items, errors }) : tr("cleanup.removed", { items }))
            : (errors ? tr("cleanup.nothing_errors", { errors }) : tr("cleanup.nothing")),
          error: Boolean(res?.errors?.length),
        };
        this.cleanup = (await api("/cleanup")) ?? null;
      } catch (e) {
        this.cleanupMsg = { text: String(e?.message ?? e), error: true };
      } finally {
        this.cleanupBusy = false;
      }
      cx.notify();
    });
  }

  cleanupBlock() {
    const t = theme();
    const c = this.cleanup;
    const totalOrphans = c
      ? (c.containers?.length ?? 0) + (c.volumes?.length ?? 0) + (c.networks?.length ?? 0) + (c.captures?.length ?? 0)
      : 0;
    const summary = !c
      ? (this.cleanupBusy ? tr("common.checking") : "—")
      : totalOrphans === 0 && (c.dangling_images ?? 0) === 0
        ? tr("cleanup.none")
        : tr("cleanup.summary", { containers: c.containers?.length ?? 0, volumes: c.volumes?.length ?? 0, networks: c.networks?.length ?? 0, captures: c.captures?.length ?? 0, images: c.dangling_images ?? 0 });
    return v_flex().id("cleanup-block").gap(8)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(tr("cleanup.title")))
        .child(this.button("cleanup-refresh", this.cleanupBusy ? tr("common.checking") : tr("cleanup.check"), false, (cx) => this.loadCleanup(cx)))
        .child(this.button("cleanup-run", tr("cleanup.run"), false, (cx) => this.runCleanupNow(cx, false)))
        .when(Boolean(c?.dangling_images), (el) => el.child(this.button("cleanup-run-images", tr("cleanup.run_images"), false, (cx) => this.runCleanupNow(cx, true)))))
      .child(div().id("cleanup-summary").text_size(UI.text.small).text_color(t.muted).child(summary))
      .when(Boolean(this.cleanupMsg), (el) => el.child(div().id("cleanup-msg").text_size(UI.text.small).text_color(this.cleanupMsg?.error ? t.blocked : t.dim).child(this.cleanupMsg?.text ?? "")))
      .child(this.note(tr("cleanup.note")));
  }

  hostBrowserBlock() {
    const t = theme();
    const hb = this.hb;
    const state = !hb ? "…"
      : !hb.chrome ? tr("host_browser.no_chrome")
      : hb.mcp_running ? (hb.relays?.length ? tr("host_browser.running_relays", { count: hb.relays.length }) : tr("host_browser.running"))
      : tr("host_browser.stopped");
    return v_flex().id("host-browser-block").gap(8)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(tr("host_browser.title")))
        .child(this.button("host-browser-open", this.hbBusy ? tr("host_browser.opening") : tr("host_browser.open"), false, (cx) => this.loadHostBrowser(cx, true))))
      .child(div().text_size(UI.text.small).text_color(t.muted).child(state))
      .when(Boolean(hb?.error || this.hbError), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(String(hb?.error || this.hbError))))
      .child(this.note(tr("host_browser.note")))
      .when(Boolean(hb?.profile_dir), (el) => el.child(this.note(tr("host_browser.profile", { path: hb.profile_dir }))));
  }

  diagnoseBlock() {
    const t = theme();
    return v_flex().id("diagnose-block").gap(8)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(tr("diagnose.title")))
        .child(this.button("diagnose-zip", tr("diagnose.export"), false, () => this.runDiagnose(false)))
        .child(this.button("diagnose-issue", tr("diagnose.issue"), false, () => this.runDiagnose(true))))
      .child(this.note(tr("diagnose.note")));
  }

  versionsBlock() {
    const t = theme();
    const u = this.updates;
    const row = (id, name, p) => h_flex().id(id).gap(8).items_center()
      .child(div().w(90).flex_none().text_size(UI.text.small).font_semibold().text_color(t.foreground).child(name))
      .child(div().flex_1().text_size(UI.text.small).text_color(p?.update ? this.tone(t, "waiting") : t.muted)
        .child(!p ? "…" : !p.latest ? String(p.installed ?? "?")
          : tr(p.update ? "versions.available" : "versions.latest", { installed: p.installed ?? "?", latest: p.latest })));
    return v_flex().id("versions-block").gap(8)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(tr("versions.title")))
        .child(this.button("updates-check", this.updatesBusy ? tr("common.checking") : tr("versions.check"), false, (cx) => this.loadUpdates(cx, true)))
        .when(Boolean(u?.available), (el) => el.child(this.button("updates-run", tr("versions.update"), true, () => this.runUpdate()))))
      .child(row("version-bond-app", "bond-app", u?.bond_app))
      .child(row("version-bond", "bond", u?.bond))
      .when(Boolean(u?.error), (el) => el.child(this.note(tr("versions.npm_error", { error: u.error }))))
      .child(this.note(tr("versions.note")));
  }

  loadDoctor(cx) {
    if (this.doctorBusy) return;
    this.doctorBusy = true;
    this.doctorError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.doctor = (await api("/doctor")) ?? null;
        this.doctorError = null;
      } catch (e) {
        this.doctorError = String(e?.message ?? e);
      } finally {
        this.doctorBusy = false;
      }
      cx.notify();
    });
  }

  // D20: the host's gh session, without its token (`gh auth status --json` never prints it).
  async ghSession() {
    try {
      const r = await exec("gh", ["auth", "status", "--active", "--hostname", "github.com", "--json", "hosts"]);
      if (r.code !== 0) return { installed: true, ok: false, login: null };
      const host = (JSON.parse(r.stdout)?.hosts?.["github.com"] ?? [])[0] ?? null;
      return { installed: true, ok: host?.state === "success", login: host?.login ?? null };
    } catch {
      return { installed: false, ok: false, login: null };
    }
  }

  // «Usar mi sesión de gh»: read `gh auth token` on the host and hand it straight to the
  // orchestrator. The token lives only in this function: never stored, shown or logged.
  useGhSession(cx) {
    if (this.ghBusy) return;
    this.ghBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const r = await exec("gh", ["auth", "token", "--hostname", "github.com"]);
        if (r.code !== 0 || !r.stdout.trim()) {
          throw new Error(tr("github.gh_no_session"));
        }
        const login = this.ghLocal?.login ?? null;
        this.github = await api("/settings/github", { method: "PUT", body: { token: r.stdout.trim(), login } });
        notify({ title: tr("github.connected_notice"), body: login ? tr("github.session_of", { login }) : "", level: "success" });
      } catch (e) {
        notify({ title: tr("github.use_failed"), body: String(e?.message ?? e), level: "error" });
      } finally {
        this.ghBusy = false;
      }
      cx.notify();
    });
  }

  removeGithub(cx) {
    cx.spawn(async (cx) => {
      try {
        this.github = await api("/settings/github", { method: "DELETE" });
        notify({ title: tr("github.removed"), level: "info" });
      } catch (e) {
        notify({ title: tr("common.remove_failed"), body: String(e?.message ?? e), level: "error" });
      }
      cx.notify();
    });
  }

  ghLogin() {
    // A bond-app terminal with gh's own browser login; then «Usar mi sesión de gh».
    run("tab.new", { name: "gh auth login", argv: ["gh", "auth", "login", "--web"] });
  }

  saveCredential(cx) {
    if (this.busy) return;
    const p = props();
    let configJson;
    let provider;
    if (this.isPi && !this.advanced) {
      // W-P3: the builder produces the very document PUT /settings/credentials/pi
      // already accepts; nothing goes to the network here — an unreachable LAN URL is
      // saved as entered.
      const built = buildPiModelsDoc({
        name: this.piName.value(),
        baseUrl: this.piUrl.value(),
        apiKey: this.piKey.value(),
        modelsText: this.piModels.value(),
      }, tr);
      if (built.error) {
        this.error = built.error;
        cx.notify();
        return;
      }
      configJson = built.configJson;
      provider = built.name;
    } else {
      configJson = this.config.value().trim();
      if (!configJson) {
        this.error = tr("cred.config_empty");
        cx.notify();
        return;
      }
      const badJson = validateConfigJson(configJson, tr); // criterion 4: invalid JSON never leaves the dialog
      if (badJson) {
        this.error = badJson;
        cx.notify();
        return;
      }
      provider = this.provider.value().trim() || undefined;
    }
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await api(`/settings/credentials/${encodeURIComponent(p.agent)}`, {
          method: "PUT",
          body: { config_json: configJson, provider },
        });
        // W-P4: the suggestions model travels in PUT /setup next to the credential. It
        // is only sent when there is something to say (checked models or an explicit
        // pick), so «Renovar» without touching the selector never erases the stored one.
        if (this.isPi && !this.advanced && (this.checkedModels().length > 0 || this.piSuggest !== undefined)) {
          const cur = this.currentSuggest();
          try {
            await api("/setup", { method: "PUT", body: { suggestions_model: cur ? this.piFullId(cur) : null } });
          } catch (e) {
            notify({ title: tr("cred.saved_no_suggestions"), body: String(e?.message ?? e), level: "warning" });
          }
        }
        if (this.isPi && !this.advanced && (this.checkedModels().length > 0 || this.piDefault !== undefined)) {
          const curDef = this.currentDefault();
          const models = this.checkedModels().map((id) => this.piFullId(id));
          try {
            await api("/setup", {
              method: "PUT",
              body: {
                default_model: curDef ? this.piFullId(curDef) : null,
                models,
              },
            });
          } catch (e) {
            notify({ title: tr("cred.saved_no_default"), body: String(e?.message ?? e), level: "warning" });
          }
        }
        notify({ title: tr("cred.saved", { agent: p.agent }), level: "success" });
        setShared(RELOAD_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  // ---- W-P4: model multiselector and suggestions pick (pi dialog) -----------------------

  /** The checked model ids: the textarea lines, same list the builder will serialize. */
  checkedModels() {
    return parseModelIds(this.piModels.value());
  }

  // W-P5: pi habilita modelos como `<provider>/<id>` y supi espera ese id completo;
  // el diálogo trabaja con ids pelados y aquí se prefija con el nombre del provider.
  piFullId(id) {
    const name = this.piName.value().trim() || this.piProviderName || "pi";
    return `${name}/${id}`;
  }

  /** Current suggestions pick: the explicit one (only while its model stays checked),
   * else the saved one if still checked, else the heuristic proposal
   * (free → cheap → first) over the checked models. */
  currentSuggest() {
    const checked = this.checkedModels();
    if (this.piSuggest !== undefined) {
      if (!this.piSuggest) return null; // «sin sugerencias» explícito
      // W-P5: la elección explícita manda sobre los marcados; si su modelo se desmarcó,
      // se cae al guardado/heurística en vez de quedarse anclado en el primero.
      if (checked.includes(this.piSuggest)) return this.piSuggest;
    }
    if (this.piSavedSuggestions) {
      const saved = checked.find((id) => this.piFullId(id) === this.piSavedSuggestions || id === this.piSavedSuggestions);
      if (saved) return saved;
    }
    return suggestSuggestionModel(checked);
  }

  /** D-M1: current default working model for pi: explicit choice if still checked,
   * else saved choice if still checked, else heuristic (tools first, else first). */
  currentDefault() {
    const checked = this.checkedModels();
    if (this.piDefault !== undefined) {
      if (!this.piDefault) return null; // «sin modelo por defecto» explícito
      if (checked.includes(this.piDefault)) return this.piDefault;
    }
    if (this.piSavedDefault) {
      const saved = checked.find((id) => this.piFullId(id) === this.piSavedDefault || id === this.piSavedDefault);
      if (saved) return saved;
    }
    return suggestDefaultModel(checked);
  }

  // Ask the orchestrator to proxy GET {base}/models (POST /setup/models). The provider
  // is never reached from here directly, and a failure is only an aviso: the textarea
  // stays the manual way in (criterion 1).
  loadPiModels(cx) {
    if (this.piListBusy) return;
    const url = normalizeBaseUrl(this.piUrl.value());
    if (!url) {
      this.piListError = tr("pi.url_first");
      cx.notify();
      return;
    }
    this.piListBusy = true;
    this.piListError = null;
    this.piUrl.set_loading(true);
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const body = { base_url: url };
        const key = this.piKey.value().trim();
        if (key) body.api_key = key; // only in this request's body; never logged
        const res = await api("/setup/models", { method: "POST", body });
        this.piModelList = Array.isArray(res?.models) ? res.models : [];
        if (this.piModelList.length === 0) this.piListError = tr("pi.no_models");
      } catch (e) {
        this.piListError = tr("pi.list_failed", { error: String(e?.message ?? e) });
        this.piModelList = null;
      } finally {
        this.piLoadedUrl = url; // same URL blurring again must not nag-reload
        this.piListBusy = false;
        this.piUrl.set_loading(false);
        cx.notify();
      }
    });
  }

  // A checkbox adds or removes the id's line in the textarea (source of truth).
  togglePiModel(cx, id) {
    this.piModels.set_value(toggleModelLine(this.piModels.value(), id));
    cx.notify();
  }

  setPiSuggest(cx, id) {
    this.piSuggest = id ?? "";
    cx.notify();
    // W-P5: la elección se persiste al hacer clic (no solo al Guardar), así al reabrir
    // el diálogo sale marcada la misma y no la primera.
    cx.spawn(async () => {
      const cur = this.currentSuggest();
      try {
        await api("/setup", { method: "PUT", body: { suggestions_model: cur ? this.piFullId(cur) : null } });
      } catch {
        /* orquestador no alcanza: Guardar lo reintenta */
      }
    });
  }

  setPiDefault(cx, id) {
    this.piDefault = id ?? "";
    cx.notify();
    cx.spawn(async () => {
      const cur = this.currentDefault();
      const models = this.checkedModels().map((m) => this.piFullId(m));
      try {
        await api("/setup", {
          method: "PUT",
          body: {
            default_model: cur ? this.piFullId(cur) : null,
            models,
          },
        });
      } catch {
        /* orquestador no alcanza: Guardar lo reintenta */
      }
    });
  }

  // ---- W-P2: wizard (D-W1) -----------------------------------------------------------

  // What the orchestrator is missing; empty when complete. Used by the panel section and
  // by step 4 so the person sees what «Finalizar» would be leaving pending.
  pendingParts(s) {
    if (!s) return [tr("pending.no_data")];
    const parts = [];
    if (!s.agents_selected.length) parts.push(tr("pending.no_agents"));
    if (!(s.agents ?? []).some((a) => a.configured)) parts.push(tr("pending.no_credential"));
    if (!s.github?.configured) parts.push(tr("pending.github"));
    if (!s.image?.present) parts.push(tr("pending.image"));
    return parts;
  }

  selectedAgents() {
    return this.wizSelection ?? (this.setup?.agents_selected ?? []);
  }

  anyCredential() {
    return (this.setup?.agents ?? []).some((a) => a.configured);
  }

  toggleAgent(cx, name) {
    const sel = [...this.selectedAgents()];
    const i = sel.indexOf(name);
    if (i >= 0) sel.splice(i, 1);
    else sel.push(name);
    this.wizSelection = sel;
    this.error = null;
    cx.notify();
    // Criterio 2 del plan W-P2: cada clic guarda (PUT /setup), no esperar a finalizar;
    // cerrar con Esc nunca pierde la selección.
    if (!this.setup || this.busy) return;
    this.busy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.setup = await api("/setup", { method: "PUT", body: { agents_selected: sel } });
        this.wizSelection = null;
      } catch (e) {
        this.error = String(e?.message ?? e);
      }
      this.busy = false;
      cx.notify();
    });
  }

  wizBack(cx) {
    this.step = Math.max(1, this.step - 1);
    this.error = null;
    cx.notify();
  }

  /** Agentes needs a selection and one credential; GitHub and Imagen can stay pending. */
  wizNext(cx) {
    if (this.busy || !this.setup) return;
    if (WIZARD_STEPS[this.step - 1] === "agents") {
      if (!this.selectedAgents().length) {
        this.error = tr("wizard.need_agent");
        cx.notify();
        return;
      }
      if (!this.anyCredential()) {
        this.error = tr("wizard.need_credential");
        cx.notify();
        return;
      }
    }
    this.step = Math.min(WIZARD_STEPS.length, this.step + 1);
    this.error = null;
    cx.notify();
  }

  wizFinish(cx) {
    if (this.busy) return;
    if (!this.anyCredential()) {
      this.error = tr("wizard.finish_needs_credential");
      cx.notify();
      return;
    }
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        // setup_done only via this explicit write (W-P1); the wizard never bothers again.
        this.setup = await api("/setup", { method: "PUT", body: { setup_done: true } });
        notify({ title: tr("wizard.saved"), body: tr("wizard.saved_body"), level: "success" });
        setShared(RELOAD_KEY, Date.now());
        closeOverlay(props().overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  /** Rebuilds the runner image with the chosen agents (the orchestrator falls back to the
   *  same selection when the list is empty). Credentials are never touched. */
  rebuildImage(cx) {
    if (this.rbBusy) return;
    const agents = this.selectedAgents();
    this.rbBusy = true;
    this.rbStatus = { running: true, step: 0, total: 0, detail: tr("image.preparing"), started_at: new Date().toISOString() };
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await api("/system/rebuild", { method: "POST", body: agents.length ? { agents } : {} });
        notify({ title: tr("image.rebuilt"), body: String(res?.image ?? ""), level: "success" });
      } catch (e) {
        this.error = String(e?.message ?? e);
      }
      this.rbBusy = false;
      try {
        this.setup = (await api("/setup")) ?? this.setup;
        this.rbStatus = (await api("/system/rebuild")) ?? this.rbStatus;
      } catch {}
      cx.notify();
    });
  }

  /** Where the image build is (GET /system/rebuild): step, total and what it is doing. */
  loadRebuildStatus(cx) {
    cx.spawn(async (cx) => {
      try {
        this.rbStatus = (await api("/system/rebuild")) ?? null;
        cx.notify();
      } catch {}
    });
  }

  /** The progress bar of a build in flight: «Paso 12 de 27 · instalando…». */
  rebuildProgress() {
    const t = theme();
    const st = this.rbStatus ?? {};
    const pct = st.total ? Math.max(2, Math.min(100, Math.round((st.step / st.total) * 100))) : 2;
    const since = st.started_at ? Math.max(0, Math.round((Date.now() - Date.parse(st.started_at)) / 1000)) : 0;
    const clock = `${Math.floor(since / 60)}:${String(since % 60).padStart(2, "0")}`;
    return v_flex().id("image-progress").gap(6).p(10).rounded(UI.radius).border_1().border_color(t.border).bg(t.background)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(UI.text.small).font_semibold().text_color(t.foreground)
          .child(st.total ? tr("common.step", { step: st.step, total: st.total }) : tr("image.starting")))
        .child(div().text_size(UI.text.small).text_color(t.dim).child(clock)))
      .child(div().w_full().h(6).rounded(3).bg(t.raised).overflow_hidden()
        .child(div().h_full().rounded(3).bg(t.accent).w(`${pct}%`)))
      .child(div().id("image-progress-detail").text_size(UI.text.small).text_color(t.muted).truncate().child(st.detail || "…"));
  }

  /** Opens the credential or login dialog of an agent on top of this one. */
  openCredential(agent) {
    if (isLogin(agent) && this.imageMissing()) return;
    const c = (this.creds ?? []).find((x) => x.agent === agent);
    openOverlay({
      mod: "bond-settings", kind: "dialog", modal: true, width: 480, height: 0.92,
      props: isLogin(agent) ? { view: "agy-login", agent } : { view: "credential", agent, provider: c?.provider ?? "" },
    });
  }

  // ---- Plan bond-app-ajustes-imagen P1: the dialog ------------------------------------

  tone(t, name) {
    if (name === "ok") return stateColor(t, "running");
    if (name === "waiting") return stateColor(t, "waiting");
    if (name === "error") return t.blocked;
    return t.dim;
  }

  /** A small «● text» status line. */
  status(id, text, color) {
    return h_flex().id(id).gap(6).items_center()
      .child(div().w(7).h(7).rounded(4).bg(color))
      .child(div().text_size(UI.text.body).font_semibold().text_color(color).child(text));
  }

  sectionTitle(title, subtitle) {
    const t = theme();
    return v_flex().gap(2)
      .child(div().text_size(UI.text.title + 3).font_family(UI.fontSans).font_semibold().text_color(t.foreground).child(title))
      .when(Boolean(subtitle), (el) => el.child(div().text_size(UI.text.small).font_family(UI.fontSans).text_color(t.muted).child(subtitle)));
  }

  note(text) {
    return div().text_size(UI.text.small).font_family(UI.fontSans).text_color(theme().dim).child(text);
  }

  tipButton(id, text, primary, tip, action) {
    return this.button(id, text, primary, action).tooltip(tip);
  }

  agentBadge(agent, size = 22) {
    const t = theme();
    const pic = agentIcon(agent);
    const box = div().w(size).h(size).flex_none().rounded(6).bg(t.raised).border_1().border_color(t.border)
      .flex().items_center().justify_center();
    if (!pic) return box.child(div().text_size(UI.text.tiny).font_semibold().text_color(t.muted).child(agent.slice(0, 2)));
    const s = Math.round(size * 0.62);
    return box.child(pic.tint ? svg(pic.icon).size(s).text_color(t.foreground) : image(pic.icon).w(s).h(s));
  }

  orchestratorSection() {
    const t = theme();
    const c = this.conn;
    const labels = { ok: tr("common.connected"), down: tr("orchestrator.down"), "no-token": tr("orchestrator.no_token"), "bad-token": tr("orchestrator.bad_token"), error: tr("orchestrator.error") };
    const busy = { reconnect: tr("orchestrator.reconnecting"), restart: tr("orchestrator.restarting"), start: tr("orchestrator.starting") }[this.connBusy];
    const text = busy ?? (!c ? tr("common.checking") : labels[c.state] ?? c.state);
    const color = busy || !c ? t.dim : this.tone(t, c.state === "ok" ? "ok" : "error");
    const canRestart = c?.state === "ok" || c?.state === "error";
    const needsStart = c?.state === "down" || c?.state === "no-token";
    return v_flex().gap(12)
      .child(this.sectionTitle(sectionLabel("orchestrator"), tr("orchestrator.subtitle")))
      .child(v_flex().gap(4)
        .child(this.status("conn-status", text, color))
        .child(div().text_size(UI.text.small).text_color(t.muted).child(apiUrl())))
      .when(Boolean(c?.detail) && c?.state !== "ok" && !busy, (el) => el.child(this.note(c.detail)))
      .when(c?.state === "bad-token", (el) => el.child(this.note(tr("orchestrator.reinstall"))))
      .child(h_flex().gap(6)
        .when(needsStart, (el) => el.child(this.button("conn-start", tr("orchestrator.start"), true, (cx) => this.startOrchestrator(cx))))
        .child(this.tipButton("conn-reconnect", tr("orchestrator.reconnect"), false, tr("orchestrator.reconnect_tip"), (cx) => this.reconnect(cx)))
        .when(canRestart, (el) => el.child(this.tipButton("conn-restart", tr("orchestrator.restart"), false,
          tr("orchestrator.restart_tip"),
          (cx) => this.restartOrchestrator(cx)))));
  }

  /** One row of the Agentes section: icon, name, credential state and one action. */
  agentRow(name) {
    const t = theme();
    const s = this.setup;
    const configured = Boolean((s?.agents ?? []).find((a) => a.agent === name)?.configured);
    const c = (this.creds ?? []).find((x) => x.agent === name);
    const exp = c?.expires_at ? Date.parse(c.expires_at) : null;
    const expired = exp !== null && exp < Date.now();
    const soon = exp !== null && !expired && exp - Date.now() < 30 * DAY;
    const inImage = !missingInImage(s).includes(name);
    let text;
    let color;
    if (!configured) {
      text = BLOCKING.has(name) ? tr("agents.no_credential_blocking") : tr("agents.no_credential");
      color = this.tone(t, BLOCKING.has(name) ? "error" : "waiting");
    } else if (expired) {
      text = tr("agents.expired", { date: String(c.expires_at).slice(0, 10) });
      color = this.tone(t, "error");
    } else {
      const cred = c?.email || c?.provider || tr("agents.credential_saved");
      text = c?.expires_at ? tr("agents.credential_expires", { credential: cred, date: String(c.expires_at).slice(0, 10) }) : cred;
      color = soon ? this.tone(t, "waiting") : t.muted;
    }
    const action = !configured ? tr("agents.connect") : name === "pi" ? tr("agents.configure") : tr("agents.renew");
    return h_flex().id(`agent-row-${name}`).gap(10).items_center().px(10).py(8).rounded(UI.radius)
      .border_1().border_color(t.border).bg(t.background)
      .child(this.agentBadge(name))
      .child(v_flex().flex_1().min_w(0).gap(1)
        .child(div().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(name))
        .child(div().text_size(UI.text.small).text_color(color).truncate().child(text))
        .when(!inImage, (el) => el.child(div().id(`agent-noimage-${name}`).text_size(UI.text.small).text_color(this.tone(t, "waiting"))
          .cursor_pointer().on_click((_e, cx) => { this.goTo(cx, "image"); })
          .child(tr("agents.not_in_image")))))
      .child(this.button(`agent-cred-${name}`, action, !configured || expired, () => this.openCredential(name))
        .tooltip(name === "pi"
          ? tr("agents.pi_tip")
          : isLogin(name) ? tr("agents.login_tip", { title: loginText(name).title }) : tr("agents.paste_tip")))
      .child(div().id(`agent-remove-${name}`).w(22).h(22).rounded(UI.radius).flex().items_center().justify_center()
        .text_color(t.dim).cursor_pointer().hover((st) => st.bg(t.hover).text_color(t.foreground))
        .tooltip(tr("agents.remove_tip"))
        .on_click((_e, cx) => this.toggleAgent(cx, name)).child("✕"));
  }

  agentsSection() {
    const t = theme();
    const s = this.setup;
    if (!s) return v_flex().gap(12).child(this.sectionTitle(sectionLabel("agents"))).child(this.note(tr("common.loading")));
    const sel = this.selectedAgents();
    const others = (s.agents ?? []).map((a) => a.agent).filter((a) => !sel.includes(a));
    return v_flex().gap(12)
      .child(this.sectionTitle(sectionLabel("agents"), tr("agents.subtitle")))
      .when(sel.length === 0, (el) => el.child(this.note(tr("agents.none_chosen"))))
      .child(v_flex().gap(6).children(sel.map((name) => this.agentRow(name))))
      .when(others.length > 0, (el) => el.child(v_flex().gap(6)
        .child(div().text_size(UI.text.small).font_semibold().text_color(t.muted).child(tr("agents.add")))
        .child(h_flex().gap(6).flex_wrap().children(others.map((name) =>
          h_flex().id(`agent-add-${name}`).gap(6).items_center().h(UI.button).pl(4).pr(10).rounded(UI.radius)
            .border_1().border_color(t.border).bg(t.raised).cursor_pointer()
            .hover((st) => st.bg(t.hover))
            .on_click((_e, cx) => this.toggleAgent(cx, name))
            .child(this.agentBadge(name, 18))
            .child(div().text_size(UI.text.small).text_color(t.foreground).child(`+ ${name}`)))))))
      .child(this.note(tr("agents.note")));
  }

  githubSection() {
    const t = theme();
    const gh = this.github;
    const local = this.ghLocal;
    const stored = Boolean(gh?.configured);
    const localLine = !local
      ? tr("github.local_checking")
      : !local.installed
        ? tr("github.local_missing")
        : local.ok
          ? (local.login ? tr("github.local_session", { login: local.login }) : tr("github.local_session_unknown"))
          : tr("github.local_no_session");
    const canUse = Boolean(local?.ok) && (!stored || (local.login && local.login !== gh?.login));
    return v_flex().gap(12)
      .child(this.sectionTitle("GitHub", tr("github.subtitle")))
      .child(v_flex().gap(4)
        .child(this.status("gh-status", stored ? (gh.login ? tr("common.connected_as", { who: gh.login }) : tr("common.connected")) : tr("common.not_connected"),
          this.tone(t, stored ? "ok" : "error")))
        .when(!stored, (el) => el.child(this.note(tr("github.required"))))
        .child(this.note(localLine)))
      .child(h_flex().gap(6).flex_wrap()
        .when(canUse, (el) => el.child(this.tipButton("gh-use", this.ghBusy ? tr("common.saving") : local?.login ? tr("github.use_login", { login: local.login }) : tr("github.use"), true,
          tr("github.use_tip"), (cx) => this.useGhSession(cx))))
        .when(Boolean(local?.installed) && !local?.ok, (el) => el.child(this.button("gh-login", tr("github.login"), !stored, () => this.ghLogin())))
        .when(stored, (el) => el.child(this.button("gh-remove", tr("common.remove"), false, (cx) => this.removeGithub(cx)))));
  }

  // ---- Plan bond-app-azure-jira P1: Azure DevOps -----------------------------------------

  saveAzure(cx) {
    if (this.azureBusy) return;
    const stored = Boolean(this.azureDevOps?.configured);
    const org = String(this.azureOrg.value() ?? "").trim();
    const pat = String(this.azurePat.value() ?? "").trim();
    let body;
    if (pat) body = { org_url: org, pat, agents_enabled: this.azureAgents };
    else if (stored) body = { agents_enabled: this.azureAgents };
    else {
      this.error = tr("azure.need_org_pat");
      cx.notify();
      return;
    }
    this.azureBusy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.azureDevOps = await api("/settings/azure-devops", { method: "PUT", body });
        this.azurePat.set_value("");
        notify({ title: tr("azure.saved"), body: this.azureDevOps?.account ?? "", level: "success" });
      } catch (e) {
        this.error = `Azure DevOps: ${String(e?.message ?? e)}`;
      }
      this.azureBusy = false;
      cx.notify();
    });
  }

  removeAzure(cx) {
    cx.spawn(async (cx) => {
      try {
        this.azureDevOps = await api("/settings/azure-devops", { method: "DELETE" });
        this.azureOrgLoaded = false;
        notify({ title: tr("azure.removed"), level: "info" });
      } catch (e) {
        this.error = String(e?.message ?? e);
      }
      cx.notify();
    });
  }

  // ---- Issue #4 (P1): the Azure session for the runs ---------------------------------------

  /**
   * The logins (claude, codex, copilot, agy, Azure) run in the runner image: before it is built
   * there is nothing to run them in. Say so and go to Imagen instead of a Docker pull error.
   */
  imageMissing() {
    if (this.setup?.image?.present !== false) return false;
    notify({ title: tr("image.missing_title"), body: tr("image.missing_body"), level: "warning" });
    if (this.view === "wizard") this.step = WIZARD_STEPS.indexOf("image") + 1;
    else this.section = "image";
    return true;
  }

  openAzureLogin() {
    if (this.imageMissing()) return;
    const tenant = String(this.azureTenant?.value() ?? "").trim();
    openOverlay({ mod: "bond-settings", kind: "dialog", modal: true, width: 480, height: 0.92, props: { view: "agy-login", agent: "azure", ...(tenant ? { tenant } : {}) } });
  }

  setAzureSubscription(id, cx) {
    if (this.azureLoginBusy) return;
    this.azureLoginBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.azureLogin = await api("/settings/azure-login", { method: "PUT", body: { subscription_id: id } });
      } catch (e) {
        this.error = `Azure: ${String(e?.message ?? e)}`;
      }
      this.azureLoginBusy = false;
      cx.notify();
    });
  }

  logoutAzure(cx) {
    cx.spawn(async (cx) => {
      try {
        this.azureLogin = await api("/settings/azure-login", { method: "DELETE" });
        notify({ title: tr("azure.signed_out"), body: tr("azure.signed_out_body"), level: "info" });
      } catch (e) {
        this.error = `Azure: ${String(e?.message ?? e)}`;
      }
      cx.notify();
    });
  }

  azureLoginBlock() {
    const t = theme();
    const az = this.azureLogin ?? { configured: false };
    const on = Boolean(az.configured);
    const days = az.expires_at ? Math.floor((Date.parse(az.expires_at) - Date.now()) / 86_400_000) : null;
    const expiry = az.expired ? tr("azure.session_expired") : days === null ? "" : tr("azure.session_expires", { days });
    const who = az.user
      ? (az.tenant_name ? tr("azure.session_in", { user: az.user, tenant: az.tenant_name }) : tr("azure.session", { user: az.user }))
      : (az.tenant_name ? tr("azure.session_unknown_in", { tenant: az.tenant_name }) : tr("azure.session_unknown"));
    const subs = az.subscriptions ?? [];
    // Several tenants: each subscription says which one it lives in.
    const tenants = new Set(subs.map((x) => x.tenant_id).filter(Boolean));
    const subLabel = (sub) => (tenants.size > 1 && sub.tenant_id ? `${sub.name} · ${sub.tenant_name || `tenant ${sub.tenant_id.slice(0, 8)}`}` : sub.name);
    if (on && !this.azureTenantLoaded && az.tenant_id) {
      this.azureTenantLoaded = true;
      this.azureTenant.set_value(az.tenant_id);
    }
    const chip = (sub) => h_flex().id(`azure-sub-${sub.id}`).flex_none().h(24).px(9).items_center().rounded(UI.radius).border_1()
      .border_color(az.subscription?.id === sub.id ? t.accent : t.input).bg(az.subscription?.id === sub.id ? t.selected : t.surface)
      .text_size(12).text_color(az.subscription?.id === sub.id ? t.foreground : t.muted).tooltip(sub.id)
      .cursor_pointer().hover((st) => st.bg(t.hover)).on_click((_e, cx) => this.setAzureSubscription(sub.id, cx))
      .child(subLabel(sub));
    return v_flex().gap(10)
      .child(this.sectionTitle(tr("azure.session_title"), tr("azure.session_subtitle")))
      .child(this.status("azure-login-status", on ? (expiry ? `${who} · ${expiry}` : who) : tr("azure.no_session"),
        on ? (az.expired ? t.blocked : this.tone(t, "ok")) : t.dim))
      .when(on && subs.length > 0, (el) => el.child(v_flex().gap(4)
        .child(div().pt(2).text_size(UI.text.small).font_semibold().text_color(t.muted).child(tr("azure.default_subscription")))
        .child(h_flex().flex_wrap().gap(6).children(subs.map(chip)))))
      .child(v_flex().gap(4)
        .child(div().pt(2).text_size(UI.text.small).font_semibold().text_color(t.muted).child(tr("azure.tenant")))
        .child(Input.new(this.azureTenant).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
      .child(this.note(tr("azure.tenant_note")))
      .child(this.note(tr("azure.session_note")))
      .child(h_flex().gap(6)
        .child(this.button("azure-login", on ? tr("azure.sign_in_again") : tr("azure.sign_in"), !on, () => this.openAzureLogin()))
        .when(on, (el) => el.child(this.button("azure-logout", tr("azure.sign_out"), false, (cx) => this.logoutAzure(cx)))));
  }

  azureSection() {
    const t = theme();
    const az = this.azureDevOps;
    const stored = Boolean(az?.configured);
    if (stored && !this.azureOrgLoaded) {
      this.azureOrgLoaded = true;
      this.azureOrg.set_value(az.org_url ?? "");
      this.azureAgents = az.agents_enabled !== false;
    }
    const label = (text) => div().pt(2).text_size(UI.text.small).font_semibold().text_color(t.muted).child(text);
    const input = (state) => Input.new(state).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12);
    return v_flex().gap(12)
      .child(this.sectionTitle("Azure DevOps", tr("azure.subtitle")))
      .child(this.status("azure-status", stored ? (az.account ? tr("common.connected_as", { who: az.account }) : tr("common.connected")) : tr("common.not_connected"),
        stored ? this.tone(t, "ok") : t.dim))
      .when(stored, (el) => el.child(this.note(tr("azure.org", { url: az.org_url }))))
      .when(!stored, (el) => el.child(this.note(tr("azure.optional"))))
      .child(v_flex().gap(4)
        .child(label(tr("azure.org_label")))
        .child(input(this.azureOrg))
        .child(label(stored ? tr("azure.pat_keep") : "PAT"))
        .child(input(this.azurePat)))
      .child(h_flex().id("azure-agents").gap(8).items_center().cursor_pointer()
        .on_click((_e, cx) => { this.azureAgents = !this.azureAgents; cx.notify(); })
        .child(this.checkbox(this.azureAgents))
        .child(div().text_size(UI.text.body).text_color(t.foreground).child(tr("azure.agents"))))
      .when(this.azureAgents, (el) => el.child(this.note(tr("azure.agents_note"))))
      .child(h_flex().gap(6)
        .child(this.button("azure-save", this.azureBusy ? tr("common.checking") : tr("common.save"), true, (cx) => this.saveAzure(cx)))
        .when(stored, (el) => el.child(this.button("azure-remove", tr("common.remove"), false, (cx) => this.removeAzure(cx)))))
      .child(this.note(tr("azure.save_note")))
      .child(div().w_full().h(1).bg(t.border))
      .child(this.azureLoginBlock());
  }

  jiraSection() {
    const t = theme();
    const j = this.jira;
    const configured = Boolean(j?.configured);
    const statusText = configured
      ? tr("jira.connected", { who: j.account_name ?? j.email, site: j.site })
      : tr("common.not_connected");
    const statusColor = configured ? this.tone(t, "ok") : t.muted;

    return v_flex().gap(12)
      .child(this.sectionTitle("Jira", tr("jira.subtitle")))
      .child(v_flex().gap(4)
        .child(this.status("jira-status", statusText, statusColor))
        .when(!configured, (el) => el.child(this.note(tr("jira.optional")))))
      .child(v_flex().gap(8)
        .child(v_flex().gap(3)
          .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child(tr("jira.site")))
          .child(Input.new(this.jiraSite).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
        .child(v_flex().gap(3)
          .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child(tr("jira.email")))
          .child(Input.new(this.jiraEmail).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
        .child(v_flex().gap(3)
          .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child(tr("jira.token")))
          .child(Input.new(this.jiraToken).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12))
          .child(div().text_size(UI.text.tiny).text_color(t.dim).child(tr("jira.token_note"))))
        .child(v_flex().gap(2)
          .child(h_flex().id("jira-agents-enabled").gap(7).items_center().px(2).py(3).cursor_pointer()
            .text_color(t.foreground).font_family(UI.fontSans).text_size(UI.text.small)
            .on_click((_e, cx) => {
              this.jiraAgentsEnabled = !this.jiraAgentsEnabled;
              cx.notify();
            })
            .child(div().w(13).h(13).rounded(3).border_1()
              .border_color(this.jiraAgentsEnabled ? t.accent : t.border)
              .bg(this.jiraAgentsEnabled ? t.accent : t.input)
              .child(div().text_size(10).text_center().text_color(t.chrome).child(this.jiraAgentsEnabled ? "✓" : "")))
            .child(tr("jira.agents")))
          .when(this.jiraAgentsEnabled, (el) => el.child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim)
            .child(tr("jira.agents_risk"))))))
      .when(Boolean(this.jiraError), (el) => el.child(div().id("jira-error").text_size(UI.text.small).text_color(t.blocked).child(this.jiraError)))
      .child(h_flex().gap(6).flex_wrap()
        .child(this.button("jira-save", this.jiraBusy ? tr("common.saving") : tr("common.save"), true, (cx) => this.saveJira(cx)))
        .when(configured, (el) => el.child(this.button("jira-remove", tr("common.remove"), false, (cx) => this.removeJira(cx)))));
  }

  saveJira(cx) {
    const site = this.jiraSite.value().trim();
    const email = this.jiraEmail.value().trim();
    const token = this.jiraToken.value().trim();
    if (!site) {
      this.jiraError = tr("jira.need_site");
      cx.notify();
      return;
    }
    if (!email) {
      this.jiraError = tr("jira.need_email");
      cx.notify();
      return;
    }
    if (!token && !this.jira?.configured) {
      this.jiraError = tr("jira.need_token");
      cx.notify();
      return;
    }
    this.jiraBusy = true;
    this.jiraError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const body = {
          site,
          email,
          token,
          agents_enabled: this.jiraAgentsEnabled,
        };
        const summary = await api("/settings/jira", { method: "PUT", body });
        this.jira = summary;
        this.jiraToken.set_value("");
        this.jiraError = null;
      } catch (e) {
        this.jiraError = String(e?.message ?? e);
        if (this.jira) this.jira.invalid = true;
      } finally {
        this.jiraBusy = false;
        cx.notify();
      }
    });
  }

  removeJira(cx) {
    this.jiraBusy = true;
    this.jiraError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const summary = await api("/settings/jira", { method: "DELETE" });
        this.jira = summary;
        this.jiraToken.set_value("");
        this.jiraError = null;
      } catch (e) {
        this.jiraError = String(e?.message ?? e);
      } finally {
        this.jiraBusy = false;
        cx.notify();
      }
    });
  }

  /** Tool groups as the person has them now (the pending PUT wins over the loaded state). */
  selectedTools() {
    return this.toolSelection ?? (this.setup?.tools_selected ?? []);
  }

  /** Ticks a tool group on or off; each click is saved (PUT /setup), like the agents. */
  toggleTool(cx, id) {
    const catalog = (this.setup?.catalog ?? []).map((g) => g.id);
    const cur = new Set(this.selectedTools());
    if (cur.has(id)) cur.delete(id);
    else cur.add(id);
    const sel = catalog.filter((g) => cur.has(g));
    this.toolSelection = sel;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.setup = await api("/setup", { method: "PUT", body: { tools_selected: sel } });
      } catch (e) {
        this.error = String(e?.message ?? e);
      }
      this.toolSelection = null;
      cx.notify();
    });
  }

  /** Saves the extra Debian packages typed in the field (comma or space separated). */
  saveAptExtra(cx) {
    const pkgs = [...new Set(String(this.aptInput.value() ?? "").split(/[\s,]+/).map((x) => x.trim()).filter(Boolean))];
    const bad = pkgs.filter((x) => !APT_RE.test(x));
    if (bad.length) {
      this.error = tr("image.bad_packages", { names: bad.join(", ") });
      cx.notify();
      return;
    }
    this.error = null;
    cx.spawn(async (cx) => {
      try {
        this.setup = await api("/setup", { method: "PUT", body: { apt_extra: pkgs } });
        this.aptLoaded = (this.setup?.apt_extra ?? []).join(" ");
        this.aptInput.set_value(this.aptLoaded);
        notify({ title: tr("image.packages_saved"), body: pkgs.length ? pkgs.join(", ") : tr("image.packages_none"), level: "success" });
      } catch (e) {
        this.error = String(e?.message ?? e);
      }
      cx.notify();
    });
  }

  checkbox(on) {
    const t = theme();
    return div().w(16).h(16).flex_none().rounded(4).border_1().border_color(on ? t.accent : t.border)
      .bg(on ? t.accent : t.background).flex().items_center().justify_center()
      .text_size(11).font_semibold().text_color(t.accent_foreground ?? t.background).child(on ? "✓" : "");
  }

  /** One tool group: checkbox, name, contents, rough size and how it stands in the image. */
  toolRow(g, img) {
    const t = theme();
    const on = this.selectedTools().includes(g.id);
    const inImage = (img.tools ?? []).includes(g.id);
    const state = !img.present ? null
      : on && !inImage ? { text: tr("image.tool_missing"), tone: "waiting" }
      : !on && inImage ? { text: tr("image.tool_extra"), tone: "waiting" }
      : inImage ? { text: tr("image.tool_in"), tone: "ok" } : null;
    return h_flex().id(`tool-${g.id}`).gap(10).items_start().px(10).py(7).rounded(UI.radius).cursor_pointer()
      .border_1().border_color(on ? t.accent : t.border).bg(t.background)
      .hover((st) => st.bg(t.hover))
      .on_click((_e, cx) => this.toggleTool(cx, g.id))
      .child(div().pt(1).child(this.checkbox(on)))
      .child(v_flex().flex_1().min_w(0).gap(1)
        .child(h_flex().gap(8).items_center()
          .child(div().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(g.label))
          .when(Boolean(state), (el) => el.child(div().id(`tool-state-${g.id}`).text_size(UI.text.tiny).text_color(this.tone(t, state.tone)).child(state.text))))
        .child(div().text_size(UI.text.small).font_family(UI.fontSans).text_color(t.muted).child(g.description)))
      .child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child(`~${g.size_mb >= 1000 ? `${(g.size_mb / 1000).toFixed(1)} GB` : `${g.size_mb} MB`}`));
  }

  imageSection() {
    const t = theme();
    const s = this.setup;
    const img = s?.image ?? {};
    const missing = missingInImage(s);
    const extra = (img.agents ?? []).filter((a) => !this.selectedAgents().includes(a));
    const stale = Boolean(img.stale) || missing.length > 0;
    const needs = !img.present || stale;
    const catalog = s?.catalog ?? [];
    const base = catalog.filter((g) => g.default);
    const sdks = catalog.filter((g) => !g.default);
    const total = catalog.filter((g) => this.selectedTools().includes(g.id)).reduce((n, g) => n + g.size_mb, 0);
    const changes = [];
    if (missing.length) changes.push(tr("image.change.add", { names: missing.join(", ") }));
    if (img.missing_tools?.length) changes.push(tr("image.change.install", { names: img.missing_tools.join(", ") }));
    if (img.extra_tools?.length) changes.push(tr("image.change.remove", { names: img.extra_tools.join(", ") }));
    if (img.apt_changed) changes.push(tr("image.change.apt"));
    if (img.recipe_changed) changes.push(tr("image.change.recipe"));
    const label = (text) => div().pt(4).text_size(UI.text.small).font_semibold().text_color(t.muted).child(text);
    const building = this.rbBusy || Boolean(this.rbStatus?.running);
    return v_flex().gap(12)
      .child(this.sectionTitle(tr("image.title"), tr("image.subtitle")))
      .child(v_flex().gap(6)
        .child(this.status("image-status", !s ? tr("common.checking") : !img.present ? tr("image.none") : stale ? tr("image.stale") : tr("image.up_to_date"),
          !s ? t.dim : this.tone(t, !img.present ? "error" : stale ? "waiting" : "ok")))
        .when(Boolean(img.present && img.agents?.length), (el) => el.child(h_flex().gap(6).flex_wrap().items_center()
          .child(div().text_size(UI.text.small).text_color(t.muted).child(tr("image.agents")))
          .children(img.agents.map((a) => h_flex().id(`image-agent-${a}`).gap(4).items_center()
            .child(this.agentBadge(a, 18)).child(div().text_size(UI.text.small).text_color(t.foreground).child(a))))))
        .when(changes.length > 0, (el) => el.child(div().id("image-stale").text_size(UI.text.small).text_color(this.tone(t, "waiting"))
          .child(tr("image.changes", { changes: changes.join(" · ") }))))
        .when(extra.length > 0, (el) => el.child(this.note(tr("image.extra_agents", { names: extra.join(", ") })))))
      .when(catalog.length > 0, (el) => el
        .child(label(tr("image.tools")))
        .child(v_flex().gap(6).children(base.map((g) => this.toolRow(g, img))))
        .child(label(tr("image.sdks")))
        .child(v_flex().gap(6).children(sdks.map((g) => this.toolRow(g, img))))
        .child(label(tr("image.apt")))
        .child(h_flex().gap(6).items_center()
          .child(div().flex_1().child(Input.new(this.aptInput).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
          .child(this.button("apt-save", tr("common.save"), false, (cx) => this.saveAptExtra(cx))))
        .child(this.note(tr("image.tools_total", { size: (total / 1000).toFixed(1) }))))
      .when(building, (el) => el.child(this.rebuildProgress()))
      .when(!building && this.rbStatus?.ok === false, (el) => el.child(div().id("image-build-error").text_size(UI.text.small).text_color(t.blocked)
        .child(this.rbStatus.error ? tr("image.build_failed_error", { error: String(this.rbStatus.error).slice(0, 160) }) : tr("image.build_failed"))))
      .child(h_flex().gap(6).items_center()
        .child(this.button("image-rebuild", building ? tr("image.rebuilding") : (img.present ? tr("image.rebuild") : tr("image.build")), needs && !building, (cx) => { if (!building) this.rebuildImage(cx); }))
        .when(building, (el) => el.child(this.note(tr("image.building_note")))))
      .child(this.note(tr("image.rebuild_note")));
  }

  integrationsWizardSection() {
    return v_flex().id("wiz-integrations").gap(18)
      .child(this.note(tr("wizard.integrations_note")))
      .child(this.azureSection())
      .child(div().h(1).bg(theme().border))
      .child(this.jiraSection());
  }

  advancedSection() {
    const t = theme();
    const s = this.setup;
    const row = (label, value) => h_flex().gap(10).items_start()
      .child(div().w(150).flex_none().text_size(UI.text.small).text_color(t.muted).child(label))
      .child(div().flex_1().min_w(0).text_size(UI.text.small).text_color(t.foreground).child(value));
    return v_flex().gap(12)
      .child(this.sectionTitle(sectionLabel("advanced")))
      .child(v_flex().gap(8)
        .child(row("API", apiUrl()))
        .child(row(tr("advanced.wizard"), s ? (s.setup_done ? tr("advanced.wizard_done") : tr("advanced.wizard_pending")) : "—"))
        .child(row(tr("advanced.credentials"), tr("advanced.credentials_where"))))
      .child(this.versionsBlock())
      .child(this.doctorBlock())
      .child(this.diagnoseBlock())
      .child(this.loopBlock())
      .child(this.favoritesBlock())
      .child(this.hostBrowserBlock())
      .child(this.cleanupBlock())
      .child(h_flex().child(this.button("wiz-reopen", tr("advanced.open_wizard"), false, (cx) => {
        this.view = "wizard";
        this.step = 1;
        this.error = null;
        cx.notify();
      })));
  }

  /** LOOP P1 (issue #2): a new ticket's loop iterations and the rounds without progress that stop it. */
  loopBlock() {
    const t = theme();
    const input = (state) => div().w(80).child(Input.new(state).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12));
    const row = (label, control, hint) => h_flex().gap(10).items_center()
      .child(div().w(150).flex_none().text_size(UI.text.small).text_color(t.muted).child(label))
      .child(control)
      .child(div().flex_1().min_w(0).text_size(UI.text.tiny).text_color(t.dim).child(hint));
    return v_flex().id("loop-block").gap(8)
      .child(div().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(tr("loop.title")))
      .child(row(tr("loop.iterations"), input(this.loopMax), tr("loop.iterations_hint")))
      .child(row(tr("loop.stall"), input(this.loopStall), tr("loop.stall_hint")))
      .child(h_flex().gap(10).items_center()
        .child(this.button("loop-save", tr("common.save"), false, (cx) => this.saveLoop(cx)))
        .when(Boolean(this.loopMsg), (el) => el.child(div().text_size(UI.text.small).text_color(this.loopMsg?.error ? t.blocked : t.dim).child(this.loopMsg?.text ?? ""))));
  }

  saveLoop(cx) {
    const num = (st) => Number(String(st.value() ?? "").trim());
    const body = { max_iterations: num(this.loopMax), stall_iterations: num(this.loopStall) };
    cx.spawn(async (cx) => {
      try {
        const d = await api("/settings/loop", { method: "PUT", body });
        this.loopMax.set_value(String(d.max_iterations));
        this.loopStall.set_value(String(d.stall_iterations));
        this.loopMsg = { text: tr("common.saved") };
      } catch (e) {
        this.loopMsg = { text: String(e?.message ?? e), error: true };
      }
      cx.notify();
    });
  }

  doctorBlock() {
    const t = theme();
    const d = this.doctor;
    const iconFor = (status) => (status === "ok" ? "✓" : status === "warn" ? "!" : "✗");
    const toneFor = (status) => (status === "ok" ? "ok" : status === "warn" ? "waiting" : "error");
    const summaryText = d?.summary
      ? tr("doctor.summary", { platform: d.platform ?? "", ok: d.summary.ok ?? 0, warn: d.summary.warn ?? 0, fail: d.summary.fail ?? 0 })
      : null;
    return v_flex().id("doctor-block").gap(8)
      .child(h_flex().gap(8).items_center()
        .child(div().flex_1().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(tr("doctor.title")))
        .child(this.button("doctor-refresh", this.doctorBusy ? tr("common.checking") : tr("doctor.refresh"), false, (cx) => this.loadDoctor(cx))))
      .when(Boolean(summaryText), (el) => el.child(div().id("doctor-summary").text_size(UI.text.small).text_color(t.muted).child(summaryText)))
      .when(Boolean(this.doctorError), (el) => el.child(div().id("doctor-error").text_size(UI.text.small).text_color(t.blocked).child(this.doctorError)))
      .when(!d && !this.doctorError, (el) => el.child(this.note(this.doctorBusy ? tr("common.checking") : tr("doctor.no_data"))))
      .when(Boolean(d?.checks?.length), (el) => el.child(v_flex().gap(6).children(d.checks.map((c) =>
        v_flex().id(`doctor-check-${c.id}`).gap(2).p(8).rounded(UI.radius).border_1().border_color(t.border).bg(t.background)
          .child(h_flex().gap(8).items_center()
            .child(div().w(14).flex_none().text_size(UI.text.small).font_semibold().text_color(this.tone(t, toneFor(c.status))).child(iconFor(c.status)))
            .child(div().flex_1().min_w(0).text_size(UI.text.small).font_semibold().text_color(t.foreground).child(c.name))
            .child(div().flex_none().text_size(UI.text.tiny).text_color(this.tone(t, toneFor(c.status))).child(c.status)))
          .child(div().pl(22).text_size(UI.text.small).text_color(t.muted).child(c.detail))
          .when(Boolean(c.fix), (fixEl) => fixEl.child(div().id(`doctor-fix-${c.id}`).pl(22).text_size(UI.text.tiny).text_color(t.dim).child(tr("doctor.fix", { fix: c.fix }))))))));
  }

  /** The ★ repos of the new-ticket dialog («Dónde»): listed here to remove them. */
  favoritesBlock() {
    const t = theme();
    const favs = this.favorites ?? [];
    const label = (url) => {
      const az = /dev\.azure\.com\/([^/]+)\/([^/]+)\/_git\/([^/]+)/.exec(url);
      if (az) return `${az[1]}/${decodeURIComponent(az[2])}/${decodeURIComponent(az[3])}`;
      const gh = /github\.com\/([^/]+)\/([^/]+?)(?:\.git)?$/.exec(url);
      return gh ? `${gh[1]}/${gh[2]}` : url;
    };
    const slug = (url) => url.replace(/[^A-Za-z0-9.-]/g, "_");
    return v_flex().id("fav-repos").gap(6)
      .child(div().text_size(UI.text.body).font_semibold().text_color(t.foreground).child(tr("favorites.title")))
      .child(favs.length === 0
        ? this.note(tr("favorites.none"))
        : v_flex().gap(4).children(favs.map((url) => h_flex().id(`fav-${slug(url)}`).gap(8).items_center()
          .child(div().flex_1().min_w(0).truncate().text_size(UI.text.small).text_color(t.foreground).child(label(url)))
          .child(div().id(`fav-del-${slug(url)}`).px(6).rounded(UI.radius).cursor_pointer().text_size(UI.text.small)
            .text_color(t.muted).hover((st) => st.bg(t.hover)).child("✕")
            .on_click((_e, cx) => this.removeFavorite(cx, url))))))
      .when(favs.length > 0, (el) => el.child(this.note(tr("favorites.note"))));
  }

  removeFavorite(cx, url) {
    const next = (this.favorites ?? []).filter((u) => u !== url);
    this.favorites = next;
    this.favBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        this.favorites = (await api("/repos/favorites", { method: "PUT", body: { favorites: next } }))?.favorites ?? next;
      } catch (e) {
        this.error = tr("favorites.remove_failed", { error: String(e?.message ?? e) });
      }
      this.favBusy = false;
      cx.notify();
    });
  }

  goTo(cx, id) {
    if (this.view === "wizard") {
      const i = WIZARD_STEPS.indexOf(id);
      if (i >= 0) this.step = i + 1;
    } else {
      this.section = id;
    }
    this.error = null;
    cx.notify();
  }

  /** The section shown: the wizard's step, or the chosen one (agents until loaded). */
  currentSection() {
    return this.view === "wizard" ? WIZARD_STEPS[this.step - 1] : (this.section ?? "agents");
  }

  navItem(id, label, active, mark, onClick) {
    const t = theme();
    return h_flex().id(`nav-${id}`).h(30).px(10).gap(8).items_center().rounded(UI.radius).cursor_pointer()
      .bg(active ? t.selected : t.popover)
      .hover((st) => st.bg(active ? t.selected : t.hover))
      .on_click((_e, cx) => onClick(cx))
      .child(div().flex_1().min_w(0).truncate().text_size(UI.text.body).font_family(UI.fontSans)
        .font_weight(active ? 600 : 400).text_color(active ? t.foreground : t.muted).child(label))
      .when(Boolean(mark), (el) => el.child(div().id(`nav-mark-${id}`).text_size(UI.text.small).font_semibold()
        .text_color(this.tone(t, mark.tone)).child(mark.mark)));
  }

  renderSettings() {
    const t = theme();
    const wizard = this.view === "wizard";
    const current = this.currentSection();
    const marks = sectionMarks({ conn: this.conn, setup: this.setup, creds: this.creds, jira: this.jira });
    const nav = wizard
      ? WIZARD_STEPS.map((id, i) => {
        const label = sectionLabel(id);
        const mark = i + 1 < this.step ? { mark: "✓", tone: "ok" } : marks[id] ?? null;
        return this.navItem(id, `${i + 1}  ${label}`, current === id, mark, (cx) => this.goTo(cx, id));
      })
      : SECTIONS.map((x) => this.navItem(x.id, sectionLabel(x.id), current === x.id, marks[x.id] ?? null, (cx) => this.goTo(cx, x.id)));
    const body = {
      orchestrator: () => this.orchestratorSection(),
      agents: () => this.agentsSection(),
      github: () => this.githubSection(),
      azure: () => this.azureSection(),
      jira: () => this.jiraSection(),
      integrations: () => this.integrationsWizardSection(),
      image: () => this.imageSection(),
      advanced: () => this.advancedSection(),
    }[current]();
    const actions = [];
    if (wizard) {
      if (this.step > 1) actions.push(this.button("wiz-back", tr("wizard.back"), false, (cx) => this.wizBack(cx)));
      if (current === "integrations") actions.push(this.button("wiz-skip", tr("wizard.skip"), false, (cx) => this.wizNext(cx)));
      actions.push(this.step < WIZARD_STEPS.length
        ? this.button("wiz-next", tr("wizard.next"), true, (cx) => this.wizNext(cx))
        : this.button("wiz-finish", this.busy ? tr("common.saving") : tr("wizard.finish"), true, (cx) => this.wizFinish(cx)));
    }
    const pending = wizard && this.step === WIZARD_STEPS.length && this.setup && !this.setup.complete ? this.pendingParts(this.setup) : [];
    return v_flex().id(wizard ? "bond-wizard" : "bond-settings-dialog").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .size_full().bg(t.popover).rounded(UI.radiusLg).border_1().border_color(t.border).text_color(t.foreground)
      .font_family("JetBrains Mono").overflow_hidden()
      .child(h_flex().h(46).flex_none().px(16).gap(10).items_center().border_b_1().border_color(t.border)
        .child(div().flex_1().text_size(UI.text.title + 2).font_family(UI.fontSans).font_semibold()
          .child(wizard ? tr("wizard.title") : tr("settings.title")))
        .when(wizard, (el) => el.child(div().text_size(UI.text.small).text_color(t.dim).child(tr("common.step", { step: this.step, total: WIZARD_STEPS.length }))))
        .child(div().id("settings-close").w(24).h(24).rounded(UI.radius).flex().items_center().justify_center()
          .text_color(t.muted).cursor_pointer().hover((st) => st.bg(t.hover).text_color(t.foreground))
          .tooltip(tr("settings.close_tip"))
          .on_click(() => closeOverlay(props().overlay)).child("✕")))
      .child(h_flex().flex_1().min_h(0).items_start()
        .child(v_flex().id("settings-nav").w(176).flex_none().h_full().p(8).gap(2).border_r_1().border_color(t.border).children(nav))
        .child(v_flex().id("settings-body").flex_1().min_w(0).h_full().p(20).gap(14).overflow_y_scrollbar()
          .when(Boolean(this.loadError), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(`API: ${this.loadError}`)))
          .child(body)
          .when(Boolean(this.error), (el) => el.child(div().id("settings-error").text_size(UI.text.small).text_color(t.blocked).child(this.error)))
          .when(pending.length > 0, (el) => el.child(this.note(tr("wizard.pending", { items: pending.join(" · ") }))))))
      .when(wizard, (el) => el.child(h_flex().h(52).flex_none().px(16).gap(8).items_center().justify_end().border_t_1().border_color(t.border)
        .children(actions)));
  }

  key(e, cx) {
    if (e.key === "escape") {
      closeOverlay(props().overlay);
      if (this.view === "agy-login") {
        this.cancelAgyLogin(cx, false);
      }
      cx.stop_propagation();
    }
  }

  button(id, text, primary, action) {
    const t = theme();
    return h_flex().id(id).h(UI.button).px(10).items_center().rounded(UI.radius).border_1()
      .border_color(primary ? t.solid : t.border).bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : t.foreground).text_size(UI.text.small).font_family("JetBrains Mono").font_medium()
      .cursor_pointer().hover((s) => s.opacity(0.85)).on_click((_e, cx) => action(cx)).child(text);
  }

  reconnect(cx) {
    if (this.connBusy) return;
    this.connBusy = "reconnect";
    resetToken();
    cx.notify();
    cx.spawn(async (cx) => {
      this.conn = await diagnose();
      this.connBusy = null;
      this.load(cx);
      notify({ title: sectionLabel("orchestrator"), body: this.conn.state === "ok" ? tr("common.connected") : this.conn.detail, level: this.conn.state === "ok" ? "success" : "error" });
      cx.notify();
    });
  }

  /** Waits until /health is `up` (true) or not (false), up to `ms`. */
  async waitHealth(cx, up, ms) {
    const until = Date.now() + ms;
    while (Date.now() < until) {
      let ok = false;
      try {
        await health();
        ok = true;
      } catch {}
      if (ok === up) return true;
      await cx.sleep(500);
    }
    return false;
  }

  restartOrchestrator(cx) {
    if (this.connBusy) return;
    this.connBusy = "restart";
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await api("/system/restart", { method: "POST" });
        // It answers first and goes down right after; then the new process comes up.
        await this.waitHealth(cx, false, 10000);
        const back = await this.waitHealth(cx, true, 30000);
        if (!back) throw new Error(tr("orchestrator.not_back", { url: apiUrl() }));
        resetToken();
        notify({ title: tr("orchestrator.restarted"), body: apiUrl(), level: "success" });
      } catch (e) {
        notify({ title: tr("orchestrator.restart_failed"), body: String(e?.message ?? e), level: "error" });
      }
      this.connBusy = null;
      this.load(cx);
      cx.notify();
    });
  }

  startOrchestrator(cx) {
    if (this.connBusy) return;
    this.connBusy = "start";
    cx.notify();
    run("tab.new", { name: "bond-orchestrator", argv: startCommand(), focus: false });
    cx.spawn(async (cx) => {
      const up = await this.waitHealth(cx, true, 30000);
      resetToken();
      if (!up) notify({ title: tr("orchestrator.start_failed"), body: tr("orchestrator.start_failed_body"), level: "error" });
      this.connBusy = null;
      this.load(cx);
      cx.notify();
    });
  }

  startAgyLogin(cx) {
    this.agyStatus = "starting";
    this.agyUrl = null;
    this.agyEmail = null;
    this.agyError = null;
    this.agyBusy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        // Azure: the tenant chosen in Ajustes (subscriptions in another tenant than the account's).
        const tenant = this.loginAgent === "azure" ? String(props()?.tenant ?? "").trim() : "";
        const res = await api(`/settings/${this.loginAgent ?? "agy"}/login/start`, { method: "POST", ...(tenant ? { body: { tenant } } : {}) });
        if (res?.status) this.agyStatus = res.status;
        if (res?.url) this.agyUrl = res.url;
        this.agyUserCode = res?.user_code ?? null;
        this.agyDevice = Boolean(res?.device);
        this.agyAuto = Boolean(res?.auto);
        if (res?.email) this.agyEmail = res.email;
        if (res?.error) this.agyError = res.error;
      } catch (e) {
        this.agyStatus = "error";
        this.agyError = String(e?.message ?? e);
      } finally {
        this.agyBusy = false;
        cx.notify();
      }
    });
  }

  pollAgyStatus(cx) {
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/settings/${this.loginAgent ?? "agy"}/login/status`);
        if (!res) return;
        let changed = false;
        if (res.status && res.status !== this.agyStatus) {
          this.agyStatus = res.status;
          changed = true;
        }
        if (res.url && res.url !== this.agyUrl) {
          this.agyUrl = res.url;
          changed = true;
        }
        if ((res.user_code ?? null) !== this.agyUserCode || Boolean(res.device) !== this.agyDevice || Boolean(res.auto) !== this.agyAuto) {
          this.agyUserCode = res.user_code ?? null;
          this.agyDevice = Boolean(res.device);
          this.agyAuto = Boolean(res.auto);
          changed = true;
        }
        if (res.email && res.email !== this.agyEmail) {
          this.agyEmail = res.email;
          changed = true;
        }
        if (res.error && res.error !== this.agyError) {
          this.agyError = res.error;
          changed = true;
        }
        if (changed) {
          if (this.agyStatus === "waiting_code" && !this.agyDevice) {
            this.agyCode.focus();
          }
          cx.notify();
        }
      } catch {}
    });
  }

  submitAgyCode(cx) {
    const code = this.agyCode.value().trim();
    if (!code) {
      this.agyError = tr("login.code_empty");
      cx.notify();
      return;
    }
    this.agyBusy = true;
    this.agyError = null;
    this.agyStatus = "authenticating";
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/settings/${this.loginAgent ?? "agy"}/login/code`, {
          method: "POST",
          body: { code },
        });
        if (res?.status) this.agyStatus = res.status;
        if (res?.email) this.agyEmail = res.email;
        if (res?.error) this.agyError = res.error;
      } catch (e) {
        this.agyStatus = "error";
        this.agyError = String(e?.message ?? e);
      } finally {
        this.agyBusy = false;
        cx.notify();
      }
    });
  }

  cancelAgyLogin(cx, close = true) {
    const p = props() ?? {};
    cx.spawn(async (cx) => {
      try {
        await api(`/settings/${this.loginAgent ?? "agy"}/login/cancel`, { method: "POST" });
      } catch {}
      if (close && p.overlay) {
        closeOverlay(p.overlay);
      }
    });
  }

  copyToClipboard(text, cx) {
    if (!text) return;
    try {
      if (cx && typeof cx.write_to_clipboard === "function") {
        cx.write_to_clipboard(text);
        notify({ title: tr("login.copied"), body: tr("login.copied_body"), level: "info" });
        return;
      }
    } catch {}
    try {
      exec("wl-copy", [text]).catch(() => {
        exec("xclip", ["-selection", "clipboard"]).catch(() => {});
      });
    } catch {}
    notify({ title: tr("login.copied"), body: tr("login.copied_body"), level: "info" });
  }

  finishAgyLogin(cx) {
    const p = props() ?? {};
    cx.spawn(async (cx) => {
      try {
        await api(`/settings/${this.loginAgent ?? "agy"}/login/finish`, { method: "POST" });
      } catch {}
      setShared(RELOAD_KEY, Date.now());
      if (p.overlay) {
        closeOverlay(p.overlay);
      }
    });
  }

  renderAgyLogin(p) {
    const t = theme();
    const L = loginText(this.loginAgent ?? "agy");
    const children = [];

    children.push(div().text_size(11.5).text_color(t.dim).child(L.intro));

    if (this.agyStatus === "starting") {
      children.push(
        v_flex().gap(6).py(12).items_center()
          .child(div().text_size(12).text_color(t.muted).child(L.starting))
          .child(div().text_size(11).text_color(t.dim).child(L.startingSub))
      );
    } else if (this.agyStatus === "waiting_code") {
      children.push(
        v_flex().gap(8)
          .child(div().text_size(12).font_semibold().text_color(t.foreground).child(tr("login.step1")))
          .child(
            h_flex().gap(6).items_center()
              .child(
                div().flex_1().p(8).rounded(UI.radius).border_1().border_color(t.border).bg(t.background).text_size(11).truncate()
                  .child(this.agyUrl || tr("login.loading_url"))
              )
              .when(Boolean(this.agyUrl), (el) =>
                el.child(
                  this.button("agy-copy-url", tr("login.copy"), false, (cx) => {
                    this.copyToClipboard(this.agyUrl, cx);
                  })
                )
              )
          )
          .when(!this.agyAuto, (el) => el.child(div().text_size(12).font_semibold().text_color(t.foreground).pt(4).child(L.step2)))
          // codex with the return caught by the orchestrator: nothing to paste unless it fails.
          .when(this.agyAuto, (el) => el
            .child(div().id("login-auto").text_size(12).font_semibold().text_color(t.foreground).pt(4)
              .child(tr("login.auto")))
            .when(!this.agyShowPaste, (x) => x.child(div().id("login-show-paste").text_size(11).text_color(t.dim).cursor_pointer()
              .hover((st) => st.text_color(t.foreground))
              .on_click((_e, cx) => { this.agyShowPaste = true; cx.notify(); this.agyCode.focus(); })
              .child(tr("login.show_paste"))))
            .when(this.agyShowPaste, (x) => x.child(div().text_size(11.5).text_color(t.dim).child(L.step2))))
          .when(!this.agyDevice && (!this.agyAuto || this.agyShowPaste), (el) => el.child(
            Input.new(this.agyCode).h(32).px(10).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12.5)
          ))
          // Device flow (copilot): the code to type at the link; it finishes by itself.
          .when(this.agyDevice && Boolean(this.agyUserCode), (el) => el
            .child(h_flex().gap(8).items_center()
              .child(div().id("login-user-code").px(14).py(8).rounded(UI.radius).border_1().border_color(t.accent).bg(t.background)
                .text_size(20).font_semibold().text_color(t.foreground).child(this.agyUserCode))
              .child(this.button("login-copy-code", tr("login.copy_code"), false, (cx) => this.copyToClipboard(this.agyUserCode, cx))))
            .child(div().text_size(11.5).text_color(t.dim).child(tr("login.device_waiting"))))
      );
    } else if (this.agyStatus === "authenticating") {
      children.push(
        v_flex().gap(6).py(12).items_center()
          .child(div().text_size(12).text_color(t.muted).child(L.authenticating))
          .child(div().text_size(11).text_color(t.dim).child(tr("login.saving_session")))
      );
    } else if (this.agyStatus === "success") {
      children.push(
        v_flex().gap(8).py(8)
          .child(div().text_size(13).font_semibold().text_color(t.working).child(L.success(this.agyEmail)))
          .child(div().text_size(11.5).text_color(t.dim).child(L.successSub))
      );
    }

    if (this.agyError) {
      children.push(
        div().pt(4).text_size(11.5).text_color(t.blocked).child(`Error: ${this.agyError}`)
      );
    }

    const actions = [];
    if (this.agyStatus === "success") {
      actions.push(this.button("agy-finish", tr("login.done"), true, (cx) => this.finishAgyLogin(cx)));
    } else if (this.agyStatus === "waiting_code") {
      actions.push(this.button("agy-cancel", tr("common.cancel"), false, (cx) => this.cancelAgyLogin(cx)));
      if (!this.agyDevice && (!this.agyAuto || this.agyShowPaste)) {
        actions.push(this.button("agy-submit", this.agyBusy ? tr("login.sending") : (this.loginAgent === "codex" ? tr("login.send_address") : tr("login.send_code")), true, (cx) => this.submitAgyCode(cx)));
      }
    } else if (this.agyStatus === "error") {
      actions.push(this.button("agy-cancel", tr("common.close"), false, (cx) => this.cancelAgyLogin(cx)));
      actions.push(this.button("agy-retry", tr("login.retry"), true, (cx) => this.startAgyLogin(cx)));
    } else {
      actions.push(this.button("agy-cancel", tr("common.cancel"), false, (cx) => this.cancelAgyLogin(cx)));
    }

    return this.renderDialog(L.title, children, actions, true);
  }

  renderDialog(title, body, actions, fit = false) {
    const t = theme();
    // W-P5: con `fit` el diálogo ocupa la altura del overlay (height: 0.92); sin él, la de su
    // contenido hasta casi toda la ventana. En los dos el cuerpo rota y título, error y
    // botones quedan fijos (size_full + min_h(0): la raíz se encoge al alto del overlay).
    return v_flex().id("bond-settings-dialog").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .size_full().min_h(0).p(18).gap(10).bg(t.popover).rounded(UI.radiusLg).border_1().border_color(t.border).text_color(t.foreground).font_family("JetBrains Mono")
      .when(fit, (el) => el.h_full())
      .child(h_flex().flex_none().items_center().child(div().flex_1().text_size(UI.text.title + 2).font_semibold().child(title))
        .child(div().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .child(v_flex().id("bond-settings-dialog-body").flex_1().min_h(0).gap(10).pr(4).overflow_y_scrollbar().children(body))
      .when(Boolean(this.error), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.blocked).child(this.error)))
      .child(h_flex().flex_none().pt(8).gap(8).justify_end().children(actions));
  }

  // W-P3: the pi credential dialog, built from the four fields (pi-models.js makes the
  // models.json); «modo avanzado» swaps to the full-JSON paste from W-P2.
  renderPiCredential(p) {
    const t = theme();
    const label = (txt) => div().text_size(11).font_semibold().text_color(t.muted).child(txt);
    const input = (state) => Input.new(state).h(32).px(10).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12.5);
    if (this.advanced) {
      return this.renderDialog(tr("cred.title", { agent: p.agent }), [
        div().text_size(11.5).text_color(t.dim).child(tr("cred.advanced_intro")),
        Input.new(this.provider).h(32).px(10).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12.5),
        Textarea.new(this.config).h(150).p(8).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12),
      ], [
        this.button("cred-back", tr("cred.back"), false, () => closeOverlay(p.overlay)),
        this.button("cred-mode", tr("cred.use_form"), false, (cx) => this.toggleMode(cx)),
        this.button("cred-save", this.busy ? tr("common.saving") : tr("common.save"), true, (cx) => this.saveCredential(cx)),
      ], true);
    }
    return this.renderDialog(tr("pi.title"), [
      div().text_size(11.5).text_color(t.dim).child(tr("pi.intro")),
      label(tr("pi.name_label")),
      input(this.piName),
      label("BASE URL"),
      input(this.piUrl),
      div().text_size(11).text_color(t.dim).child(tr("pi.url_hint")),
      label(tr("pi.key_label")),
      input(this.piKey),
      div().text_size(11).text_color(t.dim).child(tr("pi.key_hint")),
      // W-P5: no «Cargar» button and no duplicated MODELOS field: the list loads on the
      // URL blur (tiny animated line while waiting) and the checkboxes are the only UI.
      ...(this.piListBusy
        ? [h_flex().id("pi-loading").gap(6).items_center().child(div().text_size(11).text_color(t.working)
            .child(tr("pi.loading", { dots: "·".repeat(this.piSpin + 1) })))]
        : []),
      // Criterio 1: with an unreachable URL the only fallback is this compact manual field.
      ...(this.piListError
        ? [div().id("pi-list-error").text_size(11).text_color(t.blocked).child(this.piListError),
           label(tr("pi.models_label")),
           Textarea.new(this.piModels).h(72).p(8).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12)]
        : []),
      ...(this.piModelList
        ? [div().text_size(11).text_color(t.dim)
            .child(tr("pi.models_loaded", { count: this.piModelList.length })),
           ...[...new Set([...this.piModelList, ...this.checkedModels()])].map((id) => {
            const on = this.checkedModels().includes(id);
            return h_flex().id(`pi-model-${slug(id)}`).gap(8).items_center().px(4).py(2).rounded(UI.radius).cursor_pointer()
              .hover((s) => s.bg(t.hover))
              .on_click((_e, cx) => this.togglePiModel(cx, id))
              .child(div().w(34).text_size(UI.text.body).text_color(on ? t.working : t.dim).child(on ? "[x]" : "[ ]"))
              .child(div().flex_1().text_size(UI.text.small).text_color(t.foreground).truncate().child(id));
          })]
        : []),
      // Elegir modelo de trabajo por defecto y «para sugerencias» solo entre los marcados.
      ...(this.checkedModels().length > 0 ? [this.piDefaultModelArea(), this.piSuggestionsArea()] : []),
    ], [
      this.button("cred-back", tr("cred.back"), false, () => closeOverlay(p.overlay)),
      this.button("cred-mode", tr("cred.advanced"), false, (cx) => this.toggleMode(cx)),
      this.button("cred-save", this.busy ? tr("common.saving") : tr("common.save"), true, (cx) => this.saveCredential(cx)),
    ], true);
  }

  toggleMode(cx) {
    this.advanced = !this.advanced;
    this.error = null;
    cx.notify();
  }

  /** D-M1: «modelo por defecto» se elige entre los marcados; primero con tools si se puede. */
  piDefaultModelArea() {
    const t = theme();
    const cur = this.currentDefault();
    const row = (domId, value, text) => {
      const on = cur === value;
      return h_flex().id(domId).gap(8).items_center().px(4).py(2).rounded(UI.radius).cursor_pointer()
        .hover((s) => s.bg(t.hover))
        .on_click((_e, cx) => this.setPiDefault(cx, value))
        .child(div().w(34).text_size(UI.text.body).text_color(on ? t.working : t.dim).child(on ? "[•]" : "[ ]"))
        .child(div().flex_1().text_size(UI.text.small).text_color(t.foreground).truncate().child(text));
    };
    return v_flex().gap(2)
      .child(div().text_size(11).font_semibold().text_color(t.muted).child(tr("pi.default_label")))
      .children(this.checkedModels().map((id) =>
        row(`pi-def-${slug(id)}`, id, this.piDefault === undefined && cur === id ? tr("pi.suggested", { id }) : id)))
      .child(row("pi-def-none", null, tr("pi.no_default")))
      .child(div().text_size(11).text_color(t.dim)
        .child(tr("pi.default_hint")));
  }

  /** W-P4: «para sugerencias» se elige solo entre los marcados; la heurística propone
   * cuando nadie ha tocado todavía, y «sin sugerencias» guarda null. */
  piSuggestionsArea() {
    const t = theme();
    const cur = this.currentSuggest();
    const row = (domId, value, text) => {
      const on = cur === value;
      return h_flex().id(domId).gap(8).items_center().px(4).py(2).rounded(UI.radius).cursor_pointer()
        .hover((s) => s.bg(t.hover))
        .on_click((_e, cx) => this.setPiSuggest(cx, value))
        .child(div().w(34).text_size(UI.text.body).text_color(on ? t.working : t.dim).child(on ? "[•]" : "[ ]"))
        .child(div().flex_1().text_size(UI.text.small).text_color(t.foreground).truncate().child(text));
    };
    return v_flex().gap(2)
      .child(div().text_size(11).font_semibold().text_color(t.muted).child(tr("pi.suggestions_label")))
      .children(this.checkedModels().map((id) =>
        row(`pi-sug-${slug(id)}`, id, this.piSuggest === undefined && cur === id ? tr("pi.suggested", { id }) : id)))
      .child(row("pi-sug-none", null, tr("pi.no_suggestions")))
      .child(div().text_size(11).text_color(t.dim)
        .child(tr("pi.suggestions_hint")));
  }

  render() {
    const t = theme();
    const p = props() ?? {};
    if (this.view === "credential" && this.isPi) return this.renderPiCredential(p);
    if (this.view === "credential") {
      return this.renderDialog(tr("cred.title", { agent: p.agent }), [
        div().text_size(11.5).text_color(t.dim).child(tr("cred.paste_intro")),
        Input.new(this.provider).h(32).px(10).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12.5),
        Textarea.new(this.config).h(150).p(8).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12),
      ], [
        this.button("cred-back", tr("cred.back"), false, () => closeOverlay(p.overlay)),
        this.button("cred-save", this.busy ? tr("common.saving") : tr("common.save"), true, (cx) => this.saveCredential(cx)),
      ], true);
    }
    if (this.view === "agy-login") return this.renderAgyLogin(p);
    return this.renderSettings();
  }
}
