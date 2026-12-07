// bond-board: bond-app's tickets by status column (P3, D19). Polls the orchestrator API
// every 3 s; a card's buttons launch (after a confirmation with the estimated cost) or
// cancel its run; clicking the card of a running run opens the agent's terminal inside
// its container (an hc terminal reached by docker exec) with terminal.peek.
//
// P4: «Entregar…» on a running card verifies, commits, pushes `feat/<ticket>` and opens
// the PR; a Blocked card shows why and offers «Desbloquear…», a message to the agent
// (nudge) that puts the run back to running; a PR Ready card links its PR.
//
// P5: a hub ticket's card shows its hub and repos, and the hub analysis; a run blocked by
// an incomplete hub offers «Aprobar arreglos…», which applies the proposed fixes.
//
// P6: bond's look. A header with a counter per state, filters (repo, agent, text) and
// «Nuevo ticket» (a dialog with validation; the ticket lands in Ready, D4); each column
// in its state's color; empty columns keep their width with a short line. Colors come from the
// theme through brand.js (stateColor), never as literals here.
//
// Props: none (the board), or { view: "launch" | "cancel" | "deliver" | "nudge" | "approve"
// | "create" | "pick", ... } when this mod is opened as a dialog or popup by the board.
import { View, div, svg, image } from "gpui-kit";
import { v_flex, h_flex, TextareaState, Textarea, InputState, Input } from "gpui-base";
import { run, spaces, props, theme, openOverlay, closeOverlay, notify, shared, setShared, exec } from "herdr";
import { api, hcGet, apiUrl } from "./api.js";
import { CONFIG } from "./config.js";
import {
  COLUMNS, POLL_MS, buildCards, groupByColumn, loadBoard, launchTicket, cancelRun, launchSummary,
  deliverRun, nudgeRun, finishRun, approveHubFixes, proceedHub, upgradeRunContainer, upgradeDefaults, deleteTicket, getDeletePreview,
  columnCounts, filterOptions, filterCards, issueChip, validateNewTicket, createTicket, AGENTS, TICKET_MODES, TEAM_ENGINES,
  cleanRepoChips, listAssignedIssues, issueTicketId, searchRepos, listRepoIssues, searchJiraIssues, resetIssueProviderState, needsWizard, timeoutLabel,
  searchPullRequests, resolvePullRequest, parsePrSearchInput, formatSourceError, INIT_ARGV, azureChoices, repoCheckQuery, kindDefaults, compressApplies, cooldownNotice,
} from "./model.js";
import { stateColor, UI, settingsOverlay, createOverlay, markColor } from "./brand.js";
import { hubNewMethods } from "./hub-new.js";

/** The Shell button's program: zsh when the run's container has it, else bash (login shells). */
const SHELL_ARGV = ["sh", "-c", "if command -v zsh >/dev/null 2>&1; then exec zsh -l; else exec bash -l; fi"];

const REFRESH_KEY = "bond.board.refresh";
// The board's repo/agent filter: a picker popup of this mod sets it, the board reads it.
const FILTER_KEY = "bond.board.filter";
const SELECTED_RUN_KEY = "bond.selected_run";
const SELECTED_TICKET_KEY = "bond.selected_ticket";
// W-P2: the wizard is offered once per session (D-W2: afterwards it lives in Ajustes).
let wizardOffered = false;

const slug = (s) => String(s).replace(/[^A-Za-z0-9_.-]/g, "_");

function spanishStateLabel(col, status) {
  const s = String(status || col || "").toLowerCase();
  if (s === "waiting" || s === "blocked") return "● EN ESPERA";
  if (s === "running" || s === "verifying" || s === "analyzing") return "● EN CURSO";
  if (s === "ready" || s === "queued") return "● LISTO";
  if (s === "finished" || s === "pr_ready") return "● TERMINADO";
  if (s === "error" || s === "failed") return "● ERROR";
  return `● ${s.toUpperCase()}`;
}

/** Height of an empty column's placeholder: one for all five, subtitle or not. */
const EMPTY_COLUMN_H = 132;

/** The line an empty column shows under its header. */
const EMPTY_LINE = { ready: "Nada pendiente", running: "Nada en curso", waiting: "Nada en espera", finished: "Nada terminado", error: "Sin errores" };

export default class BondBoard extends View {
  init(_props, cx) {
    const p = props() ?? {};
    this.view = p.view ?? "board";
    this.boardMode = "kanban";
    this.selectedCardId = null;
    this.busy = false;
    this.error = null;
    this.handle = cx.focus_handle();
    if (this.view === "board") {
      setShared(SELECTED_RUN_KEY, null);
      setShared(SELECTED_TICKET_KEY, null);
      try {
        run("layout.hide", { id: "console" });
      } catch {}
      try {
        run("layout.resize", { id: "board", weight: 3 });
      } catch {}
    }
    if (this.view === "launch") {
      // D20 / azure-jira P1: the clone uses the credential of the ticket's host(s) stored in
      // Ajustes (GitHub gh session and/or Azure DevOps PAT); the dialog never asks for a token.
      this.github = null;
      this.azureDevops = null;
      this.agentCooldown = null;
      cx.spawn(async (cx) => {
        try {
          const [gh, az, creds] = await Promise.all([
            api("/settings/github"),
            api("/settings/azure-devops").catch(() => ({ configured: false })),
            api("/settings/credentials").catch(() => []),
          ]);
          this.github = gh ?? { configured: false };
          this.azureDevops = az ?? { configured: false };
          const match = Array.isArray(creds) ? creds.find((c) => c.agent === p.ticket?.agent) : null;
          this.agentCooldown = match?.cooldown ?? null;
        } catch (e) {
          this.github = { configured: false };
          this.azureDevops = { configured: false };
          this.error = String(e?.message ?? e);
        }
        cx.notify();
      });
      return;
    }
    if (this.view === "tunnels") {
      this.tunnelPort = InputState.new({ value: "5173", placeholder: "5173" });
      this.tunnelLocalPort = InputState.new({ value: "", placeholder: "auto (o igual)" });
      this.tunnels = null;
      this.loadTunnels(cx);
      return;
    }
    if (this.view === "delete") {
      this.preview = null;
      this.force = false;
      cx.spawn(async (cx) => {
        try {
          this.preview = await getDeletePreview(api, p.ticketId);
        } catch (e) {
          this.error = String(e?.message ?? e);
        }
        cx.notify();
      });
      return;
    }
    if (this.view === "cancel" || this.view === "deliver" || this.view === "approve" || this.view === "finish") return;
    if (this.view === "nudge") {
      this.message = TextareaState.new({ placeholder: "qué le dices al agente (llega a su terminal)" });
      return;
    }
    if (this.view === "pick") return;
    if (this.view === "hub-new") {
      this.initHubNew(cx);
      return;
    }
    if (this.view === "catalog-new") {
      this.initHubNew(cx, "catalog");
      return;
    }
    if (this.view === "create") {
      this.mode = "repo";
      this.agent = "pi";
      this.team_engine = "hc";
      this.errors = {};
      this.setup = null;
      this.selectedModel = null; // null = '(por defecto)'
      cx.spawn(async (cx) => {
        try {
          this.setup = await api("/setup");
        } catch {
          this.setup = null;
        }
        cx.notify();
      });
      this.fields = {
        title: InputState.new({ placeholder: "título del ticket" }),
        model: InputState.new({ placeholder: "por defecto" }),
        issue: InputState.new({ placeholder: "https://github.com/org/repo/issues/123 (o pulsa Buscar)" }),
        repo: InputState.new({ placeholder: "https://github.com/org/repo o https://dev.azure.com/org/proyecto/_git/repo" }),
        repos: TextareaState.new({ placeholder: "un repo por línea: https://github.com/org/repo [agente]" }),
        hub: InputState.new({ placeholder: "https://github.com/org/hub o https://dev.azure.com/org/proyecto/_git/hub" }),
        base: InputState.new({ placeholder: "rama base (opcional: main)" }),
        budget: InputState.new({ value: "2" }),
        timeout: InputState.new({ value: "0", placeholder: "0 = sin timeout" }),
        loopMax: InputState.new({ value: "10", placeholder: "iteraciones" }),
      };
      // LOOP P1: «Modo loop» (hub only): off; iterations from Ajustes, or «sin límite».
      this.loop = false;
      this.loopUnlimited = false;
      cx.spawn(async (cx) => {
        try {
          const d = await api("/settings/loop");
          if (Number.isInteger(d?.max_iterations)) this.fields.loopMax.set_value(String(d.max_iterations));
        } catch {}
        cx.notify();
      });
      // Plan bond-app-nuevo-ticket (P2): la issue se busca, no se pega (D2/D4). Jira hasta P3.
      this.issueProvider = "github";
      this.pickedIssue = null;
      this.carryBody = true; // lleva el cuerpo de la issue a la historia salvo que se desmarque
      this.bondify = true; // bondifica el repo si no lo está salvo que se desmarque (P4, D-U)
      // Options by ticket kind (decision 2026-11-27, the person's): a hub ticket comes with
      // «Login de Azure» (when there is a usable session), «Docker en el run», «Navegador del
      // host» and «Modo loop» ticked; a repo ticket only with «Bondificar». applyKindDefaults()
      // sets them while the person has not touched them, so switching repo ↔ hub follows.
      this.docker = false;
      this.dockerTouched = false;
      this.hostBrowser = false;
      this.hostBrowserTouched = false;
      this.compressContext = false;
      this.compressTouched = false;
      this.headroomPi = null; // GET /settings/headroom: pi's providers the proxy would take
      cx.spawn(async (cx) => {
        try {
          this.headroomPi = (await api("/settings/headroom")) ?? { configured: false, providers: [] };
        } catch {
          this.headroomPi = { configured: false, providers: [] };
        }
        cx.notify();
      });
      this.loopTouched = false;
      this.kindDefaultsFor = null;
      this.azureLoginOn = false;
      this.azureTouched = false;
      this.azureSub = null; // null = the default subscription of Ajustes (D4)
      this.azureTenantSel = null; // null = the tenant of that default subscription
      this.azureSession = null;
      cx.spawn(async (cx) => {
        try {
          this.azureSession = (await api("/settings/azure-login")) ?? { configured: false };
          this.kindDefaultsFor = null; // the session is known now: re-apply the defaults
        } catch {
          this.azureSession = { configured: false };
        }
        cx.notify();
      });
      this.devcontainerRepo = null; // "owner/repo" con devcontainer detectado
      this.devcontainerChecked = null; // último "owner/repo@base" consultado
      // Dónde: el repo elegido es un hub (hub.toml) → el ticket va en modo hub, salvo que
      // la persona pida tratarlo como un repo normal.
      this.hubDetected = null; // URL del repo elegido cuando trae hub.toml
      this.hubAsRepo = false;
      this.issuePanel = null;
      this.issues = null;
      this.issuesLoading = false;
      this.issuesError = null;
      this.issueQuery = InputState.new({ placeholder: "filtra tus issues, escribe owner/repo para ver las de un repo, o pega la URL de una issue" });
      this.issueQuery.on("change", (_e, cx) => cx.notify());
      this.jiraQuery = InputState.new({ placeholder: "buscar por texto o clave en Jira (KEY-123)…" });
      this.jiraQuery.on("change", (_e, cx) => cx.notify());
      this.jiraResults = null;
      this.jiraSearching = false;
      // «Asignadas a mí»: on, the list is your open issues and «Buscar» stays within them;
      // off, it searches the whole site (and with no text lists its open issues).
      this.jiraMine = true;
      this.issueRepo = null;
      this.repoQuery = InputState.new({ placeholder: "buscar repo en favoritos, recientes, GitHub y Azure Repos (o pega su URL)" });
      this.repoQuery.on("change", (_e, cx) => cx.notify());
      // P4: con un repo de GitHub completo (escrito o elegido con su issue) se mira si trae
      // devcontainer; checkDevcontainer no repite la misma consulta.
      for (const f of [this.fields.repo, this.fields.base]) {
        f.on("change", (_e, cx) => this.checkDevcontainer(cx));
        f.on("blur", (_e, cx) => this.checkDevcontainer(cx));
      }
      this.assignedPool = null;
      this.poolLoading = false;
      this.repoResults = [];
      this.reposLoading = false;
      this.reposError = null;
      // Alta en tres bloques (Qué · Dónde · Quién; decisión 2026-11-24): la historia se ve y
      // se edita; el repo se elige aparte de la issue, con favoritos, recientes, GitHub y Azure.
      this.source = "github"; // github | jira | manual
      this.createKind = "scratch"; // scratch | pr
      this.prQuery = InputState.new({ placeholder: "buscar PR abierta (texto o owner/repo) o pegar URL de PR o rama" });
      this.prQuery.on("change", (_e, cx) => this.searchPrsSoon(cx));
      this.prResults = null;
      this.prSearching = false;
      this.prSearchErrors = {};
      this.prSearchFor = null;
      // Filtros de la búsqueda de PRs: host (todas | github | azure) y de quién (todas | assigned | author).
      this.prHost = "todas";
      this.prMine = "todas";
      this.prResolving = false;
      this.prResolvingUrl = null;
      this.prResolveError = null;
      this.prDisabled = {};
      this.pickedPr = null;
      this.prChoosing = true;
      this.choosing = true; // la lista de issues abierta (al elegir una se pliega)
      this.story = TextareaState.new({ placeholder: "qué tiene que hacer el agente: lo lee como primer mensaje" });
      this.story.set_rows(4);
      this.repoSel = null; // { url, label, host, base? } del bloque Dónde
      this.repoChoosing = true;
      this.repoFilter = "todos"; // todos | recientes | github | azure
      this.repoSuggest = null;
      this.repoSuggestLoading = false;
      this.repoSuggestErrors = {};
      this.repoSuggestFor = null;
      this.listRepos = []; // «Varios (hub)»: { url, label }
      this.optionsOpen = false;
      this.repoQuery.on("change", (_e, cx) => this.suggestReposSoon(cx));
      this.loadPool(cx);
      this.suggestRepos(cx, "");
      this.fields.title.focus();
      return;
    }

    // The text filter is typed here; repo and agent come from the picker (FILTER_KEY).
    const filter = shared(FILTER_KEY) ?? {};
    const initialText = String(filter.text ?? shared("bond.search") ?? "");
    this.search = InputState.new({ value: initialText, placeholder: "Buscar ticket o rama..." });
    this.search.on("change", (_e, cx) => {
      const val = this.search.value();
      setShared("bond.search", val);
      setShared(FILTER_KEY, { ...(shared(FILTER_KEY) ?? {}), text: val });
      cx.notify();
    });
    this.tickets = [];
    this.runs = [];
    this.agentStatus = {};
    this.apiError = null;
    this.loaded = false;
    this.seenRefresh = shared(REFRESH_KEY) ?? null;
    this.refresh(cx);
    cx.timer.every(POLL_MS, (cx) => this.refresh(cx));
    // Redraw at the poll granularity (3 s). Check every second for an immediate refresh
    // after a dialog of this mod launched, cancelled or deleted a run (it bumps the shared marker).
    cx.timer.every(1000, (cx) => {
      const marker = shared(REFRESH_KEY) ?? null;
      let dirty = false;
      if (marker !== this.seenRefresh) {
        this.seenRefresh = marker;
        this.refresh(cx);
      }
      const currentText = (shared(FILTER_KEY) ?? {}).text ?? shared("bond.search");
      if (currentText !== undefined && currentText !== this.search.value()) {
        this.search.set_value(String(currentText ?? ""));
        dirty = true;
      }
      if (dirty) cx.notify();
    });
    this.checkSetup(cx);
  }

  // W-P2: first launch — GET /setup says the orchestrator is not configured and the
  // wizard never finished, open the bond-settings wizard once per session. Everything
  // the person does is stored in the orchestrator, so closing it with Esc loses nothing.
  checkSetup(cx) {
    // Bond's welcome (frame.welcomed unset) goes first: it builds the image; ask again later.
    if (!shared("frame.welcomed")) {
      cx.timer.after(2000, (cx2) => this.checkSetup(cx2 ?? cx));
      return;
    }
    cx.spawn(async () => {
      if (wizardOffered) return;
      try {
        const state = await api("/setup");
        if (!needsWizard(state)) return;
        wizardOffered = true;
        openOverlay(settingsOverlay({ view: "wizard", step: 1 }));
      } catch {
        // no API: the board already shows its own «sin conexión» card.
      }
    });
  }

  refresh(cx) {
    if (this.refreshing) return;
    this.refreshing = true;
    cx.spawn(async (cx) => {
      try {
        const data = await loadBoard(api, hcGet);
        this.tickets = data.tickets;
        this.runs = data.runs;
        this.agentStatus = data.agentStatus;
        this.apiError = null;
        this.loaded = true;
      } catch (e) {
        // The API is down or refused: say so; the next poll retries on its own.
        this.apiError = String(e?.message ?? e);
      } finally {
        this.refreshing = false;
      }
      cx.notify();
    });
  }

  // ---- dialogs (this mod opened as an overlay) ----

  launch(cx) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await launchTicket(api, p.ticket.id, p.runs ?? [], "");
        notify({ title: "Run lanzado", body: p.ticket.title, level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        // Also as a toast: the dialog may be gone by the time the start fails.
        notify({ title: "No se pudo lanzar el run", body: this.error, level: "error" });
        setShared(REFRESH_KEY, Date.now());
        this.busy = false;
        cx.notify();
      }
    });
  }

  cancel(cx) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        if (p.machine) {
          try {
            const list = spaces() ?? [];
            // Every space of the run's machine (an early bond-init one and gru's).
            for (const sp of list.filter((s) => s.machine === p.machine)) run("space.close", { id: sp.id, confirmed: true });
          } catch {}
        }
        await cancelRun(api, p.runId);
        notify({ title: "Run cancelado", body: p.title, level: "info" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  finish(cx) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await finishRun(api, p.runId);
        notify({ title: "Terminado", body: p.title, level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  deliver(cx) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await deliverRun(api, p.runId);
        notify({ title: "Entregando", body: `${p.title}: verificación, push y PR`, level: "info" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  approve(cx) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await approveHubFixes(api, p.runId);
        // Say which fixes did not apply and why (issue #9: only a count, and it looked like nothing happened).
        const failed = res?.failed?.length ? `\nSin aplicar: ${res.failed.join("; ")}` : "";
        notify({ title: res?.failed?.length ? "Arreglos aplicados en parte" : "Arreglos aplicados", body: `${p.title}: se vuelve a analizar el hub${failed}`, level: res?.failed?.length ? "warning" : "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  proceed(cx) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await proceedHub(api, p.runId);
        notify({ title: "Equipo en marcha", body: `${p.title}: sigue sin los repos que pedía el análisis`, level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  nudge(cx) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await nudgeRun(api, p.runId, this.message.value());
        notify({ title: "Mensaje enviado al agente", body: p.title, level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  create(cx) {
    if (this.busy) return;
    const p = props();
    const v = (k) => this.fields[k].value();
    let modelVal = null;
    if (this.agent === "pi") {
      const models = Array.isArray(this.setup?.models) ? this.setup.models : [];
      if (models.length > 0) {
        modelVal = this.selectedModel || null;
      } else {
        modelVal = v("model") || null;
      }
    }
    // Dónde: the chosen repo (or the typed URL) and the chips of «Varios (hub)».
    const repoUrl = this.repoSel?.url ?? v("repo");
    const reposText = this.listRepos.map((r) => r.url).join("\n");
    const storyText = String(this.story.value() ?? "");
    const check = this.createKind === "pr"
      ? validateNewTicket({
          kind: "pr",
          source_pr_url: this.pickedPr?.url ?? "",
          is_hub: Boolean(this.pickedPr?.is_hub),
          hub_url: !this.pickedPr?.is_hub && this.pickedPrHub ? this.pickedPrHub : undefined,
          title: v("title"), model: modelVal, agent: this.agent, team_engine: this.team_engine,
          budget: v("budget"), timeout: v("timeout"),
          story: storyText.trim() ? storyText : this.pickedPr ? "" : undefined,
          bondify: this.bondify,
          docker: this.docker,
          host_browser: this.hostBrowser,
          compress_context: this.compressContext && compressApplies(this.agent, this.headroomPi).applies,
          azure_login: this.azureLoginOn && Boolean(this.azureSession?.configured), azure_subscription: azureChoices(this.azureSession, this.azureTenantSel ?? null, this.azureSub ?? null).subscription,
          loop: this.loop && this.loopAvailable(), loop_max: v("loopMax"), loop_unlimited: this.loopUnlimited,
        })
      : validateNewTicket({
          title: v("title"), issue: v("issue"), mode: this.mode, repo: repoUrl, repos: reposText, hub: v("hub"),
          base: v("base"), model: modelVal, agent: this.agent, team_engine: this.team_engine, budget: v("budget"), timeout: v("timeout"),
          // Desmarcado con issue que trae cuerpo = story "" explícita (el agente arranca sin
          // historia); sin issue o sin cuerpo = undefined (comportamiento heredado).
          // The story is what the box holds: emptied on purpose with an issue = "" (the agent
          // starts without it); nothing typed and no issue = undefined (legacy behaviour).
          story: storyText.trim() ? storyText : this.pickedIssue ? "" : undefined,
          bondify: this.bondify,
          docker: this.docker,
          host_browser: this.hostBrowser,
          compress_context: this.compressContext && compressApplies(this.agent, this.headroomPi).applies,
          azure_login: this.azureLoginOn && Boolean(this.azureSession?.configured), azure_subscription: azureChoices(this.azureSession, this.azureTenantSel ?? null, this.azureSub ?? null).subscription,
          loop: this.loop && this.loopAvailable(), loop_max: v("loopMax"), loop_unlimited: this.loopUnlimited,
        });
    this.errors = check.errors;
    this.error = null;
    if (!check.ok) {
      cx.notify();
      return;
    }
    this.busy = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const ticket = await createTicket(api, check.body);
        notify({ title: "Ticket creado", body: `${ticket?.title ?? check.body.title} · en Ready`, level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        // The API's own validation (e.g. an agent the runner image doesn't carry, or source_*).
        this.error = formatSourceError(e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  pick(value) {
    const p = props();
    setShared(FILTER_KEY, { ...(shared(FILTER_KEY) ?? {}), [p.field]: value });
    closeOverlay(p.overlay);
  }

  key(e, cx) {
    if (e.key === "escape") {
      closeOverlay(props().overlay);
      cx.stop_propagation();
    }
    // Enter en el panel de repos busca en GitHub sin salir del teclado.
    if (e.key === "enter" && this.view === "create" && this.issuePanel === "repos") {
      this.searchReposOn(cx);
      cx.stop_propagation();
    }
    if (e.key === "enter" && this.view === "create" && this.createKind === "pr") {
      const q = String(this.prQuery.value() ?? "").trim();
      if (/^https?:\/\//.test(q)) {
        this.resolvePr(q, cx);
        cx.stop_propagation();
      }
    }
  }

  // ---- board actions ----

  openCardMenu(card) {
    openOverlay({
      mod: "bond-board", kind: "popup", width: 220,
      props: { view: "card-menu", cardId: card.id, card },
    });
  }

  openLaunch(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 460,
      props: { view: "launch", ticket: this.ticketOf(card), runs: this.runs, destinations: card.destinations },
    });
  }

  openCancel(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 420,
      props: { view: "cancel", runId: card.run.id, title: card.title, machine: card.run?.hc_machine },
    });
  }

  openDeliver(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 460,
      props: { view: "deliver", runId: card.run.id, title: card.title, branch: card.branch, repo: card.repo, destinations: card.destinations },
    });
  }

  openNudge(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 520,
      props: {
        view: "nudge", runId: card.run.id, title: card.title, reason: card.failureReason,
        hubBlocked: card.hubBlocked, hub: Boolean(card.hub), canApprove: Boolean(card.canApprove), canProceed: Boolean(card.canProceed),
        gaps: card.analysis?.gaps ?? [], summary: card.analysis?.summary ?? null,
      },
    });
  }

  finishCard(card, cx) {
    if (!card?.run?.id) return;
    this.busy = true;
    if (cx && typeof cx.notify === "function") cx.notify();
    const spawnFn = cx && typeof cx.spawn === "function" ? cx.spawn.bind(cx) : (fn) => fn(cx);
    spawnFn(async (c) => {
      try {
        await finishRun(api, card.run.id);
        setShared(REFRESH_KEY, Date.now());
        notify({ title: "Terminado", body: card.title, level: "success" });
        if (c && typeof this.refresh === "function") await this.refresh(c);
      } catch (e) {
        this.error = String(e?.message ?? e);
      } finally {
        this.busy = false;
        if (c && typeof c.notify === "function") c.notify();
        else if (cx && typeof cx.notify === "function") cx.notify();
      }
    });
  }

  openFinish(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 440,
      props: { view: "finish", runId: card.run.id, title: card.title },
    });
  }

  openApprove(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 520,
      props: { view: "approve", runId: card.run.id, title: card.title, gaps: card.analysis?.gaps ?? [] },
    });
  }

  openProceed(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 520,
      props: { view: "proceed", runId: card.run.id, title: card.title, gaps: card.analysis?.gaps ?? [], summary: card.analysis?.summary ?? null },
    });
  }

  openUpgrade(card) {
    this.upOpts = upgradeDefaults(card);
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 520,
      props: { view: "upgrade", runId: card.run.id, title: card.title, agent: card.agent || "pi", imageOutdated: Boolean(card.imageOutdated) },
    });
  }

  upgrade(cx) {
    if (this.busy) return;
    const p = props();
    const opts = this.upOpts ?? { host_browser: false, compress_context: false, docker: false };
    const compressOk = compressApplies(p.agent || "pi", this.headroomPi).applies;
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await upgradeRunContainer(api, p.runId, {
          host_browser: Boolean(opts.host_browser),
          compress_context: Boolean(opts.compress_context && compressOk),
          docker: Boolean(opts.docker),
        });
        notify({ title: "Contenedor actualizado", body: `${p.title}: sigue en la imagen actual`, level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        cx.notify();
      }
    });
  }

  openCreate() {
    openOverlay(createOverlay());
  }

  openPick(field, options) {
    const current = (shared(FILTER_KEY) ?? {})[field] ?? null;
    openOverlay({ mod: "bond-board", kind: "popup", width: 260, props: { view: "pick", field, options, current } });
  }

  openPr(card) {
    if (!card.prUrl) return;
    exec("xdg-open", [card.prUrl]).catch(() => {
      notify({ title: `PR #${card.prNumber}`, body: card.prUrl, level: "info" });
    });
  }

  openTunnels(card) {
    if (!card?.run?.id) return;
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 520,
      props: { view: "tunnels", runId: card.run.id, title: card.title },
    });
  }

  loadTunnels(cx) {
    const p = props() ?? {};
    if (!p.runId) return;
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/runs/${encodeURIComponent(p.runId)}/tunnels`);
        this.tunnels = res?.tunnels ?? [];
      } catch (e) {
        this.tunnels = [];
        this.error = String(e?.message ?? e);
      }
      cx.notify();
    });
  }

  addTunnel(cx, samePort = false) {
    const p = props() ?? {};
    const port = Number(String(this.tunnelPort?.value?.() ?? "").trim());
    if (!Number.isInteger(port) || port < 1 || port > 65535) {
      this.error = "Introduce un puerto de contenedor válido (1–65535)";
      cx.notify();
      return;
    }
    const localRaw = samePort ? String(port) : String(this.tunnelLocalPort?.value?.() ?? "").trim();
    let localPort;
    if (localRaw !== "") {
      localPort = Number(localRaw);
      if (!Number.isInteger(localPort) || localPort < 1 || localPort > 65535) {
        this.error = "Introduce un puerto local válido (1–65535) o déjalo vacío";
        cx.notify();
        return;
      }
    }
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const body = localPort !== undefined ? { port, local_port: localPort } : { port };
        const res = await api(`/runs/${encodeURIComponent(p.runId)}/tunnels`, {
          method: "POST",
          body,
        });
        const list = await api(`/runs/${encodeURIComponent(p.runId)}/tunnels`);
        this.tunnels = list?.tunnels ?? [];
        if (res?.url) {
          exec("xdg-open", [res.url]).catch(() => {
            notify({ title: `Puerto ${port}`, body: res.url, level: "info" });
          });
        }
      } catch (e) {
        this.error = String(e?.message ?? e);
      } finally {
        this.busy = false;
      }
      cx.notify();
    });
  }

  removeTunnel(cx, port) {
    const p = props() ?? {};
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await api(`/runs/${encodeURIComponent(p.runId)}/tunnels/${encodeURIComponent(String(port))}`, { method: "DELETE" });
        const list = await api(`/runs/${encodeURIComponent(p.runId)}/tunnels`);
        this.tunnels = list?.tunnels ?? [];
      } catch (e) {
        this.error = String(e?.message ?? e);
      } finally {
        this.busy = false;
      }
      cx.notify();
    });
  }

  openArtifacts(card, overlay) {
    const runId = card?.run?.id;
    if (!runId) return;
    api(`/runs/${encodeURIComponent(runId)}/artifacts/session`, { method: "POST" })
      .then((res) => {
        if (overlay) closeOverlay(overlay);
        if (res?.url) {
          return exec("xdg-open", [res.url]).catch(() => {
            notify({ title: "Artefactos", body: res.url, level: "info" });
          });
        }
      })
      .catch((e) => {
        if (overlay) closeOverlay(overlay);
        notify({ title: "Artefactos", body: String(e?.message ?? e), level: "error" });
      });
  }

  openVsCode(card, overlay) {
    const runId = card?.run?.id;
    if (!runId) return;
    api(`/runs/${encodeURIComponent(runId)}/vscode`, { method: "POST" })
      .then((res) => {
        if (overlay) closeOverlay(overlay);
        if (res?.uri) {
          return exec("code", ["--folder-uri", res.uri]).catch(() => {
            notify({
              title: "VS Code",
              body: `No se pudo abrir 'code' (instala VS Code y la extensión Dev Containers). URI: ${res.uri}`,
              level: "warning",
            });
          });
        }
      })
      .catch((e) => {
        if (overlay) closeOverlay(overlay);
        notify({ title: "VS Code", body: String(e?.message ?? e), level: "error" });
      });
  }

  openDelete(card) {
    openOverlay({
      mod: "bond-board", kind: "dialog", modal: true, width: 480,
      props: { view: "delete", ticketId: card.id, title: card.title, status: card.status, column: card.column, machine: card.run?.hc_machine },
    });
  }

  deleteTicketConfirmed(cx, force = false) {
    if (this.busy) return;
    const p = props();
    this.busy = true;
    this.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        if (p.machine) {
          try {
            const list = spaces() ?? [];
            // Every space of the run's machine (an early bond-init one and gru's).
            for (const sp of list.filter((s) => s.machine === p.machine)) run("space.close", { id: sp.id, confirmed: true });
          } catch {}
        }
        await deleteTicket(api, p.ticketId, force);
        notify({ title: "Ticket borrado", body: p.title, level: "info" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(p.overlay);
      } catch (e) {
        this.error = String(e?.message ?? e);
        this.busy = false;
        if (this.preview) {
          this.preview.requires_force = true;
          if (!this.preview.remote_branches || this.preview.remote_branches.length === 0) {
            this.preview.remote_branches = [{ branch: p.branch || "remota", exists: true, merged: false }];
          }
        }
        cx.notify();
      }
    });
  }

  spaceForCard(card) {
    const machine = card?.run?.hc_machine;
    if (!machine) return null;
    try {
      const list = spaces() ?? [];
      return list.find((s) => s.machine === machine) ?? null;
    } catch {
      return null;
    }
  }

  syncSpaces(cards) {
    try {
      const list = spaces() ?? [];
      for (const card of cards ?? []) {
        const machine = card?.run?.hc_machine;
        if (!machine || !card.title) continue;
        const sp = list.find((s) => s.machine === machine);
        if (sp && sp.name !== card.title) {
          try {
            run("space.rename", { id: sp.id, name: card.title });
          } catch {}
        }
      }
    } catch {}
  }

  backToKanban(cx) {
    this.boardMode = "kanban";
    this.selectedCardId = null;
    setShared(SELECTED_RUN_KEY, null);
    setShared(SELECTED_TICKET_KEY, null);
    try {
      run("layout.hide", { id: "console" });
    } catch {}
    try {
      run("layout.resize", { id: "board", weight: 3 });
    } catch {}
    if (cx) cx.notify();
  }

  selectCard(card, cx) {
    // Un ticket Ready sin run no tiene sesión propia: no se salta a ninguna consola
    // (antes caía en el espacio que estuviera seleccionado, que no era el suyo);
    // el clic abre el lanzador, que es la acción de un Ready (D4).
    if (!card.run) {
      this.selectedCardId = card.id;
      setShared(SELECTED_TICKET_KEY, card.id);
      if (cx) cx.notify();
      this.openLaunch(card);
      return;
    }
    this.selectedCardId = card.id;
    setShared(SELECTED_RUN_KEY, card.run?.id ?? null);
    setShared(SELECTED_TICKET_KEY, card.id);
    this.boardMode = "session";
    try {
      run("layout.show", { id: "console" });
    } catch {}
    try {
      run("layout.show", { id: "main" });
    } catch {}
    try {
      run("layout.resize", { id: "board", px: 38 });
    } catch {}
    const sp = this.spaceForCard(card);
    if (sp) {
      if (card.title && sp.name !== card.title) {
        try {
          run("space.rename", { id: sp.id, name: card.title });
        } catch {}
      }
      try {
        run("space.select", { id: sp.id });
      } catch {}
    } else if (card.run?.hc_machine && ["running", "waiting", "verifying", "blocked", "analyzing"].includes(String(card.run.state))) {
      // E1 (plan bond-app-pestanas-paneles): the run gets its own space on its machine,
      // never a terminal.show over whatever tab was open. space.new brings a shell in the
      // "bond-init" tab; bond-agents gives the orchestrator its own tab and closes that one.
      try {
        run("space.new", { machine: card.run.hc_machine, name: card.title || card.id, tab: "bond-init", argv: INIT_ARGV });
      } catch {}
    } else if (card.terminal) {
      try {
        run("terminal.show", { terminal: card.terminal });
      } catch {
        try {
          run("terminal.peek", { terminal: card.terminal });
        } catch {}
      }
    }
    if (cx) cx.notify();
  }

  openSession(card, cx) {
    this.selectCard(card, cx);
  }

  copyToClipboard(text, cx) {
    if (!text) return;
    try {
      if (cx && typeof cx.write_to_clipboard === "function") {
        cx.write_to_clipboard(text);
        notify({ title: "Copiado al portapapeles", body: text, level: "info" });
        return;
      }
    } catch {}
    try {
      exec("wl-copy", [text]).catch(() => {
        exec("xclip", ["-selection", "clipboard"], { on: null }).catch(() => {});
      });
    } catch {}
    notify({ title: "Copiado al portapapeles", body: text, level: "info" });
  }

  openContainerShell(card, cx) {
    const machine = card?.run?.hc_machine;
    if (!machine) {
      if (card?.containerCommand) {
        this.copyToClipboard(card.containerCommand, cx);
      }
      return;
    }

    this.selectCard(card, cx);

    const folder = card.hub ? "/workspace/hub" : "/workspace";
    const tabName = "shell";
    // Plan bond-app-ajustes-imagen P3: zsh (oh-my-zsh, grupo «shell» de la imagen) when the
    // container has it, bash otherwise. Only this human shell: the agents keep bash.
    const argv = SHELL_ARGV;

    try {
      const sp = this.spaceForCard(card);
      if (sp) {
        run("tab.new", {
          space: sp.id,
          name: tabName,
          folder,
          argv,
        });
      } else {
        run("space.new", {
          machine,
          name: card.title || card.id,
          tab: tabName,
          folder,
          argv,
        });
      }
    } catch {
      try {
        run("terminal.open", { name: tabName, place: "tab", folder });
      } catch {}
    }
  }

  ticketOf(card) {
    return this.tickets.find((t) => t.id === card.id);
  }

  // ---- drawing ----

  button(id, text, kind, action, compact = false) {
    const t = theme();
    const primary = kind === "primary";
    const danger = kind === "danger";
    return h_flex().id(id).h(compact ? 22 : UI.button).px(compact ? 6 : 10).items_center().rounded(UI.radius).border_1()
      .border_color(primary ? t.solid : danger ? t.blocked : t.border)
      .bg(primary ? t.solid : t.raised)
      .text_color(primary ? t.solid_foreground : danger ? t.blocked : t.foreground)
      .text_size(compact ? UI.text.tiny : UI.text.small).font_family("JetBrains Mono").font_medium().cursor_pointer().hover((s) => s.opacity(0.85))
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => { cx.stop_propagation(); action(cx); })
      .child(String(text));
  }

  card(card) {
    const t = theme();
    const mono = (el) => el.font_family("JetBrains Mono");
    const color = stateColor(t, card.column);
    const isSelected = this.selectedCardId === card.id;
    // The state's color goes on the card's border for the columns that ask for attention
    // (running, waiting, error); ready and finished stay neutral.
    const attention = ["running", "waiting", "error"].includes(card.column) || card.status === "waiting";
    const cardBorder = isSelected ? t.ring : (attention ? color : t.border);
    const hovered = this.hoveredCard === card.id;
    const action = this.primaryAction(card);
    const chip = issueChip(card.issueUrl, card.repoKeys?.[0]);
    const azure = /dev\.azure\.com|visualstudio\.com/.test(String(card.repoUrl ?? ""));
    const hubLabel = card.hub ? String(card.hub.label || card.hub.url || "hub").replace(/^hub\s+/i, "") : "";
    const hubRepos = card.hub ? cleanRepoChips(Array.isArray(card.hub.repos) ? card.hub.repos : [], hubLabel) : [];
    const money = card.run ? `$${(card.costUsd || 0).toFixed(2)}` : "$0.00";

    const body = v_flex().flex_1().min_w(0).p(8).gap(5)
      // 1. State, issue and, on hover, the state's main action; «⋯» always.
      .child(h_flex().items_center().gap(4).min_w(0)
        .child(mono(div().flex_none().px(6).py(1).rounded(UI.radius).bg(t.raised).border_1().border_color(color)
          .text_size(UI.text.tiny).font_semibold().text_color(color)).child(spanishStateLabel(card.column, card.status)))
        .when(Boolean(chip), (el) => el.child(mono(div().id(`card-issue-${card.id}`).flex_none().px(5).py(1).rounded(UI.radius)
          .bg(t.raised).border_1().border_color(t.border).text_size(UI.text.tiny).text_color(markColor(t, chip.host)).cursor_pointer()
          .hover((s) => s.bg(t.hover)).tooltip(`Abrir ${chip.url}`)
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .on_click((_e, cx) => { cx.stop_propagation(); exec("xdg-open", [chip.url]).catch(() => {}); }))
          .child(chip.label)))
        .child(div().flex_1())
        .when(hovered && Boolean(action), (el) => el.child(this.button(`card-act-${card.id}`, action[1], "primary", () => action[2](), true)))
        .child(mono(div().id(`card-menu-btn-${card.id}`).flex_none().px(4).rounded(UI.radius)
          .text_size(UI.text.small).text_color(t.muted).cursor_pointer()
          .hover((s) => s.bg(t.hover).text_color(t.foreground))
          .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
          .on_click((_e, cx) => { cx.stop_propagation(); this.openCardMenu(card); }))
          .child("⋯")))
      // 2. Title, two lines at most (the full one in its tooltip).
      .child(div().id(`card-title-${card.id}`).max_h(36).overflow_hidden().tooltip(String(card.title || card.id || ""))
        .text_size(UI.text.title).font_semibold().font_family(UI.fontSans).text_color(t.foreground)
        .child(String(card.title || card.id || "")))
      // 3. Where: host, repo (or hub and its repos) and branch.
      .child(mono(h_flex().gap(5).items_center().min_w(0).text_size(UI.text.small))
        .when(Boolean(card.hub), (el) => el
          .child(div().flex_none().text_color(t.accent).child("⬡"))
          .child(div().flex_none().max_w(140).truncate().text_color(t.muted).child(hubLabel))
          .when(hubRepos.length > 0, (sub) => sub.child(div().flex_none().text_color(t.dim).child(`${hubRepos.length} repos`))))
        .when(!card.hub && Boolean(card.repo), (el) => el
          .child(div().flex_none().text_size(UI.text.tiny).text_color(markColor(t, azure ? "azure" : "github")).child(azure ? "AZ" : "GH"))
          .child(div().flex_none().max_w(160).truncate().text_color(t.muted).child(String(card.repo))))
        .when(Boolean(card.branch), (el) => el
          .child(div().flex_none().text_color(t.dim).child("·"))
          .child(div().flex_1().min_w(0).truncate().text_color(t.dim).child(String(card.branch)))))
      // 4. Who and how long.
      .child(mono(h_flex().gap(6).items_center().text_size(UI.text.small).text_color(t.dim))
        .child(div().flex_1().min_w(0).truncate().child(`${card.agent || "agente"} · ${card.agentState || "listo"}`))
        .when(CONFIG.costs, (el) => el.child(div().flex_none().text_color(t.working).child(money)))
        .when(Boolean(card.elapsed), (el) => el.child(div().flex_none().text_color(t.muted).child(`⏱ ${card.elapsed}`))))
      // Why it stopped, and a hub's check.
      .when(Boolean(card.failureReason) || Boolean(card.hub && card.analysis), (el) =>
        el.child(mono(v_flex().p(6).rounded(UI.radius).bg(t.popover).border_1().border_color(t.border).gap(3).text_size(UI.text.tiny))
          .when(Boolean(card.failureReason), (sub) => sub.child(h_flex().items_center().gap(4)
            .child(div().font_semibold().text_color(color).flex_none().child("motivo:"))
            .child(div().text_color(t.foreground).truncate().child(String(card.failureReason)))))
          .when(Boolean(card.hub), (sub) => {
            const ready = !card.analysis || card.analysis.status === "ready" || card.analysis.status === "ok" || (card.analysis.fixable === 0 && !card.hubBlocked);
            return sub.child(h_flex().items_center().justify_between().gap(4)
              .child(div().text_color(t.dim).child("bond hub check:"))
              .child(div().font_medium().text_color(ready ? t.working : stateColor(t, "waiting"))
                .child(ready ? "análisis: listo" : (card.analysis?.fixable ? `${card.analysis.fixable} arreglos pendientes` : "análisis: revisión"))));
          })))
      .children((card.deliveries || []).filter((d) => d.prUrl).map((d) => mono(div().text_size(UI.text.small).truncate()
        .text_color(d.status === "failed" ? t.blocked : t.accent)).child(String(`${d.name}: PR #${d.prNumber}`))))
      .when(Boolean(card.prUrl) && (card.deliveries || []).length === 0, (el) => el.child(mono(div().text_size(UI.text.small).text_color(t.accent).truncate()).child(`PR #${card.prNumber}`)))
      .when(card.verifyFailures > 0 && card.status !== "pr_ready" && card.status !== "finished",
        (el) => el.child(mono(div().text_size(UI.text.small).text_color(t.dim)).child(`verificación fallida ${card.verifyFailures} ${card.verifyFailures === 1 ? "vez" : "veces"}`)))
      .when(Boolean(card.imageOutdated),
        (el) => el.child(mono(div().text_size(UI.text.tiny).text_color(stateColor(t, "waiting"))).child("Imagen desactualizada")));

    return h_flex().id(`card-${card.id}`).flex_none().items_stretch().rounded(UI.radiusLg).overflow_hidden()
      .bg(isSelected ? t.selected : t.surface)
      .border_1().border_color(cardBorder)
      .cursor_pointer().hover((s) => s.bg(t.hover))
      .tooltip(card.run ? "Abrir la sesión" : "Lanzar el ticket")
      .on_hover((h, cx) => {
        const next = h ? card.id : (this.hoveredCard === card.id ? null : this.hoveredCard);
        if (next !== this.hoveredCard) { this.hoveredCard = next; cx.notify(); }
      })
      .on_click((_e, cx) => this.selectCard(card, cx))
      .on_mouse_down("right", (_e, cx) => {
        cx.stop_propagation();
        this.openCardMenu(card);
      })
      .child(body);
  }

  // An empty column placeholder matching design (only «Listos» on a board with no ticket)
  emptyColumnPlaceholder(colId) {
    const t = theme();
    const conf = {
      ready: { icon: "📋", title: "Sin tareas pendientes", subtitle: "Crea uno con «+ Nuevo ticket»" },
      running: { icon: "⚡", title: "Ningún run en proceso", subtitle: null },
      waiting: { icon: "⏳", title: "Sin tareas en espera", subtitle: null },
      finished: { icon: "✓", title: "Ninguna tarea finalizada hoy", subtitle: null },
      error: { icon: "⚠️", title: "Sin errores reportados", subtitle: null },
    };
    const c = conf[colId] ?? { icon: "▫", title: "Columna vacía", subtitle: null };
    // Same height in every column, with or without a subtitle (content centered).
    return v_flex()
      .w_full()
      .h(EMPTY_COLUMN_H)
      .flex_none()
      .px(12)
      .gap(4)
      .items_center()
      .justify_center()
      .rounded(UI.radius)
      .border_2()
      .border_dashed()
      .border_color(t.border)
      .text_center()
      .font_family(UI.fontSans)
      .child(div().text_size(18).text_color(t.dim).child(c.icon))
      .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child(c.title))
      .when(Boolean(c.subtitle), (el) =>
        el.child(div().text_size(UI.text.tiny).text_color(t.dim).child(c.subtitle))
      );
  }

  /** One column. All of them share the board's width evenly; an empty one shows a short line
   *  under its header (the full hint only in «Listos» while the board has no ticket). With a
   *  column chosen in the title bar's counters it is the only one, its cards in a grid, and its
   *  header offers going back to every column. */
  column(col, only = null) {
    const t = theme();
    const color = stateColor(t, col.id);
    const count = col.cards.length;
    const alone = only === col.id;
    const colBorder = t.border;
    const header = h_flex().items_center().justify_between().gap(6).p(4).border_b(1).border_color(colBorder)
      .child(h_flex().items_center().gap(6).min_w(0)
        .child(div().size(8).rounded(4).flex_none().bg(count > 0 ? color : t.dim))
        .child(div().truncate().text_size(UI.text.small).font_bold().font_family(UI.fontSans).text_color(count > 0 ? color : t.muted).child(col.label.toUpperCase())))
      .child(h_flex().items_center().gap(6).flex_none()
        .when(alone, (el) => el.child(div().id("col-show-all").px(6).py(1).rounded(UI.radius).cursor_pointer()
          .text_size(UI.text.tiny).text_color(t.muted).hover((st) => st.bg(t.hover).text_color(t.foreground))
          .on_click((_e, cx) => { setShared(FILTER_KEY, { ...(shared(FILTER_KEY) ?? {}), column: null }); cx.notify(); })
          .child("Ver todas las columnas")))
        .child(div().px(7).py(1).rounded(12).bg(t.raised).border_1().border_color(count > 0 ? color : t.border)
          .text_size(UI.text.tiny).font_family("JetBrains Mono").font_semibold().text_color(count > 0 ? color : t.dim).child(String(count))));
    const empty = count === 0 && (col.id !== "ready" || this.boardHasCards)
      ? div().w_full().py(14).text_center().text_size(UI.text.small).font_family(UI.fontSans).text_color(t.dim).child(EMPTY_LINE[col.id] ?? "Vacía")
      : this.emptyColumnPlaceholder(col.id);
    return v_flex().id(`col-${col.id}`).flex_1().min_w(0).h_full().gap(6).p(8).bg(t.chrome).rounded(UI.radiusLg)
      .border_1().border_color(colBorder)
      .overflow_y_scrollbar()
      .child(header)
      .when(count === 0, (el) => el.child(empty))
      .when(alone && count > 0, (el) => el.child(h_flex().w_full().flex_wrap().gap(8).items_start()
        .children(col.cards.map((c) => div().w(UI.columnWidth + 70).flex_none().child(this.card(c))))))
      .when(!alone, (el) => el.children(col.cards.map((c) => this.card(c))));
  }

  /** The main action of a card's state, shown as the one primary button of the session
   *  header (the rest goes to its «⋯» menu): [id, label, action] or null. */
  primaryAction(card) {
    if (card.canNudge) return ["nudge", "Desbloquear…", () => this.openNudge(card)];
    if (card.canApprove) return ["approve", "Aprobar…", () => this.openApprove(card)];
    if (card.canProceed) return ["proceed", "Seguir…", () => this.openProceed(card)];
    if (card.canLaunch) return ["launch", "Lanzar…", () => this.openLaunch(card)];
    return null;
  }

  /** Session header (one line, 2026-11-23): back · state + title + short branch · Shell, the
   *  state's main action and «⋯» (Terminado, PR, copy docker exec, Cancelar, Borrar). The
   *  title's tooltip carries the full title, repo and branch. */
  renderSessionBar(card) {
    const t = theme();
    const colColor = stateColor(t, card.column);
    const primary = this.primaryAction(card);
    const repo = card.hub
      ? String(card.hub.label || card.hub.url || "hub").replace(/^hub\s+/i, "")
      : String(card.repo || "");
    const tip = [String(card.title || card.id), repo && `repo: ${repo}`, card.branch && `rama: ${card.branch}`].filter(Boolean).join("\n");
    const iconBtn = (id, label, tooltip, action) => div().id(id).flex_none().size(26).rounded(UI.radius)
      .flex().items_center().justify_center().text_size(UI.text.body).text_color(t.muted).cursor_pointer()
      .hover((st) => st.bg(t.hover).text_color(t.foreground)).tooltip(tooltip)
      .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
      .on_click((_e, cx) => { cx.stop_propagation(); action(cx); })
      .child(label);
    return h_flex()
      .id("bond-session-bar")
      .size_full()
      .min_w(0)
      .px(8)
      .gap(8)
      .items_center()
      .bg(t.chrome)
      .border_b(1)
      .border_color(t.border)
      .text_color(t.foreground)
      .child(iconBtn("btn-back-to-kanban", "←", "Volver al kanban", (cx) => this.backToKanban(cx)))
      .child(div().w(1).h(16).flex_none().bg(t.border))
      // State, title and short branch: the only part that shrinks
      .child(h_flex().flex_1().min_w(0).items_center().gap(8)
        .child(div().flex_none().font_family("JetBrains Mono").text_size(UI.text.tiny).font_semibold().text_color(colColor)
          .child(spanishStateLabel(card.column, card.status)))
        .child(div().id(`session-title-${card.id}`).flex_1().min_w(0).truncate().tooltip(tip)
          .font_semibold().text_size(UI.text.body).font_family(UI.fontSans).text_color(t.foreground)
          .child(String(card.title || card.id)))
        .when(Boolean(card.branch), (el) => el.child(h_flex().flex_none().max_w(180).items_center().gap(4).text_color(t.dim)
          .child(svg("mods/bond-board/branch.svg").size(12).flex_none())
          .child(div().min_w(0).truncate().font_family("JetBrains Mono").text_size(UI.text.tiny).child(String(card.branch).replace(/^feat\//, "")))))
      )
      // Actions: Shell, VS Code, the state's main action, «⋯»
      .child(h_flex().flex_none().items_center().gap(6)
        .when(Boolean(card.canShell), (el) => el.child(this.button(`session-shell-${card.id}`, "Shell", "plain", (cx) => this.openContainerShell(card, cx), true)))
        .when(Boolean(card.canShell), (el) => el.child(this.button(`session-vscode-${card.id}`, "VS Code", "plain", () => this.openVsCode(card), true)))
        .when(Boolean(primary), (el) => el.child(this.button(`session-${primary[0]}-${card.id}`, primary[1], "primary", () => primary[2](), true)))
        .child(iconBtn(`session-more-${card.id}`, "⋯", "Más acciones", () => openOverlay({
          mod: "bond-board", kind: "popup", width: 220,
          props: { view: "card-menu", cardId: card.id, card, session: true },
        }))));
  }

  // El orquestador nunca respondió: tarjeta centrada que explica cómo arreglarlo y permite
  // reintentar ya; el error crudo queda pequeño y tenue, para revisar (decisión 2026-11-19).
  renderApiDown() {
    const t = theme();
    return v_flex()
      .id("bond-api-down")
      .size_full()
      .items_center()
      .justify_center()
      .p(10)
      .bg(t.canvas)
      .text_color(t.foreground)
      .font_family("JetBrains Mono")
      .child(
        v_flex()
          .w(520)
          .max_w_full()
          .p(24)
          .gap(8)
          .items_center()
          .rounded(UI.radiusLg)
          .bg(t.chrome)
          .border_1()
          .border_color(t.border)
          .child(div().text_size(26).child("🔌"))
          .child(div().text_size(UI.text.title + 2).font_semibold().child("Sin conexión con el orquestador"))
          .child(div().text_size(UI.text.small).text_center().text_color(t.muted)
            .child(`El tablero necesita la API local en ${apiUrl()}. Arranca «bond-orchestrator start» en una terminal.`))
          .child(div().text_size(UI.text.tiny).text_color(t.dim).child("Se reintenta cada 3 segundos; al responder, el tablero solo se refresca."))
          .child(this.button("btn-api-retry", "Reintentar", "primary", (cx) => this.refresh(cx)))
          .child(div().pt(6).text_size(UI.text.tiny).text_center().text_color(t.dim).child(String(this.apiError ?? "")))
      );
  }

  // Primer refresco en vuelo: nada de kanbanes falsos con ceros.
  renderLoading() {
    const t = theme();
    return v_flex().id("bond-loading").size_full().items_center().justify_center().bg(t.canvas)
      .child(div().font_family("JetBrains Mono").text_size(UI.text.small).text_color(t.dim).child("Cargando el tablero…"));
  }

  renderBoard() {
    const t = theme();
    const cards = buildCards(this.tickets, this.runs, this.agentStatus);
    this.syncSpaces(cards);

    const counts = columnCounts(cards);
    let totalCost = 0;
    let totalBudget = 0;
    for (const c of cards) {
      totalCost += c.costUsd || 0;
      totalBudget += c.budgetUsd || 0;
    }
    // Las estadísticas solo se publican con carga real: sin ellas la barra de título
    // muestra «—» en vez de mentir con ceros (decisión 2026-11-19).
    if (this.loaded) {
      setShared("bond.board_stats", {
        total: cards.length,
        counts,
        cost: totalCost,
        budget: totalBudget,
      });
    } else {
      setShared("bond.board_stats", null);
    }

    if (this.boardMode === "session" && this.selectedCardId) {
      const activeCard = cards.find((c) => c.id === this.selectedCardId);
      if (activeCard) {
        return this.renderSessionBar(activeCard);
      }
      this.backToKanban();
    }

    const filter = shared(FILTER_KEY) ?? {};
    const sharedSearch = shared("bond.search");
    const inputSearch = this.search?.value?.() ?? "";
    const activeSearch = (typeof filter.text === "string" && filter.text.length > 0)
      ? filter.text
      : (inputSearch.length > 0 ? inputSearch : (sharedSearch ? String(sharedSearch) : ""));
    const searchVal = activeSearch.trim();
    // El primer refresco no ha completado: no se finge un tablero vacio, se dice lo que pasa
    // (decisión 2026-11-19).
    if (!this.loaded) {
      return this.apiError ? this.renderApiDown() : this.renderLoading();
    }

    const shown = filterCards(cards, { repo: filter.repo, agent: filter.agent, text: searchVal });
    // A column chosen in the title bar's counters is shown alone; «Con error» goes away
    // while it has nothing.
    const only = COLUMNS.some((c) => c.id === filter.column) ? filter.column : null;
    this.boardHasCards = shown.length > 0;
    const columns = groupByColumn(shown)
      .filter((col) => (only ? col.id === only : (col.id !== "error" || col.cards.length > 0)));

    return v_flex().id("bond-board").size_full().p(10).gap(8).bg(t.canvas).text_color(t.foreground)
      // La API cae tras haber cargado: se conserva el último kanban; el aviso no lleva el crudo.
      .when(Boolean(this.apiError), (el) => el.child(div().px(10).py(6).rounded(UI.radius).bg(t.raised).border_1().border_color(t.blocked)
        .text_size(UI.text.small).font_family("JetBrains Mono").text_color(t.blocked)
        .child(`Sin respuesta del orquestador (${apiUrl()}); se reintenta cada 3 s`)))
      .child(h_flex().id("bond-columns").w_full().min_w(0).flex_1().min_h(0).gap(8).items_stretch()
        .children(columns.map((col) => this.column(col, only))));
  }

  // A dialog fits its content up to most of the window; past that its body scrolls and the
  // title, the error and the buttons stay in view (size_full + min_h(0): see herdr-shell's root).
  renderDialog(title, body, actions) {
    const t = theme();
    return v_flex().id("bond-dialog").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .size_full().min_h(0).p(18).gap(10).bg(t.popover).rounded(UI.radiusLg).border_1().border_color(t.border).text_color(t.foreground).font_family("JetBrains Mono")
      .child(h_flex().flex_none().items_center().child(div().flex_1().text_size(UI.text.title + 2).font_semibold().child(title))
        .child(div().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .child(v_flex().id("bond-dialog-body").flex_1().min_h(0).gap(10).pr(4).overflow_y_scrollbar().children(body))
      .when(Boolean(this.error), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.blocked).child(this.error)))
      .child(h_flex().flex_none().pt(8).gap(8).justify_end().children(actions));
  }

  // One labelled field of the new-ticket form, with its error under it.
  field(label, control, error) {
    const t = theme();
    return v_flex().gap(3)
      .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child(label))
      .child(control)
      .when(Boolean(error), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(error)));
  }

  // A choice among a few (mode, agent): the chosen one in the accent's tint.
  choice(id, label, on, action) {
    const t = theme();
    return h_flex().id(id).flex_none().h(24).px(9).items_center().rounded(UI.radius).border_1()
      .border_color(on ? t.accent : t.input).bg(on ? t.selected : t.surface)
      .text_size(12).text_color(on ? t.foreground : t.muted).cursor_pointer()
      .hover((s) => s.bg(t.hover)).on_click((_e, cx) => { action(cx); cx.notify(); })
      .child(label);
  }

  // Plan bond-app-nuevo-ticket (P2): búsqueda combinada en el diálogo. Paso 1: repos —
  // los de tus issues asignadas, y búsqueda por nombre en GitHub (buscar + Buscar/Enter).
  // Paso 2: issues abiertas del repo elegido (ready primero, luego las tuyas).
  ghErrorText(e) {
    const msg = String(e?.message ?? e);
    if (this.issueProvider === "jira") {
      return msg === "jira_not_configured"
        ? "No hay credencial de Jira: conéctala en Ajustes (sección Jira) y reintenta."
        : msg === "jira_authentication_failed"
          ? "Credencial de Jira inválida: revísala en Ajustes (sección Jira)."
          : msg === "jira_api_error" || msg.startsWith("HTTP")
            ? "Jira Cloud no responde ahora mismo; reintenta."
            : msg;
    }
    return msg === "github_not_configured"
      ? "No hay sesión de GitHub: conéctala en Ajustes («Usar mi sesión de gh») y reintenta."
      : msg === "github_api_error" || msg.startsWith("HTTP")
        ? "GitHub no responde ahora mismo; reintenta."
        : msg;
  }

  searchIssues(cx) {
    if (this.issueProvider === "jira") {
      this.issuePanel = "jira";
      this.loadPool(cx);
      // Sin consulta se muestran las asignadas: los resultados de una búsqueda anterior
      // taparían el refresco de assignedPool (la panel prioriza jiraResults).
      if (String(this.jiraQuery.value() ?? "").trim() || !this.jiraMine) this.searchJiraOn(cx);
      else { this.jiraResults = null; cx.notify(); }
      return;
    }
    this.issuePanel = "repos";
    this.loadPool(cx);
    if (String(this.repoQuery.value() ?? "").trim()) this.searchReposOn(cx);
    else cx.notify();
  }

  loadPool(cx) {
    if (this.assignedPool || this.poolLoading) { cx.notify(); return; }
    this.poolLoading = true;
    this.reposError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const data = await listAssignedIssues(api, this.issueProvider);
        this.assignedPool = Array.isArray(data?.issues) ? data.issues : [];
      } catch (e) {
        this.reposError = this.ghErrorText(e);
      } finally {
        this.poolLoading = false;
        cx.notify();
      }
    });
  }

  /** «Asignadas a mí» on/off: back to your list, or the site's search with the same text. */
  toggleJiraMine(cx) {
    this.jiraMine = !this.jiraMine;
    this.jiraResults = null;
    const term = String(this.jiraQuery.value() ?? "").trim();
    if (term || !this.jiraMine) this.searchJiraOn(cx);
    else { this.loadPool(cx); cx.notify(); }
  }

  searchJiraOn(cx) {
    const term = String(this.jiraQuery.value() ?? "").trim();
    if ((!term && this.jiraMine) || this.jiraSearching) return;
    this.jiraSearching = true;
    this.reposError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const data = await searchJiraIssues(api, { q: term, mine: this.jiraMine });
        this.jiraResults = Array.isArray(data?.issues) ? data.issues : [];
      } catch (e) {
        this.reposError = this.ghErrorText(e);
      } finally {
        this.jiraSearching = false;
        cx.notify();
      }
    });
  }

  searchReposOn(cx) {
    const term = String(this.repoQuery.value() ?? "").trim();
    if (!term || this.reposLoading) return;
    this.reposLoading = true;
    this.reposError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const data = await searchRepos(api, term);
        this.repoResults = (Array.isArray(data?.repos) ? data.repos : []).map((r) => ({ key: String(r.full_name) }));
      } catch (e) {
        this.reposError = this.ghErrorText(e);
      } finally {
        this.reposLoading = false;
        cx.notify();
      }
    });
  }

  pickRepo(key, cx) {
    this.issueRepo = key;
    this.issuePanel = "issues";
    this.issues = null;
    this.issuesLoading = true;
    this.issuesError = null;
    cx.notify();
    const [owner, repo] = String(key).split("/");
    cx.spawn(async (cx) => {
      try {
        const data = await listRepoIssues(api, owner, repo);
        this.issues = Array.isArray(data?.issues) ? data.issues : [];
      } catch (e) {
        this.issuesError = this.ghErrorText(e);
      } finally {
        this.issuesLoading = false;
        cx.notify();
      }
    });
  }

  // Check del alta: el cuerpo de la issue viaja como historia del ticket (primer mensaje
  // del agente). Sin esto el agente arranca sin la US.
  issueBodyRow() {
    const t = theme();
    const bodyText = String(this.pickedIssue?.body ?? "").trim();
    if (!bodyText) return null;
    return h_flex()
      .id("iss-carry-body")
      .gap(7)
      .items_center()
      .px(2)
      .py(3)
      .cursor_pointer()
      .text_color(t.foreground)
      .font_family(UI.fontSans)
      .text_size(UI.text.small)
      .on_click((_e, cx) => {
        this.carryBody = !this.carryBody;
        cx.notify();
      })
      .child(
        div()
          .w(13).h(13).rounded(3).border_1()
          .border_color(this.carryBody ? t.accent : t.border)
          .bg(this.carryBody ? t.accent : t.input)
          .child(div().text_size(10).text_center().text_color(t.chrome).child(this.carryBody ? "✓" : ""))
      )
      .child(`Llevar el cuerpo de la issue a la historia (${bodyText.length} caracteres). Sin marcar, el agente arranca sin la US.`);
  }

  // P4 (D-U): bondificar automáticamente el repo si no tiene .bond/bond.toml
  bondifyRow() {
    const t = theme();
    return h_flex()
      .id("ticket-bondify")
      .gap(7)
      .items_center()
      .px(2)
      .py(3)
      .cursor_pointer()
      .text_color(t.foreground)
      .font_family(UI.fontSans)
      .text_size(UI.text.small)
      .on_click((_e, cx) => {
        this.bondify = !this.bondify;
        cx.notify();
      })
      .child(
        div()
          .w(13).h(13).rounded(3).border_1()
          .border_color(this.bondify ? t.accent : t.border)
          .bg(this.bondify ? t.accent : t.input)
          .child(div().text_size(10).text_center().text_color(t.chrome).child(this.bondify ? "✓" : ""))
      )
      .child("Bondificar el repo si no lo está (bond init + commit propio)");
  }

  // P4: «Docker en el run». Avisa del riesgo (contenedor privilegiado) en la propia casilla.
  dockerRow() {
    const t = theme();
    return v_flex().gap(2)
      .child(h_flex()
        .id("ticket-docker")
        .gap(7).items_center().px(2).py(3).cursor_pointer()
        .text_color(t.foreground).font_family(UI.fontSans).text_size(UI.text.small)
        .on_click((_e, cx) => {
          this.docker = !this.docker;
          this.dockerTouched = true;
          cx.notify();
        })
        .child(div().w(13).h(13).rounded(3).border_1()
          .border_color(this.docker ? t.accent : t.border)
          .bg(this.docker ? t.accent : t.input)
          .child(div().text_size(10).text_center().text_color(t.chrome).child(this.docker ? "✓" : "")))
        .child("Docker en el run (devcontainers, compose…)")
        .when(Boolean(this.devcontainerRepo), (el) => el.child(div().id("ticket-docker-devcontainer").text_size(UI.text.tiny).text_color(t.accent).child("el repo trae devcontainer"))))
      .when(this.docker, (el) => el.child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim)
        .child("El contenedor del run va privilegiado: un agente podría tomar este equipo (en Windows y Mac, la VM de Docker Desktop). La imagen necesita el grupo «Docker en el run».")));
  }

  /**
   * «Comprimir contexto (headroom)»: pi's own model providers go through a headroom proxy in the
   * run. Never the agents with a subscription login (account risk): they have headroom's MCP.
   */
  compressRow() {
    const t = theme();
    const { applies, why } = compressApplies(this.agent, this.headroomPi);
    if (!applies) {
      // Not for this ticket: shown off, saying why (the box is not ticked even on a hub).
      return v_flex().gap(2).opacity(0.6)
        .child(h_flex().id("ticket-compress-off").gap(7).items_center().px(2).py(3)
          .text_color(t.muted).font_family(UI.fontSans).text_size(UI.text.small)
          .child(div().w(13).h(13).rounded(3).border_1().border_color(t.border).bg(t.input))
          .child("Comprimir contexto (headroom)"))
        .child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim).child(why));
    }
    return v_flex().gap(2)
      .child(h_flex()
        .id("ticket-compress")
        .gap(7).items_center().px(2).py(3).cursor_pointer()
        .text_color(t.foreground).font_family(UI.fontSans).text_size(UI.text.small)
        .on_click((_e, cx) => {
          this.compressContext = !this.compressContext;
          this.compressTouched = true;
          cx.notify();
        })
        .child(div().w(13).h(13).rounded(3).border_1()
          .border_color(this.compressContext ? t.accent : t.border)
          .bg(this.compressContext ? t.accent : t.input)
          .child(div().text_size(10).text_center().text_color(t.chrome).child(this.compressContext ? "✓" : "")))
        .child("Comprimir contexto (headroom)"))
      .when(this.compressContext, (el) => el.child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim)
        .child("Solo pi con un modelo propio (un servidor compatible con OpenAI y su clave de API): su tráfico pasa por headroom en el run. Claude, Codex y Copilot con login de suscripción nunca (riesgo para la cuenta); tienen el MCP de headroom. Necesita el grupo «Ahorro de contexto» en la imagen.")));
  }

  /** «Navegador del host»: the run's agents drive a Chrome of this machine (its bond-app profile). */
  hostBrowserRow() {
    const t = theme();
    return v_flex().gap(2)
      .child(h_flex()
        .id("ticket-host-browser")
        .gap(7).items_center().px(2).py(3).cursor_pointer()
        .text_color(t.foreground).font_family(UI.fontSans).text_size(UI.text.small)
        .on_click((_e, cx) => {
          this.hostBrowser = !this.hostBrowser;
          this.hostBrowserTouched = true;
          cx.notify();
        })
        .child(div().w(13).h(13).rounded(3).border_1()
          .border_color(this.hostBrowser ? t.accent : t.border)
          .bg(this.hostBrowser ? t.accent : t.input)
          .child(div().text_size(10).text_center().text_color(t.chrome).child(this.hostBrowser ? "✓" : "")))
        .child("Navegador del host (Chrome de este equipo, con sus sesiones)"))
      .when(this.hostBrowser, (el) => el.child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim)
        .child("Los agentes navegan como tú en el perfil de bond-app (Ajustes → Navegador del host): inicia sesión ahí solo en lo que puedan usar.")));
  }

  /**
   * Issue #4 (P2): «Login de Azure»: the person's Azure session in the run. Ticked while there is a session;
   * with the risk said in the row; without a session (or expired) it cannot be ticked and says why.
   */
  azureLoginRow() {
    const t = theme();
    const az = this.azureSession;
    const usable = Boolean(az?.configured) && !az?.expired;
    const on = usable && this.azureLoginOn;
    const pick = azureChoices(az, this.azureTenantSel ?? null, this.azureSub ?? null);
    const why = !az ? "comprobando la sesión de Azure…"
      : !az.configured ? "sin sesión de Azure: inicia sesión en Ajustes → Azure"
      : az.expired ? "la sesión de Azure ha caducado: vuelve a iniciarla en Ajustes → Azure" : null;
    return v_flex().gap(2)
      .child(h_flex()
        .id("ticket-azure")
        .gap(7).items_center().px(2).py(3)
        .text_color(usable ? t.foreground : t.dim).font_family(UI.fontSans).text_size(UI.text.small)
        .when(usable, (el) => el.cursor_pointer().on_click((_e, cx) => { this.azureLoginOn = !this.azureLoginOn; this.azureTouched = true; cx.notify(); }))
        .child(div().w(13).h(13).rounded(3).border_1()
          .border_color(on ? t.accent : t.border)
          .bg(on ? t.accent : t.input)
          .child(div().text_size(10).text_center().text_color(t.chrome).child(on ? "✓" : "")))
        .child(`Login de Azure${usable && az.user ? ` (${az.user})` : ""}`))
      .when(Boolean(why), (el) => el.child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim).child(why)))
      .when(on, (el) => el
        .child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim)
          .child("Los agentes del run usan az con tu cuenta: tienen en Azure tus mismos permisos, producción incluida. La sesión va al run por stdin y se va con el contenedor."))
        // Tenant and subscription, among those the session sees (one session; decision 2026-11-27).
        .child(h_flex().id("azure-tenants").pl(22).gap(6).flex_wrap().items_center()
          .child(div().text_size(UI.text.tiny).text_color(t.muted).child("Tenant:"))
          .children(pick.tenants.length > 1
            ? pick.tenants.map((tn) => this.choice(`azure-tenant-${tn.id}`, tn.label, pick.tenant === tn.id,
              () => { this.azureTenantSel = tn.id; this.azureSub = null; }))
            : [div().text_size(UI.text.tiny).text_color(t.foreground).child(pick.tenants[0]?.label ?? "—")]))
        .child(h_flex().id("azure-subs").pl(22).gap(6).flex_wrap().items_center()
          .child(div().text_size(UI.text.tiny).text_color(t.muted).child("Suscripción:"))
          .children(pick.subs.length > 1
            ? pick.subs.map((sub) => this.choice(`azure-sub-${sub.id}`, sub.name, pick.subscription === sub.id, () => { this.azureSub = sub.id; }))
            : [div().text_size(UI.text.tiny).text_color(t.foreground).child(pick.subs[0]?.name ?? "—")])));
  }

  /** LOOP P1: the loop is for hub tickets only (v1, decision D7). */
  loopAvailable() {
    return this.createKind === "pr" ? Boolean(this.pickedPr?.is_hub || this.pickedPrHub) : this.mode === "hub" || this.mode === "list";
  }

  /** LOOP: shown, but off, on a ticket that is not a hub (v1, D7), saying why. */
  loopRowDisabled() {
    const t = theme();
    return v_flex().gap(2).opacity(0.6)
      .child(h_flex().id("ticket-loop-off").gap(7).items_center().px(2).py(3)
        .text_color(t.muted).font_family(UI.fontSans).text_size(UI.text.small)
        .child(div().w(13).h(13).rounded(3).border_1().border_color(t.border).bg(t.input))
        .child("Modo loop: gru supervisa al equipo y ejecuta el plan solo"))
      .child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim)
        .child(this.createKind === "pr"
          ? "Solo en tickets de hub: elige la PR de un hub (o de un repo que esté en un hub)."
          : "Solo en tickets de hub: en «Dónde», elige «Hub existente» o un repo con hub.toml."));
  }

  /** LOOP P1 (issue #2): «Modo loop» with its iterations, or «sin límite». */
  loopRow(error) {
    const t = theme();
    const box = (id, on, label, action) => h_flex().id(id).gap(7).items_center().px(2).py(3).cursor_pointer()
      .text_color(t.foreground).font_family(UI.fontSans).text_size(UI.text.small)
      .on_click((_e, cx) => { action(); cx.notify(); })
      .child(div().w(13).h(13).rounded(3).border_1().border_color(on ? t.accent : t.border).bg(on ? t.accent : t.input)
        .child(div().text_size(10).text_center().text_color(t.chrome).child(on ? "✓" : "")))
      .child(label);
    return v_flex().gap(2)
      .child(box("ticket-loop", this.loop, "Modo loop: gru supervisa al equipo y ejecuta el plan solo", () => { this.loop = !this.loop; this.loopTouched = true; }))
      .when(this.loop, (el) => el
        .child(h_flex().pl(22).gap(10).items_center()
          .child(div().text_size(UI.text.tiny).text_color(t.dim).font_family(UI.fontSans).child("Iteraciones"))
          .when(!this.loopUnlimited, (row) => row.child(div().w(70).child(Input.new(this.fields.loopMax).h(26).px(8).rounded(UI.radius).border_1()
            .border_color(error ? t.blocked : t.input).bg(t.background).text_size(12))))
          .child(box("ticket-loop-unlimited", this.loopUnlimited, "sin límite", () => { this.loopUnlimited = !this.loopUnlimited; })))
        .child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(error ? t.blocked : t.dim)
          .child(error || (this.loopUnlimited
            ? "Sin límite de iteraciones: lo paran el plan terminado, el timeout del ticket o un atasco."
            : "Cada iteración es una vuelta de revisión de gru. El bucle arranca con «Iniciar loop» en el run, con el plan listo."))));
  }

  /** P4: asks the orchestrator whether the repo carries a devcontainer; pre-ticks Docker. */
  checkDevcontainer(cx) {
    if (this.mode === "list") return;
    // GitHub (owner/repo) or Azure Repos (the URL: the API resolves it): both can be a hub.
    const base = String(this.fields.base?.value?.() ?? "").trim();
    const check = repoCheckQuery(this.repoSel?.url ?? String(this.fields.repo.value() ?? "").trim(), base);
    if (!check) return;
    const key = check.key;
    if (key === this.devcontainerChecked) return;
    this.devcontainerChecked = key;
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/repos/devcontainer?${check.query}`);
        if (key !== this.devcontainerChecked) return;
        this.devcontainerRepo = res?.devcontainer ? check.label : null;
        this.hubDetected = res?.hub ? (this.repoSel?.url ?? String(this.fields.repo.value() ?? "").trim()) : null;
        this.applyHubMode();
        cx.notify();
      } catch {}
    });
  }

  /**
   * The options by ticket kind (decision 2026-11-27): hub → Login de Azure (with a usable
   * session), Docker, Navegador del host and Modo loop on; repo → all off (Bondificar stays
   * on in both). Only what the person has not touched, and only when the kind changes.
   */
  applyKindDefaults() {
    const hub = this.loopAvailable();
    const usableAzure = Boolean(this.azureSession?.configured) && !this.azureSession?.expired;
    const key = `${hub}:${usableAzure}`;
    if (this.kindDefaultsFor === key) return;
    this.kindDefaultsFor = key;
    const d = kindDefaults(hub, usableAzure);
    if (!this.dockerTouched) this.docker = d.docker;
    if (!this.hostBrowserTouched) this.hostBrowser = d.host_browser;
    if (!this.azureTouched) this.azureLoginOn = d.azure_login;
    if (!this.loopTouched) this.loop = d.loop;
    if (!this.compressTouched) this.compressContext = d.compress_context;
  }

  /** Hub detectado (y no tratado como repo): modo hub con ese repo; si no, un repo. */
  applyHubMode() {
    if (this.mode === "list") return;
    const url = this.repoSel?.url ?? String(this.fields.repo.value() ?? "").trim();
    const hub = Boolean(this.hubDetected) && this.hubDetected === url && !this.hubAsRepo;
    this.mode = hub ? "hub" : "repo";
    this.fields.hub.set_value(hub ? url : "");
  }

  pickIssue(it, cx) {
    this.pickedIssue = it;
    this.issuePanel = null;
    this.fields.issue.set_value(it.url ?? "");
    const title = it.title || it.summary || "";
    if (title) this.fields.title.set_value(title); // D4: automático y editable
    const desc = it.description || it.body || "";
    if (it.key) {
      this.pickedIssue.body = title + (desc ? `\n\n${desc}` : "");
    }
    // Qué: the story box gets the issue's text (editable); the list folds to this issue.
    this.story.set_value(String(this.pickedIssue.body ?? desc ?? ""));
    this.choosing = false;
    // Dónde: a GitHub issue only preloads its repo, and only when none is chosen yet.
    if (it.owner && it.repo && !this.repoSel) {
      this.selectRepo({ url: `https://github.com/${it.owner}/${it.repo}`, label: `${it.owner}/${it.repo}`, host: "github" });
      if (cx) this.checkDevcontainer(cx);
    }
    this.errors = {};
  }

  // ---- Alta en tres bloques: Dónde (repos) ---------------------------------------------

  /** Asks the orchestrator for repos (favorites, recent, Azure, GitHub) for the query. */
  suggestRepos(cx, q) {
    this.repoSuggestFor = q;
    this.repoSuggestLoading = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/repos/suggest?q=${encodeURIComponent(q)}`);
        if (this.repoSuggestFor !== q) return;
        this.repoSuggest = Array.isArray(res?.repos) ? res.repos : [];
        this.repoSuggestErrors = res?.errors ?? {};
      } catch (e) {
        this.repoSuggestErrors = { api: String(e?.message ?? e) };
      }
      this.repoSuggestLoading = false;
      cx.notify();
    });
  }

  /** On typing: the shown list filters at once; the search (GitHub) waits a little. */
  suggestReposSoon(cx) {
    const asked = String(this.repoQuery.value() ?? "").trim();
    cx.notify();
    if (asked === this.repoSuggestFor) return;
    cx.spawn(async (cx) => {
      await cx.sleep(350);
      if (String(this.repoQuery.value() ?? "").trim() !== asked) return;
      this.suggestRepos(cx, asked);
    });
  }

  selectRepo(r) {
    if (this.mode === "list") {
      if (r.host !== "github") {
        this.errors = { ...this.errors, repos: "Un hub solo admite repos de GitHub" };
        return;
      }
      if (!this.listRepos.some((x) => x.url === r.url)) this.listRepos = [...this.listRepos, { url: r.url, label: r.label }];
      return;
    }
    this.repoSel = r;
    this.repoChoosing = false;
    // Otro repo: su detección empieza de cero (checkDevcontainer la repite).
    this.hubDetected = null;
    this.hubAsRepo = false;
    this.devcontainerChecked = null;
    this.devcontainerRepo = null;
    this.applyHubMode();
    this.fields.repo.set_value(r.url);
    if (r.base) this.fields.base.set_value(r.base);
    this.errors = { ...this.errors, repo: undefined };
  }

  /** ★: adds or removes the repo from the favorites (Ajustes keeps the list too). */
  toggleFavorite(cx, r) {
    const current = (this.repoSuggest ?? []).filter((x) => x.favorite).map((x) => x.url);
    const next = r.favorite ? current.filter((u) => u !== r.url) : [...current, r.url];
    cx.spawn(async (cx) => {
      try {
        await api("/repos/favorites", { method: "PUT", body: { favorites: next } });
        this.suggestRepos(cx, String(this.repoQuery.value() ?? "").trim());
      } catch (e) {
        this.error = String(e?.message ?? e);
        cx.notify();
      }
    });
  }

  useIssueUrl() {
    const url = String(this.fields.issue.value() ?? "").trim();
    if (!url) {
      this.errors = { ...this.errors, issue: "Pega antes la URL de la issue" };
      return;
    }
    this.pickedIssue = { url, title: "", manual: true };
    this.issuePanel = null;
    this.errors = {};
  }

  clearIssue() {
    this.pickedIssue = null;
    this.fields.issue.set_value("");
  }

  // Repos con issues tuyas abiertas (pool asignado), ready primero; base del paso 1.
  issueRepoGroups() {
    const map = new Map();
    for (const it of this.assignedPool ?? []) {
      const key = `${it.owner}/${it.repo}`;
      const g = map.get(key) ?? { key, n: 0, ready: 0 };
      g.n += 1;
      if (it.ready) g.ready += 1;
      map.set(key, g);
    }
    return [...map.values()].sort((a, b) => b.ready - a.ready || b.n - a.n || a.key.localeCompare(b.key));
  }

  // Los de tus issues asignadas primero; debajo, los golpes de la búsqueda en GitHub.
  issueRepoChoices() {
    const local = this.issueRepoGroups();
    const seen = new Set(local.map((g) => g.key));
    const remote = (this.repoResults ?? [])
      .filter((r) => r.key.includes("/") && !seen.has(r.key))
      .map((r) => ({ key: r.key, n: 0, ready: 0, remote: true }));
    return [...local, ...remote];
  }

  repoRow(g) {
    const t = theme();
    return h_flex().id(`iss-repo-${g.key.replace("/", "-")}`).h(26).px(8).gap(6).items_center()
      .rounded(UI.radius).text_size(12).font_family("JetBrains Mono").cursor_pointer()
      .text_color(t.foreground).hover((s) => s.bg(t.hover))
      .on_click((_e, cx) => this.pickRepo(g.key, cx))
      .child(div().flex_1().truncate().child(g.key))
      .when(Boolean(g.remote), (el) => el.child(div().text_size(UI.text.tiny).text_color(t.dim).child("GitHub")))
      .when(!g.remote && g.ready > 0, (el) => el.child(div().text_size(UI.text.tiny).text_color(t.accent).child(`ready ${g.ready}`)))
      .when(!g.remote, (el) => el.child(div().text_size(UI.text.tiny).text_color(t.dim).child(`${g.n} ${g.n === 1 ? "issue" : "issues"}`)));
  }

  issueRow(it) {
    const t = theme();
    const id = it.key ? `iss-row-${it.key}` : `iss-row-${it.owner}-${it.repo}-${it.number}`;
    const label = it.key ?? `#${it.number}`;
    return h_flex().id(id).h(26).px(8).gap(6).items_center()
      .rounded(UI.radius).text_size(12).font_family("JetBrains Mono").cursor_pointer()
      .text_color(t.foreground).hover((s) => s.bg(t.hover))
      .on_click((_e, cx) => { this.pickIssue(it, cx); cx.notify(); })
      .child(div().w(12).text_center().text_color(it.ready ? t.accent : t.dim).child(it.ready ? "✓" : (it.key ? "●" : "#")))
      .child(div().w(it.key ? 75 : 46).text_color(t.dim).child(label))
      .child(div().flex_1().truncate().child(String(it.title ?? it.summary ?? "")))
      .when(Boolean(it.ready), (el) => el.child(div().text_size(UI.text.tiny).text_color(t.accent).child("ready")));
  }

  renderModelSelector(models) {
    const defaultLabel = this.setup?.default_model
      ? `(por defecto — ${this.setup.default_model})`
      : "(por defecto)";
    const isDefault = !this.selectedModel;
    return h_flex().id("model-selector").gap(6).flex_wrap()
      .child(this.choice("model-choice-default", defaultLabel, isDefault, () => {
        this.selectedModel = null;
      }))
      .children(models.map((m) => {
        const on = this.selectedModel === m;
        return this.choice(`model-choice-${slug(m)}`, m, on, () => {
          this.selectedModel = m;
        });
      }));
  }

  // ---- Alta en tres bloques (Qué · Dónde · Quién; decisión 2026-11-24) -----------------

  createBlock(n, title, hint, children, error) {
    const t = theme();
    return v_flex().id(`create-block-${n}`).gap(8).px(14).py(11).rounded(UI.radiusLg).border_1()
      .border_color(error ? t.blocked : t.border).bg(t.background)
      .child(h_flex().gap(10).items_center()
        .child(div().w(22).h(22).rounded(11).bg(t.accent).flex().items_center().justify_center()
          .text_size(11).font_semibold().text_color(t.accent_foreground ?? t.background).child(String(n)))
        .child(div().text_size(UI.text.title + 1).font_family(UI.fontSans).font_semibold().child(title))
        .child(div().flex_1())
        .when(Boolean(hint), (el) => el.child(div().text_size(UI.text.small).font_family(UI.fontSans).text_color(t.dim).child(hint))))
      .children(children)
      .when(Boolean(error), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(error)));
  }

  /** P3: search open PRs in GitHub and Azure DevOps. */
  searchPrs(cx, q, repo = "") {
    const host = this.prHost === "todas" ? "" : this.prHost;
    const mine = this.prMine === "todas" ? "" : this.prMine;
    const key = `${repo}\0${q}\0${host}\0${mine}`;
    this.prSearchFor = key;
    this.prSearching = true;
    this.prResolveError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await searchPullRequests(api, { q, repo, host, mine });
        if (this.prSearchFor !== key) return;
        this.prResults = Array.isArray(res?.items) ? res.items : [];
        this.prSearchErrors = res?.errors ?? {};
      } catch (e) {
        if (this.prSearchFor !== key) return;
        this.prSearchErrors = { api: String(e?.message ?? e) };
      }
      this.prSearching = false;
      cx.notify();
    });
  }

  /** P3: debounced PR search on typing; pasted URLs wait for «Usar URL» or Enter. */
  searchPrsSoon(cx) {
    const raw = String(this.prQuery.value() ?? "").trim();
    cx.notify();
    if (/^https?:\/\//.test(raw)) return;
    const { q, repo } = parsePrSearchInput(raw);
    const key = `${repo}\0${q}\0${this.prHost === "todas" ? "" : this.prHost}\0${this.prMine === "todas" ? "" : this.prMine}`;
    if (key === this.prSearchFor) return;
    cx.spawn(async (cx) => {
      await cx.sleep(350);
      const now = String(this.prQuery.value() ?? "").trim();
      if (now !== raw || /^https?:\/\//.test(now)) return;
      this.searchPrs(cx, q, repo);
    });
  }

  /** P3/P5: resolve a PR or branch URL, validate it (no forks/closed) and fill Qué/Dónde. */
  resolvePr(url, cx) {
    const target = String(url ?? "").trim();
    if (!target) return;
    this.prResolving = true;
    this.prResolvingUrl = target;
    this.prResolveError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const info = await resolvePullRequest(api, target);
        if (info?.is_fork || (info?.state && info.state !== "open")) {
          const reason = info.is_fork
            ? "fork, solo lectura"
            : info.state === "merged" ? "mergeada" : "cerrada";
          this.prDisabled = { ...this.prDisabled, [target]: reason, ...(info.url ? { [info.url]: reason } : {}) };
          this.prResolveError = formatSourceError(info.is_fork ? "source_fork" : "source_closed");
        } else {
          this.pickedPr = info;
          this.pickedPrHub = info.is_hub
            ? (info.hub?.url ?? info.repo_url ?? "")
            : (Array.isArray(info.hubs) && info.hubs.length > 0 ? (info.hub?.url ?? info.hubs[0].url) : "");
          this.prChoosing = false;
          this.prResolveError = null;
          this.fields.title.set_value(info.title || info.head || "");
          this.story.set_value(String(info.body ?? ""));
          this.errors = {};
        }
      } catch (e) {
        this.prResolveError = formatSourceError(e);
      }
      this.prResolving = false;
      this.prResolvingUrl = null;
      cx.notify();
    });
  }

  /** P5: pick one of the hubs proposed for a repo PR (or none for single-repo). */
  selectPrHub(hubUrl, cx) {
    const pr = this.pickedPr;
    if (!pr || pr.is_hub) return;
    this.pickedPrHub = hubUrl || "";
    if (!hubUrl || pr.hub?.url === hubUrl) {
      cx.notify();
      return;
    }
    this.prHubLoading = true;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const updated = await resolvePullRequest(api, pr.url, hubUrl);
        if (this.pickedPr?.url === pr.url && this.pickedPrHub === hubUrl && updated?.hub) {
          this.pickedPr = { ...this.pickedPr, hub: updated.hub };
        }
      } catch {}
      this.prHubLoading = false;
      cx.notify();
    });
  }

  createPrRow(pr, picked = false) {
    const t = theme();
    const disabledReason = this.prDisabled?.[pr.url]
      || (pr.is_fork ? "fork, solo lectura" : pr.state && pr.state !== "open" ? (pr.state === "merged" ? "mergeada" : "cerrada") : null);
    const disabled = Boolean(disabledReason);
    const resolvingThis = this.prResolving && this.prResolvingUrl === pr.url;
    const label = pr.number ? `#${pr.number}` : (pr.head ? "rama" : "PR");
    let row = h_flex().id(`pr-row-${slug(pr.url || `${pr.repo_label}-${pr.number}`)}`)
      .h(30).px(8).gap(8).items_center().rounded(UI.radius).min_w(0)
      .bg(picked ? t.selected : t.background).border_1().border_color(picked ? t.accent : t.background);
    if (!disabled && !picked) {
      row = row.cursor_pointer().hover((s) => s.bg(t.hover)).on_click((_e, cx) => this.resolvePr(pr.url, cx));
    }
    return row
      .child(this.hostBadge(pr.host))
      .child(div().w(48).flex_none().text_size(12).font_semibold().text_color(disabled ? t.dim : t.accent).child(label))
      .child(div().flex_1().min_w(0).truncate().text_size(12.5).font_family(UI.fontSans)
        .text_color(disabled ? t.dim : t.foreground).child(String(pr.title || pr.head || pr.url || "")))
      .when(Boolean(pr.repo_label), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child(String(pr.repo_label))))
      .when(Boolean(pr.is_hub), (el) => el.child(div().flex_none().px(6).h(18).rounded(4).flex().items_center().border_1().border_color(t.accent)
        .text_size(10).text_color(t.accent).child("hub")))
      .when(Boolean(pr.draft) && !disabled, (el) => el.child(div().flex_none().px(6).h(18).rounded(4).flex().items_center().border_1().border_color(t.border)
        .text_size(10).text_color(t.muted).child("borrador")))
      .when(resolvingThis, (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child("resolviendo…")))
      .when(disabled, (el) => el.child(div().flex_none().px(6).h(18).rounded(4).flex().items_center().border_1().border_color(t.blocked)
        .text_size(10).text_color(t.blocked).child(disabledReason)));
  }

  hostBadge(host) {
    const t = theme();
    const azure = host === "azure";
    return div().flex_none().px(6).h(18).rounded(4).flex().items_center()
      .bg(azure ? "#0078d422" : "#8b5cf622").text_size(10).font_semibold()
      .text_color(markColor(t, azure ? "azure" : "github")).child(azure ? "Azure" : "GitHub");
  }

  /** One issue of the «Qué» list (GitHub #n or Jira KEY), clickable. */
  createIssueRow(it, picked = false) {
    const t = theme();
    const label = it.key ?? (it.number ? `#${it.number}` : "URL");
    const where = it.key ? (it.project ?? "") : (it.owner && it.repo ? `${it.owner}/${it.repo}` : "");
    return h_flex().id(it.key ? `iss-row-${it.key}` : `iss-row-${it.owner}-${it.repo}-${it.number}`)
      .h(30).px(8).gap(10).items_center().rounded(UI.radius).cursor_pointer().min_w(0)
      .bg(picked ? t.selected : t.background).border_1().border_color(picked ? t.accent : t.background)
      .hover((s) => s.bg(t.hover)).on_click((_e, cx) => { this.pickIssue(it, cx); cx.notify(); })
      .child(div().w(it.key ? 72 : 50).flex_none().text_size(12).font_semibold().text_color(t.accent).child(label))
      .child(div().flex_1().min_w(0).truncate().text_size(12.5).font_family(UI.fontSans).child(String(it.title ?? it.summary ?? it.url ?? "")))
      .when(Boolean(where), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child(where)))
      .when(Boolean(it.status), (el) => el.child(div().flex_none().px(6).h(18).rounded(4).flex().items_center().border_1().border_color(t.border)
        .text_size(10).text_color(t.muted).child(String(it.status))))
      .when(Boolean(it.ready), (el) => el.child(div().flex_none().text_size(UI.text.tiny).text_color(t.accent).child("ready")));
  }

  /** One repo of the «Dónde» list: ★ toggles the favorite, the row picks it. */
  createRepoRow(r, picked = false) {
    const t = theme();
    return h_flex().id(`repo-row-${slug(r.url)}`).h(30).px(8).gap(10).items_center().rounded(UI.radius).cursor_pointer().min_w(0)
      .bg(picked ? t.selected : t.background).border_1().border_color(picked ? t.accent : t.background)
      .hover((s) => s.bg(t.hover)).on_click((_e, cx) => { this.selectRepo(r); this.checkDevcontainer(cx); cx.notify(); })
      .child(div().id(`repo-fav-${slug(r.url)}`).w(16).flex_none().text_size(13).cursor_pointer()
        .text_color(r.favorite ? markColor(t, "star") : t.dim).tooltip(r.favorite ? "Quitar de favoritos" : "Añadir a favoritos")
        .on_click((_e, cx) => { cx.stop_propagation(); this.toggleFavorite(cx, r); })
        .child(r.favorite ? "★" : r.recent ? "↺" : "☆"))
      .child(this.hostBadge(r.host))
      .child(div().flex_1().min_w(0).truncate().text_size(12.5).child(String(r.label ?? r.url)))
      .when(Boolean(r.base), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child(r.base)));
  }

  createWhat() {
    const t = theme();
    const e = this.errors ?? {};
    if (this.createKind === "pr") {
      const rows = [];
      if (this.pickedPr && !this.prChoosing) {
        rows.push(h_flex().gap(8).items_center()
          .child(div().flex_1().min_w(0).child(this.createPrRow(this.pickedPr, true)))
          .child(this.button("pr-change", "Cambiar", "plain", () => { this.prChoosing = true; })));
      } else {
        const q = String(this.prQuery.value() ?? "").trim();
        const looksUrl = /^https?:\/\//.test(q);
        const list = this.prResults ?? [];
        const loading = this.prSearching || this.prResolving;
        const errList = Object.entries(this.prSearchErrors ?? {}).map(([k, v]) => ({
          host: k,
          text: `${k === "azure" ? "Azure" : k === "github" ? "GitHub" : "API"}: ${formatSourceError(v)}`,
          notConfigured: String(v).endsWith("_not_configured"),
        }));
        rows.push(h_flex().gap(6).items_center()
          .child(div().flex_1().child(Input.new(this.prQuery).h(28).px(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
          .when(looksUrl, (el) => el.child(this.button("pr-use-url", this.prResolving ? "Resolviendo…" : "Usar URL", "plain", (cx) => this.resolvePr(q, cx)))));
        // Filtros: dónde (GitHub / Azure) y de quién (asignadas a mí / mías). Cambiarlos repite la búsqueda.
        const refilter = (cx) => {
          if (looksUrl) return;
          const { q: words, repo } = parsePrSearchInput(q);
          this.searchPrs(cx, words, repo);
        };
        const hostChip = (id, label) => this.choice(`prh-${id}`, label, this.prHost === id, (cx) => { if (this.prHost === id) return; this.prHost = id; refilter(cx); });
        const mineChip = (id, label) => this.choice(`prm-${id}`, label, this.prMine === id, (cx) => { if (this.prMine === id) return; this.prMine = id; refilter(cx); });
        rows.push(h_flex().gap(12).items_center().flex_wrap()
          .child(h_flex().gap(4).child(hostChip("todas", "Todas")).child(hostChip("github", "GitHub")).child(hostChip("azure", "Azure")))
          .child(div().w(1).h(16).bg(t.border))
          .child(h_flex().gap(4).child(mineChip("todas", "Todas")).child(mineChip("assigned", "Asignadas a mí")).child(mineChip("author", "Mías"))));
        rows.push(v_flex().id("pr-list").max_h(150).overflow_y_scrollbar().gap(1)
          .when(loading, (el) => el.child(div().px(6).py(3).text_size(UI.text.small).text_color(t.dim).child(this.prResolving ? "Resolviendo URL…" : "Buscando PRs…")))
          .when(Boolean(this.prResolveError), (el) => el.child(div().px(6).py(3).text_size(UI.text.small).text_color(t.blocked).child(this.prResolveError)))
          .children(errList.map((err) => h_flex().gap(8).items_center().px(6).py(2)
            .child(div().flex_1().text_size(UI.text.small).text_color(t.blocked).child(err.text))
            .when(err.notConfigured && (err.host === "github" || err.host === "azure"), (el) =>
              el.child(this.button(`pr-open-settings-${err.host}`, "Abrir Ajustes", "plain", () => openOverlay(settingsOverlay({ section: err.host })))))))
          .when(!loading && !this.prResolveError && errList.length === 0 && list.length === 0, (el) => el.child(div().px(6).py(3).text_size(UI.text.small).text_color(t.dim)
            .child("No hay PRs abiertas que coincidan: busca por texto, owner/repo o pega la URL de una PR o rama")))
          .children(list.slice(0, 40).map((pr) => this.createPrRow(pr))));
      }
      rows.push(h_flex().gap(10).items_start()
        .child(v_flex().flex_1().gap(3).child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child("Título"))
          .child(Input.new(this.fields.title).h(30).px(9).rounded(UI.radius).border_1().border_color(e.title ? t.blocked : t.input).bg(t.background).text_size(12.5))
          .when(Boolean(e.title), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(e.title)))));
      const storyHint = this.pickedPr
        ? (this.pickedPr.kind === "pr" && this.pickedPr.number ? `desde PR #${this.pickedPr.number}` : `desde rama ${this.pickedPr.head}`)
        : "elige una PR o rama";
      rows.push(v_flex().gap(3)
        .child(h_flex().items_center()
          .child(div().flex_1().text_size(UI.text.small).font_medium().text_color(t.muted).child("Historia (lo que lee el agente; editable)"))
          .child(div().text_size(UI.text.small).text_color(t.dim).child(storyHint)))
        .child(Textarea.new(this.story).h(80).p(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)));
      return this.createBlock(1, "Qué", "de qué PR o rama parte el ticket", rows, e.source_pr_url);
    }

    const lq = (s) => String(s ?? "").trim().toLowerCase().split(/\s+/).filter(Boolean);
    const has = (text, words) => words.every((w) => String(text).toLowerCase().includes(w));
    const src = (id, label) => this.choice(`src-${id}`, label, this.source === id, () => {
      if (this.source === id) return;
      this.source = id;
      this.issueProvider = id === "jira" ? "jira" : "github";
      resetIssueProviderState(this);
      this.choosing = true;
      this.pickedIssue = null;
      this.fields.issue.set_value("");
    });
    const rows = [h_flex().gap(6).child(src("github", "GitHub")).child(src("jira", "Jira")).child(src("manual", "Escribirla yo"))];
    if (this.source !== "manual") {
      if (this.pickedIssue && !this.choosing) {
        rows.push(h_flex().gap(8).items_center()
          .child(div().flex_1().min_w(0).child(this.createIssueRow(this.pickedIssue, true)))
          .child(this.button("iss-change", "Cambiar", "plain", () => { this.choosing = true; })));
      } else {
        const jira = this.source === "jira";
        const q = String((jira ? this.jiraQuery : this.issueQuery).value() ?? "").trim();
        const words = lq(q);
        const repoKey = !jira && /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(q) ? q : null;
        const looksUrl = /^https:\/\//.test(q);
        let list = jira ? (this.jiraResults ?? this.assignedPool ?? []) : (this.issuePanel === "issues" ? (this.issues ?? []) : (this.assignedPool ?? []));
        if (!(jira && this.jiraResults) && !repoKey && !looksUrl) list = list.filter((it) => has(`${it.key ?? `#${it.number}`} ${it.title ?? it.summary ?? ""} ${it.owner ?? ""}/${it.repo ?? ""}`, words));
        const loading = this.poolLoading || this.jiraSearching || this.issuesLoading;
        rows.push(h_flex().gap(6).items_center()
          .child(div().flex_1().child(Input.new(jira ? this.jiraQuery : this.issueQuery).h(28).px(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
          .when(jira, (el) => el
            .child(this.choice("iss-jira-mine", this.jiraMine ? "✓ Asignadas a mí" : "Asignadas a mí", this.jiraMine, (cx) => this.toggleJiraMine(cx)))
            .child(this.button("iss-jira-go", this.jiraSearching ? "Buscando…" : "Buscar", "plain", (cx) => this.searchJiraOn(cx))))
          .when(Boolean(repoKey), (el) => el.child(this.button("iss-repo-go", `Issues de ${repoKey}`, "plain", (cx) => this.pickRepo(repoKey, cx))))
          .when(looksUrl, (el) => el.child(this.button("iss-use-url", "Usar URL", "plain", () => { this.fields.issue.set_value(q); this.useIssueUrl(); this.choosing = false; }))));
        rows.push(v_flex().id("iss-list").max_h(150).overflow_y_scrollbar().gap(1)
          .when(loading, (el) => el.child(div().px(6).py(3).text_size(UI.text.small).text_color(t.dim).child(jira ? "Buscando en Jira…" : "Buscando en GitHub…")))
          .when(Boolean(this.reposError || this.issuesError), (el) => el.child(h_flex().gap(8).items_center()
            .child(div().flex_1().text_size(UI.text.small).text_color(t.blocked).child(String(this.reposError || this.issuesError)))
            .child(this.button("iss-open-settings", "Abrir Ajustes", "plain", () => openOverlay(settingsOverlay({ section: jira ? "jira" : "github" }))))))
          .when(!loading && !this.reposError && list.length === 0, (el) => el.child(div().px(6).py(3).text_size(UI.text.small).text_color(t.dim)
            .child(jira ? (this.jiraMine ? "Sin issues asignadas a ti: busca por texto o clave (VEL-123), o quita «Asignadas a mí»" : "Sin issues: busca por texto o clave (VEL-123)") : "Sin issues asignadas: escribe owner/repo o pega la URL de una issue")))
          .children(list.slice(0, 40).map((it) => this.createIssueRow(it))));
      }
    }
    rows.push(h_flex().gap(10).items_start()
      .child(v_flex().flex_1().gap(3).child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child("Título"))
        .child(Input.new(this.fields.title).h(30).px(9).rounded(UI.radius).border_1().border_color(e.title ? t.blocked : t.input).bg(t.background).text_size(12.5))
        .when(Boolean(e.title), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(e.title)))));
    rows.push(v_flex().gap(3)
      .child(h_flex().items_center()
        .child(div().flex_1().text_size(UI.text.small).font_medium().text_color(t.muted).child("Historia (lo que lee el agente; editable)"))
        .child(div().text_size(UI.text.small).text_color(t.dim).child(this.pickedIssue ? `desde ${this.pickedIssue.key ?? (this.pickedIssue.number ? `#${this.pickedIssue.number}` : "la issue")}` : "escrita a mano")))
      .child(Textarea.new(this.story).h(80).p(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)));
    return this.createBlock(1, "Qué", "de dónde sale la historia", rows, e.issue);
  }

  createWhere() {
    const t = theme();
    const e = this.errors ?? {};
    if (this.createKind === "pr") {
      const pr = this.pickedPr;
      if (!pr) {
        return this.createBlock(2, "Dónde", "repo, rama y base fijados por la PR", [
          div().text_size(UI.text.small).text_color(t.dim).child("Elige primero una PR o pega su URL arriba: el repo, la rama y la base salen de ella."),
        ], null);
      }
      const hubs = Array.isArray(pr.hubs) ? pr.hubs : [];
      const activeHub = pr.is_hub || Boolean(this.pickedPrHub);
      const hubInfo = activeHub && pr.hub && (!this.pickedPrHub || pr.hub.url === this.pickedPrHub || pr.is_hub) ? pr.hub : null;
      const rows = [
        h_flex().id("pr-where-repo").h(30).px(8).gap(8).items_center().rounded(UI.radius).bg(t.selected).border_1().border_color(t.accent).min_w(0)
          .child(this.hostBadge(pr.host))
          .child(div().flex_1().min_w(0).truncate().text_size(12.5).child(String(pr.repo_label || pr.repo_url || "")))
          .when(Boolean(pr.is_hub), (el) => el.child(div().id("pr-where-hub").flex_none().px(6).h(18).rounded(4).flex().items_center()
            .border_1().border_color(t.accent).text_size(10).font_semibold().text_color(t.accent).child("hub"))),
        h_flex().id("pr-where-branch").gap(8).items_center().px(2)
          .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child("Rama fija:"))
          .child(div().flex_1().min_w(0).truncate().text_size(12).text_color(t.foreground).child(`${pr.head} → ${pr.base}`)),
      ];
      if (!pr.is_hub && hubs.length > 0) {
        rows.push(v_flex().id("pr-hub-selector").gap(4).pt(2)
          .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child("Hub"))
          .child(h_flex().gap(6).flex_wrap()
            .children(hubs.map((h) => this.choice(`pr-hub-${slug(h.url)}`, h.name || h.url, this.pickedPrHub === h.url, (cx) => this.selectPrHub(h.url, cx))))
            .child(this.choice("pr-hub-none", "Ninguno (solo este repo)", !this.pickedPrHub, (cx) => this.selectPrHub("", cx)))));
      }
      if (this.prHubLoading) {
        rows.push(div().px(2).text_size(UI.text.small).text_color(t.dim).child("Consultando repos del hub…"));
      } else if (hubInfo && Array.isArray(hubInfo.repos) && hubInfo.repos.length > 0) {
        rows.push(v_flex().id("pr-hub-repos").gap(3).px(8).py(6).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border)
          .child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child(`Repos del hub (${hubInfo.repos.length})`))
          .children(hubInfo.repos.map((r) => {
            const prNum = r.pr_url ? /\/(?:pull|pullrequest)\/([0-9]+)/.exec(r.pr_url)?.[1] : null;
            const statusText = r.pr_url
              ? `${prNum ? `PR #${prNum}` : "PR abierta"} · rama ${pr.head}`
              : r.branch_exists
                ? `rama ${pr.head}`
                : `sin rama: base ${r.base}`;
            const statusColor = r.pr_url ? t.accent : r.branch_exists ? t.foreground : t.dim;
            return h_flex().id(`pr-hub-repo-${slug(r.name)}`).gap(8).items_center().min_w(0)
              .child(div().flex_1().min_w(0).truncate().text_size(12).text_color(t.foreground).child(r.name))
              .child(div().flex_none().text_size(UI.text.small).text_color(statusColor).child(statusText));
          })));
      }
      return this.createBlock(2, "Dónde", "repo, rama y base fijados por la PR", rows, null);
    }
    // Un repo o un hub: se elige igual; si trae hub.toml, el alta lo detecta y pasa a modo hub.
    const rows = [];
    {
      if (this.mode === "list" && this.listRepos.length) {
        rows.push(h_flex().gap(6).flex_wrap().children(this.listRepos.map((r) => h_flex().id(`list-chip-${slug(r.url)}`).h(24).pl(8).pr(4).gap(6).items_center()
          .rounded(UI.radius).bg(t.selected).border_1().border_color(t.accent).text_size(12)
          .child(r.label)
          .child(div().id(`list-chip-x-${slug(r.url)}`).px(3).cursor_pointer().text_color(t.dim).on_click((_e, cx) => { this.listRepos = this.listRepos.filter((x) => x.url !== r.url); cx.notify(); }).child("✕")))));
      }
      if (this.mode !== "list" && this.repoSel && !this.repoChoosing) {
        const fav = (this.repoSuggest ?? []).find((x) => x.url === this.repoSel.url);
        rows.push(h_flex().gap(8).items_center()
          .child(div().flex_1().min_w(0).child(this.createRepoRow({ ...this.repoSel, favorite: Boolean(fav?.favorite), recent: Boolean(fav?.recent) }, true)))
          .child(this.button("repo-change", "Cambiar", "plain", () => { this.repoChoosing = true; })));
        if (this.hubDetected && this.hubDetected === this.repoSel.url) {
          const asHub = this.mode === "hub";
          rows.push(h_flex().id("repo-hub-detected").gap(10).items_center().px(10).py(7).rounded(UI.radius)
            .bg(asHub ? t.selected : t.raised).border_1().border_color(asHub ? t.accent : t.border)
            .child(v_flex().flex_1().min_w(0).gap(2)
              .child(div().text_size(12).font_semibold().text_color(asHub ? t.accent : t.foreground).child(asHub ? "⬡ Tipo hub detectado" : "⬡ Hub detectado, tratado como repo normal"))
              .child(div().text_size(UI.text.small).text_color(t.dim).child(asHub
                ? "Trae hub.toml: el ticket trabaja en los repos del hub, un agente por repo (motor en «Opciones»)."
                : "Trae hub.toml, pero el ticket trabaja solo en este repo.")))
            .child(this.choice("repo-hub-toggle", asHub ? "Tratarlo como repo normal" : "Usarlo como hub", false, () => {
              this.hubAsRepo = asHub;
              this.applyHubMode();
            })));
        }
      } else {
        const q = String(this.repoQuery.value() ?? "").trim();
        const words = q.toLowerCase().split(/\s+/).filter(Boolean);
        const filters = [["todos", "Todos"], ["recientes", "★ Recientes"], ["github", "GitHub"], ["azure", "Azure"]];
        let list = (this.repoSuggest ?? []).filter((r) => this.repoFilter === "todos"
          || (this.repoFilter === "recientes" ? r.favorite || r.recent : r.host === this.repoFilter));
        if (!/^https:\/\//.test(q)) list = list.filter((r) => words.every((w) => `${r.label} ${r.url}`.toLowerCase().includes(w)));
        if (this.mode === "list") list = list.filter((r) => r.host === "github");
        const pasted = /^https:\/\/(github\.com|dev\.azure\.com|[A-Za-z0-9_.-]+\.visualstudio\.com)\//.test(q) && !list.some((r) => r.url === q);
        rows.push(h_flex().gap(6).items_center()
          .child(div().flex_1().child(Input.new(this.repoQuery).h(28).px(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
          .child(h_flex().gap(4).children(filters.map(([id, label]) => this.choice(`rf-${id}`, label, this.repoFilter === id, () => { this.repoFilter = id; })))));
        const errs = Object.entries(this.repoSuggestErrors ?? {}).map(([k, v]) => `${k === "azure" ? "Azure" : k === "github" ? "GitHub" : "API"}: ${v}`);
        rows.push(v_flex().id("repo-list").max_h(160).overflow_y_scrollbar().gap(1)
          .when(pasted, (el) => el.child(this.createRepoRow({ url: q, label: q, host: /github\.com/.test(q) ? "github" : "azure" })))
          .when(this.repoSuggestLoading && !(this.repoSuggest ?? []).length, (el) => el.child(div().px(6).py(3).text_size(UI.text.small).text_color(t.dim).child("Buscando repos…")))
          .when(errs.length > 0, (el) => el.child(div().px(6).py(2).text_size(UI.text.small).text_color(t.blocked).child(errs.join(" · "))))
          .when(!this.repoSuggestLoading && list.length === 0 && !pasted, (el) => el.child(div().px(6).py(3).text_size(UI.text.small).text_color(t.dim)
            .child(q ? "Ningún repo coincide: prueba otro nombre o pega su URL" : "Sin favoritos ni recientes todavía: busca un repo o pega su URL")))
          .children(list.slice(0, 40).map((r) => this.createRepoRow(r))));
        if (this.mode === "list") rows.push(div().text_size(UI.text.small).text_color(t.dim).child("Un hub solo admite repos de GitHub; elige dos o más."));
      }
    }
    rows.push(h_flex().gap(10).items_center()
      .child(v_flex().w(220).gap(3).child(div().text_size(UI.text.small).font_medium().text_color(t.muted).child(this.mode === "hub" ? "Rama base del hub" : "Rama base"))
        .child(Input.new(this.fields.base).h(30).px(9).rounded(UI.radius).border_1().border_color(e.base ? t.blocked : t.input).bg(t.background).text_size(12.5)))
      .when(Boolean(this.devcontainerRepo), (el) => el.child(div().flex_1().pt(16).text_size(UI.text.small).font_family(UI.fontSans).text_color(t.accent)
        .child("Este repo trae devcontainer: «Docker en el run» queda marcado."))));
    return this.createBlock(2, "Dónde", "el repo no tiene por qué ser el de la issue", rows, e.repo || e.repos || e.hub || e.base);
  }

  createWho() {
    const t = theme();
    const e = this.errors ?? {};
    const icons = { pi: ["icons/pi.svg", true], claude: ["icons/claude.svg", false], codex: ["icons/codex.svg", false], copilot: ["icons/copilot.svg", true], agy: ["icons/antigravity.svg", false] };
    const agentChip = (a) => {
      const on = this.agent === a;
      const ic = icons[a];
      const cd = cooldownNotice(a, this.setup?.cooldowns?.[a]);
      return h_flex().id(`agent-${a}`).flex_none().h(26).px(10).gap(6).items_center().rounded(UI.radius).border_1()
        .border_color(on ? t.accent : cd ? (t.waiting ?? t.blocked) : t.input).bg(on ? t.selected : t.surface).text_size(12).text_color(on ? t.foreground : t.muted)
        .cursor_pointer().hover((s) => s.bg(t.hover)).on_click((_e, cx) => { this.agent = a; cx.notify(); })
        .when(Boolean(ic), (el) => el.child(ic[1] ? svg(ic[0]).size(13).text_color(t.foreground) : image(ic[0]).w(13).h(13)))
        .child(a)
        .when(Boolean(cd), (el) => el.child(div().text_size(10.5).text_color(t.waiting ?? t.blocked).child(`· ${cd.chip}`)));
    };
    const rows = [h_flex().gap(6).flex_wrap().children(AGENTS.map(agentChip))];
    const selectedCooldown = cooldownNotice(this.agent, this.setup?.cooldowns?.[this.agent]);
    if (selectedCooldown) {
      rows.push(div().text_size(11.5).text_color(t.waiting ?? t.blocked).child(`⚠ ${selectedCooldown.message}`));
    }
    if (this.agent === "pi") {
      const models = Array.isArray(this.setup?.models) ? this.setup.models : [];
      rows.push(this.field("Modelo", models.length > 0 ? this.renderModelSelector(models)
        : Input.new(this.fields.model).h(30).px(9).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12.5), e.model));
    }
    const summary = [`bondificar ${this.bondify ? "sí" : "no"}`, `Docker ${this.docker ? "sí" : "no"}`, ...(this.hostBrowser ? ["navegador del host"] : []), timeoutLabel(String(this.fields.timeout.value() ?? "").trim() || 0)];
    if (this.azureLoginOn && this.azureSession?.configured) summary.push("Azure sí");
    if (this.loop && this.loopAvailable()) summary.push(`loop ${this.loopUnlimited ? "sin límite" : `${String(this.fields.loopMax.value() ?? "").trim()} it.`}`);
    rows.push(h_flex().id("opts-toggle").gap(6).items_center().cursor_pointer().on_click((_e, cx) => { this.optionsOpen = !this.optionsOpen; cx.notify(); })
      .child(div().text_size(12).text_color(t.muted).child(this.optionsOpen ? "▾ Opciones" : "▸ Opciones"))
      .when(!this.optionsOpen, (el) => el.child(div().text_size(UI.text.small).text_color(t.dim).child(summary.join(" · ")))));
    if (this.optionsOpen) {
      const box = v_flex().gap(6).pl(14).child(this.bondifyRow()).child(this.dockerRow()).child(this.hostBrowserRow()).child(this.compressRow()).child(this.azureLoginRow())
        .child(this.loopAvailable() ? this.loopRow(e.loop) : this.loopRowDisabled())
        .child(h_flex().gap(10)
          .child(div().w(110).child(this.field("Timeout min (0 = sin)", Input.new(this.fields.timeout).h(30).px(9).rounded(UI.radius).border_1().border_color(e.timeout ? t.blocked : t.input).bg(t.background).text_size(12.5), e.timeout)))
          .when(CONFIG.costs, (el) => el.child(div().w(110).child(this.field("Tope USD", Input.new(this.fields.budget).h(30).px(9).rounded(UI.radius).border_1().border_color(e.budget ? t.blocked : t.input).bg(t.background).text_size(12.5), e.budget)))))
        .when(this.mode !== "repo" || Boolean(this.createKind === "pr" && (this.pickedPr?.is_hub || this.pickedPrHub)), (el) => el.child(this.field("Motor de equipo", h_flex().gap(6).flex_wrap()
          .children(TEAM_ENGINES.map((en) => this.choice(`engine-${en.id}`, en.label, this.team_engine === en.id, () => { this.team_engine = en.id; }))), null)));
      rows.push(box);
    }
    return this.createBlock(3, "Quién", null, rows, e.agent || (!this.optionsOpen ? e.timeout || e.budget || e.loop : null));
  }

  createSummary() {
    const t = theme();
    if (this.createKind === "pr") {
      const pr = this.pickedPr;
      if (!pr) {
        return h_flex().id("create-summary").gap(8).items_center().px(14).py(9).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border).text_size(12).min_w(0)
          .child(div().flex_none().text_color(t.dim).child("elige una PR o rama"))
          .child(div().flex_none().text_color(t.dim).child("·"))
          .child(div().flex_none().child(this.agent));
      }
      const prLabel = pr.kind === "pr" && pr.number ? `PR #${pr.number} · rama ${pr.head} → ${pr.base}` : `rama ${pr.head} → ${pr.base}`;
      const isHub = Boolean(pr.is_hub || this.pickedPrHub);
      const hubName = pr.is_hub
        ? (pr.hub?.name || pr.repo_label || pr.repo_url)
        : (pr.hubs?.find((h) => h.url === this.pickedPrHub)?.name || pr.hub?.name || this.pickedPrHub);
      const where = pr.is_hub
        ? `${pr.repo_label || pr.repo_url} (hub)`
        : this.pickedPrHub
          ? `${pr.repo_label || pr.repo_url} · hub ${hubName}`
          : (pr.repo_label || pr.repo_url);
      return h_flex().id("create-summary").gap(8).items_center().px(14).py(9).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border).text_size(12).min_w(0)
        .child(div().flex_none().text_color(t.accent).font_semibold().child(prLabel))
        .child(div().flex_none().text_color(t.dim).child("·"))
        .child(this.hostBadge(pr.host))
        .child(div().flex_1().min_w(0).truncate().child(where))
        .when(isHub, (el) => el.child(div().flex_none().text_color(t.accent).child("hub")))
        .child(div().flex_none().text_color(t.dim).child("·"))
        .child(div().flex_none().child(this.agent));
    }
    const it = this.pickedIssue;
    const what = it ? (it.key ?? (it.number ? `#${it.number}` : "issue")) : this.source === "manual" ? "historia a mano" : "sin issue";
    const where = this.mode === "hub" ? (this.repoSel?.label ? `${this.repoSel.label} (hub)` : String(this.fields.hub.value() ?? "") || "hub sin elegir")
      : this.mode === "list" ? (this.listRepos.length ? `${this.listRepos.length} repos (hub)` : "repos sin elegir")
        : this.repoSel?.label ?? (String(this.fields.repo.value() ?? "") || "repo sin elegir");
    const id = it ? issueTicketId(it) : null;
    return h_flex().id("create-summary").gap(8).items_center().px(14).py(9).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border).text_size(12).min_w(0)
      .child(div().flex_none().text_color(t.accent).font_semibold().child(what))
      .child(div().flex_none().text_color(t.dim).child("→"))
      .when(this.mode !== "list" && Boolean(this.repoSel), (el) => el.child(this.hostBadge(this.repoSel.host)))
      .child(div().flex_none().child(where))
      .child(div().flex_none().text_color(t.dim).child("·"))
      .child(div().flex_none().child(this.agent))
      .when(Boolean(id), (el) => el.child(div().flex_none().text_color(t.dim).child("·")).child(div().flex_1().min_w(0).truncate().text_color(t.muted).child(`rama feat/${id}`)));
  }

  renderCreate(p) {
    const t = theme();
    this.applyKindDefaults();
    return v_flex().id("bond-dialog").track_focus(this.handle).on_key_down((ev, cx) => this.key(ev, cx))
      .size_full().bg(t.popover).rounded(UI.radiusLg).border_1().border_color(t.border).text_color(t.foreground).font_family("JetBrains Mono")
      .child(h_flex().h(46).flex_none().px(16).items_center().border_b_1().border_color(t.border)
        .child(div().flex_1().text_size(UI.text.title + 2).font_family(UI.fontSans).font_semibold().child("Nuevo ticket"))
        .child(div().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .child(v_flex().id("create-body").flex_1().min_h(0).px(16).py(12).gap(10).overflow_y_scrollbar()
        .child(h_flex().id("create-kind").gap(6).items_center()
          .child(this.choice("kind-scratch", "De cero", this.createKind === "scratch", () => {
            this.createKind = "scratch";
            this.errors = {};
            this.error = null;
          }))
          .child(this.choice("kind-pr", "Desde una PR", this.createKind === "pr", (cx) => {
            this.createKind = "pr";
            this.errors = {};
            this.error = null;
            if (this.prResults === null && !this.prSearching) {
              this.searchPrs(cx, "", "");
            }
          })))
        .child(this.createWhat()).child(this.createWhere()).child(this.createWho()))
      .child(v_flex().flex_none().gap(8).px(16).py(12).border_t_1().border_color(t.border)
        .child(this.createSummary())
        .when(Boolean(this.error), (el) => el.child(div().text_size(UI.text.small).text_color(t.blocked).child(this.error)))
        .child(h_flex().gap(8).items_center()
          .child(div().flex_1().text_size(UI.text.small).text_color(t.dim).child("El ticket queda en Ready: no arranca hasta que lo lances."))
          .child(this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)))
          .child(this.button("dlg-create", this.busy ? "Creando…" : "Crear ticket", "primary", (cx) => this.create(cx)))));
  }

  renderPick(p) {
    const t = theme();
    const row = (value, label) => h_flex().id(`pick-${label}`).h(26).px(10).items_center().rounded(UI.radius)
      .text_size(12.5).cursor_pointer()
      .bg(p.current === value ? t.selected : t.popover)
      .text_color(p.current === value ? t.foreground : t.muted)
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .on_click(() => this.pick(value))
      .child(label);
    const options = p.options ?? [];
    return v_flex().id("bond-pick").track_focus(this.handle).on_key_down((ev, cx) => this.key(ev, cx))
      .w_full().p(6).gap(1).bg(t.popover).overflow_y_scrollbar()
      .child(row(null, "Todos"))
      .children(options.map((o) => row(o, o)))
      .when(options.length === 0, (el) => el.child(div().px(10).py(4).text_size(UI.text.small).text_color(t.dim).child("Sin opciones todavía")));
  }

  renderCardMenu(p) {
    const t = theme();
    const card = p.card ?? (this.tickets && this.runs ? buildCards(this.tickets, this.runs, this.agentStatus).find((c) => c.id === p.cardId) : null) ?? {};
    // From the session header: no «Abrir sesión», Shell nor the main action (already shown there).
    const inSession = Boolean(p.session);
    const shown = inSession ? this.primaryAction(card)?.[0] ?? null : null;
    const item = (id, label, icon, danger, action, keep = false) =>
      h_flex()
        .id(id)
        .h(28)
        .px(10)
        .gap(8)
        .items_center()
        .rounded(UI.radius)
        .text_size(UI.text.small)
        .font_family("JetBrains Mono")
        .cursor_pointer()
        .text_color(danger ? t.blocked : t.foreground)
        .hover((s) => s.bg(t.hover))
        .on_click((_e, cx) => {
          cx.stop_propagation();
          if (!keep) closeOverlay(p.overlay);
          action(cx);
        })
        .child(div().w(16).text_size(UI.text.small).text_center().child(icon))
        .child(div().truncate().child(label));

    return v_flex()
      .id("bond-card-menu")
      .track_focus(this.handle)
      .on_key_down((ev, cx) => this.key(ev, cx))
      .w_full()
      .p(4)
      .gap(1)
      .bg(t.popover)
      .rounded(UI.radiusLg)
      .border_1()
      .border_color(t.border)
      .text_color(t.foreground)
      .when(Boolean(card.canOpen) && !inSession, (el) =>
        el.child(item(`menu-open-${card.id}`, "Abrir sesión", "→", false, (cx) => this.selectCard(card, cx)))
      )
      .when(Boolean(card.canShell) && !inSession, (el) =>
        el.child(item(`menu-shell-${card.id}`, "Shell del contenedor", "", false, (cx) => this.openContainerShell(card, cx)))
      )
      .when(Boolean(card.canShell), (el) =>
        el.child(item(`menu-vscode-${card.id}`, "Abrir en VS Code", "</>", false, () => this.openVsCode(card, p.overlay), true))
      )
      .when(Boolean(card.canShell), (el) =>
        el.child(item(`menu-artifacts-${card.id}`, "Artefactos…", "📄", false, () => this.openArtifacts(card, p.overlay), true))
      )
      .when(Boolean(card.canShell), (el) =>
        el.child(item(`menu-tunnels-${card.id}`, "Abrir puerto web…", "🌐", false, () => this.openTunnels(card), true))
      )
      .when(Boolean(card.canLaunch) && shown !== "launch", (el) =>
        el.child(item(`menu-launch-${card.id}`, "Lanzar run", "▶", false, () => this.openLaunch(card), true))
      )
      .when(Boolean(card.canNudge) && shown !== "nudge", (el) =>
        el.child(item(`menu-nudge-${card.id}`, "Desbloquear…", "💬", false, () => this.openNudge(card), true))
      )
      .when(Boolean(card.canFinish), (el) =>
        el.child(item(`menu-finish-${card.id}`, "Terminado…", "✓", false, () => this.openFinish(card), true))
      )
      .when(Boolean(card.canProceed) && shown !== "proceed", (el) =>
        el.child(item(`menu-proceed-${card.id}`, "Seguir sin ellos…", "→", false, () => this.openProceed(card), true))
      )
      .when(Boolean(card.canApprove) && shown !== "approve", (el) =>
        el.child(item(`menu-approve-${card.id}`, "Aprobar arreglos…", "✓", false, () => this.openApprove(card), true))
      )
      .when(Boolean(card.prUrl) && (card.deliveries || []).length === 0, (el) =>
        el.child(item(`menu-pr-${card.id}`, "Abrir PR", "↗", false, () => this.openPr(card)))
      )
      .children(
        (card.deliveries || []).filter((d) => d.prUrl).map((d) =>
          item(`menu-pr-${card.id}-${d.name}`, `PR ${d.name}`, "↗", false, () => this.openPr({ ...card, prUrl: d.prUrl, prNumber: d.prNumber }))
        )
      )
      .when(Boolean(card.containerCommand), (el) =>
        el.child(item(`menu-copy-docker-${card.id}`, "Copiar docker exec", "📋", false, (cx) => this.copyToClipboard(card.containerCommand, cx)))
      )
      .when(Boolean(card.canUpgrade), (el) =>
        el.child(item(`menu-upgrade-${card.id}`, "Actualizar contenedor…", "↻", false, () => this.openUpgrade(card), true))
      )
      .when(Boolean(card.canCancel), (el) =>
        el.child(item(`menu-cancel-${card.id}`, "Cancelar run…", "✕", true, () => this.openCancel(card), true))
      )
      .child(div().h(1).my(2).bg(t.border))
      .child(item(`menu-delete-${card.id}`, "Borrar ticket…", "🗑", true, () => this.openDelete(card), true));
  }

  render() {
    const t = theme();
    const p = props() ?? {};
    if (this.view === "card-menu") return this.renderCardMenu(p);
    if (this.view === "create") return this.renderCreate(p);
    if (this.view === "hub-new" || this.view === "catalog-new") return this.renderHubNew();
    if (this.view === "pick") return this.renderPick(p);
    if (this.view === "tunnels") {
      const list = this.tunnels;
      return this.renderDialog(`Puertos web · «${p.title ?? ""}»`, [
        div().text_size(12).text_color(t.muted).child("Abre un túnel loopback (127.0.0.1) hacia un servidor dentro del contenedor. Deja «Local» vacío para puerto automático o indica el mismo puerto (1:1)."),
        h_flex().gap(8).items_center()
          .child(div().text_size(11.5).text_color(t.muted).child("Contenedor:"))
          .child(div().w(85).child(Input.new(this.tunnelPort).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
          .child(div().text_size(11.5).text_color(t.muted).child("Local:"))
          .child(div().w(110).child(Input.new(this.tunnelLocalPort).h(UI.button + 4).px(10).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12)))
          .child(this.button("dlg-tunnel-open", this.busy ? "Abriendo…" : "Abrir", "primary", (cx) => this.addTunnel(cx, false)))
          .child(this.button("dlg-tunnel-same", "1:1", "plain", (cx) => this.addTunnel(cx, true))),
        list === null
          ? div().text_size(11.5).text_color(t.dim).child("Comprobando túneles activos…")
          : list.length === 0
            ? div().text_size(11.5).text_color(t.dim).child("Ningún túnel abierto todavía.")
            : v_flex().gap(6).children(list.map((tun) =>
                h_flex().gap(8).items_center().p(8).rounded(UI.radius).border_1().border_color(t.border).bg(t.background)
                  .child(div().flex_1().min_w(0).text_size(12).text_color(t.foreground).child(`:${tun.container_port} → ${tun.url}`))
                  .child(this.button(`tun-open-${tun.container_port}`, "Abrir", "plain", () => {
                    exec("xdg-open", [tun.url]).catch(() => notify({ title: `Puerto ${tun.container_port}`, body: tun.url, level: "info" }));
                  }))
                  .child(this.button(`tun-close-${tun.container_port}`, "Cerrar", "plain", (cx) => this.removeTunnel(cx, tun.container_port)))
              )),
      ], [
        this.button("dlg-cancel", "Cerrar", "plain", () => closeOverlay(p.overlay)),
      ]);
    }
    if (this.view === "launch") {
      const ticket = p.ticket ?? {};
      const gh = this.github;
      const az = this.azureDevops;
      const isAzureUrl = (u) => /^https:\/\/(?:[^@]+@)?(?:dev\.azure\.com|[^/]+\.visualstudio\.com)\//i.test(String(u ?? ""));
      const urls = [ticket.repo_url, ticket.hub_url, ...(ticket.hub_repos ?? []).map((r) => r?.url)].filter(Boolean);
      const needsGithub = urls.length === 0 || urls.some((u) => !isAzureUrl(u));
      const needsAzure = urls.some((u) => isAzureUrl(u));
      const loading = (needsGithub && gh === null) || (needsAzure && az === null);
      const ghOk = !needsGithub || Boolean(gh?.configured);
      const azOk = !needsAzure || Boolean(az?.configured);
      const ready = !loading && ghOk && azOk;
      const credNote = () => {
        if (needsGithub && needsAzure) return "El clon usa las credenciales de GitHub y Azure DevOps guardadas en Ajustes; llegan al contenedor por stdin.";
        if (needsAzure) return `El clon usa la credencial de Azure DevOps${az?.org_url ? ` (${az.org_url})` : ""} guardada en Ajustes; llega al contenedor por stdin.`;
        return `El clon usa la sesión de GitHub${gh?.login ? ` de ${gh.login}` : ""} guardada en Ajustes; llega al contenedor por stdin.`;
      };
      const ghLine = loading
        ? div().text_size(11.5).text_color(t.dim).child("Comprobando credenciales…")
        : !ghOk
          ? div().text_size(12).text_color(t.blocked).child("No hay credencial de GitHub: conéctala en Ajustes («Usar mi sesión de gh») y vuelve a lanzar.")
          : !azOk
            ? div().text_size(12).text_color(t.blocked).child("No hay credencial de Azure DevOps: añádela en Ajustes → Azure DevOps y vuelve a lanzar.")
            : div().text_size(11.5).text_color(t.dim).child(credNote());
      const destLines = (p.destinations?.length || 0) > 0 ? [
        div().text_size(11.5).text_color(t.dim).child("Destinos de push (hub.toml):"),
        ...p.destinations.map((d) =>
          div().text_size(11.5).text_color(t.muted).child(`• ${d.name}: ${d.url || "(sin remoto)"} (base ${d.base})`)
        ),
      ] : [];
      const launchCooldown = cooldownNotice(ticket.agent, this.agentCooldown);
      return this.renderDialog(`Lanzar «${ticket.title ?? ""}»`, [
        div().text_size(12.5).text_color(t.muted).child(launchSummary(ticket)),
        ...(launchCooldown ? [div().text_size(11.5).text_color(t.waiting ?? t.blocked).child(`⚠ ${launchCooldown.message}`)] : []),
        ...destLines,
        ghLine,
      ], [
        this.button("dlg-cancel", "Volver", "plain", () => closeOverlay(p.overlay)),
        ...(ready ? [this.button("dlg-launch", this.busy ? "Lanzando…" : "Lanzar run", "primary", (cx) => this.launch(cx))] : []),
      ]);
    }
    if (this.view === "delete") {
      const prev = this.preview;
      const isFinished = p.status === "finished" || p.column === "finished";
      const unmergedBranches = (prev?.remote_branches ?? []).filter((b) => b.exists && !b.merged);
      const hasUnmerged = isFinished && (unmergedBranches.length > 0 || Boolean(prev?.requires_force));
      const isChecking = prev === null && !this.error;

      const details = [];
      details.push(div().text_size(12.5).text_color(t.muted).child("Se eliminará el ticket y todos sus recursos locales asociados."));
      const ctrName = prev?.container_name || prev?.container;
      if (ctrName) {
        details.push(div().text_size(11.5).text_color(t.dim).child(`Contenedor: ${ctrName}`));
      }
      if (prev?.hc_machine) {
        details.push(div().text_size(11.5).text_color(t.dim).child(`Máquina Herdr: ${prev.hc_machine}`));
      }
      if (prev?.worktrees?.length) {
        details.push(div().text_size(11.5).text_color(t.dim).child(`Worktrees: ${prev.worktrees.join(", ")}`));
      }
      const localBranches = prev?.local_branches || (prev?.local_branch ? [prev.local_branch] : []);
      if (localBranches.length) {
        details.push(div().text_size(11.5).text_color(t.dim).child(`Ramas locales: ${localBranches.join(", ")}`));
      }

      if (isFinished) {
        if (hasUnmerged) {
          details.push(v_flex().p(8).rounded(UI.radius).bg(t.raised).border_1().border_color(t.blocked).gap(4)
            .child(div().text_size(12).font_semibold().text_color(t.blocked).child("Aviso: la rama remota no está integrada"))
            .child(div().text_size(11.5).text_color(t.foreground).child(
              `Las siguientes ramas no están integradas en base: ${unmergedBranches.map((b) => b.branch).join(", ")}. Si las borras, se perderán en GitHub.`
            )));
        } else if (prev?.remote_branches?.length) {
          details.push(div().text_size(11.5).text_color(t.accent).child("La rama remota está integrada en main y se borrará también en GitHub."));
        }
      }

      const actions = [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        ...(isChecking
          ? [this.button("dlg-checking", "Comprobando…", "plain", () => {})]
          : hasUnmerged
            ? [this.button("dlg-delete-force", this.busy ? "Borrando…" : "Borrar igualmente", "danger", (cx) => this.deleteTicketConfirmed(cx, true))]
            : [this.button("dlg-delete", this.busy ? "Borrando…" : "Borrar", "danger", (cx) => this.deleteTicketConfirmed(cx, false))]),
      ];

      return this.renderDialog(`¿Borrar «${p.title ?? ""}»?`, details, actions);
    }
    if (this.view === "cancel") {
      return this.renderDialog(`¿Cancelar el run de «${p.title ?? ""}»?`, [
        div().text_size(12.5).text_color(t.muted).child("Se para el agente y se borran su contenedor, su red y su máquina de hc."),
      ], [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        this.button("dlg-confirm", this.busy ? "Cancelando…" : "Cancelar run", "danger", (cx) => this.cancel(cx)),
      ]);
    }
    if (this.view === "finish") {
      return this.renderDialog(`¿Marcar «${p.title ?? ""}» como terminado?`, [
        div().text_size(12.5).text_color(t.muted).child("El run pasa a la columna Finished. El contenedor y la sesión siguen vivos para consultar terminales o abrir shells."),
      ], [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        this.button("dlg-finish", this.busy ? "Terminando…" : "Marcar como terminado", "primary", (cx) => this.finish(cx)),
      ]);
    }
    if (this.view === "deliver") {
      const destLines = (p.destinations?.length || 0) > 0 ? [
        div().text_size(11.5).text_color(t.dim).child("Destinos de push (hub.toml):"),
        ...p.destinations.map((d) =>
          div().text_size(11.5).text_color(t.muted).child(`• ${d.name}: ${d.url || "(sin remoto)"} (base ${d.base})`)
        ),
      ] : [
        div().text_size(11.5).text_color(t.dim).child(`Rama ${p.branch ?? "?"} → ${p.repo ?? "?"} (solo esa rama y ese repo).`),
      ];
      return this.renderDialog(`Entregar «${p.title ?? ""}»`, [
        div().text_size(12.5).text_color(t.muted).child("Se ejecutan los comandos de verificación del ticket; si pasan, se hace commit de lo que dejó el agente, se empuja la rama y se abre el PR (en un run con hub, en cada repo con cambios y en el hub si cambió)."),
        ...destLines,
      ], [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        this.button("dlg-deliver", this.busy ? "Entregando…" : "Entregar", "primary", (cx) => this.deliver(cx)),
      ]);
    }
    if (this.view === "approve") {
      const gaps = p.gaps ?? [];
      return this.renderDialog(`Aprobar arreglos de «${p.title ?? ""}»`, [
        div().text_size(12.5).text_color(t.muted).child("Se aplican en la rama del run del hub (se commitean allí) y el hub se vuelve a analizar; si queda completo, arranca el equipo."),
        ...gaps.map((g) => div().text_size(11.5).text_color(g.fixable ? t.foreground : t.dim)
          .child(`${g.fixable ? "◆ se arregla:" : "◇ a mano:"} ${g.message}`)),
      ], [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        this.button("dlg-approve", this.busy ? "Aplicando…" : "Aprobar arreglos", "primary", (cx) => this.approve(cx)),
      ]);
    }
    if (this.view === "proceed") {
      const gaps = p.gaps ?? [];
      return this.renderDialog(`Seguir sin ellos «${p.title ?? ""}»`, [
        div().text_size(12.5).text_color(t.muted).child("El agente de hub cree que falta esto, pero es su opinión: si no hace falta (por ejemplo, un repo que solo es contexto), el equipo arranca con los repos que ya tiene el hub."),
        ...(p.summary ? [div().text_size(11.5).text_color(t.foreground).child(`Resumen del agente: ${p.summary}`)] : []),
        ...gaps.map((g) => div().text_size(11.5).text_color(t.dim).child(`◇ ${g.message}`)),
      ], [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        this.button("dlg-proceed", this.busy ? "Arrancando…" : "Seguir sin ellos", "primary", (cx) => this.proceed(cx)),
      ]);
    }
    if (this.view === "upgrade") {
      if (!this.upOpts) this.upOpts = { host_browser: false, compress_context: false, docker: false };
      if (this.headroomPi === undefined) {
        this.headroomPi = null;
        api("/settings/headroom").then((res) => { this.headroomPi = res ?? { configured: false, providers: [] }; }).catch(() => { this.headroomPi = { configured: false, providers: [] }; });
      }
      const comp = compressApplies(p.agent || "pi", this.headroomPi);
      const toggleRow = (id, label, key, disabledReason = null) => {
        const on = Boolean(this.upOpts[key]) && !disabledReason;
        if (disabledReason) {
          return v_flex().gap(2).opacity(0.6)
            .child(h_flex().id(id).gap(7).items_center().px(2).py(2).text_color(t.muted).font_family(UI.fontSans).text_size(UI.text.small)
              .child(div().w(13).h(13).rounded(3).border_1().border_color(t.border).bg(t.input))
              .child(label))
            .child(div().pl(22).text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim).child(disabledReason));
        }
        return h_flex().id(id).gap(7).items_center().px(2).py(2).cursor_pointer()
          .text_color(t.foreground).font_family(UI.fontSans).text_size(UI.text.small)
          .on_click((_e, cx) => { this.upOpts[key] = !this.upOpts[key]; cx.notify(); })
          .child(div().w(13).h(13).rounded(3).border_1()
            .border_color(on ? t.accent : t.border).bg(on ? t.accent : t.input)
            .child(div().text_size(10).text_center().text_color(t.chrome).child(on ? "✓" : "")))
          .child(label);
      };
      return this.renderDialog(`Actualizar contenedor «${p.title ?? ""}»`, [
        div().text_size(12.5).text_color(t.muted).child("Reemplaza el contenedor del run por uno nuevo con la imagen actual del runner."),
        div().text_size(11.5).text_color(t.dim).child("Se conservan /workspace (cambios sin commitear y worktrees) y las sesiones de los agentes. Si algo falla antes de completar el cambio, el contenedor anterior sigue intacto."),
        v_flex().gap(4).pt(4)
          .child(div().text_size(UI.text.small).font_semibold().text_color(t.muted).child("Capacidades en el nuevo contenedor (pre-marcadas según la versión actual)"))
          .child(toggleRow("up-browser", "Navegador del host (Playwright MCP)", "host_browser"))
          .child(toggleRow("up-compress", "Comprimir contexto (headroom)", "compress_context", comp.applies ? null : comp.why))
          .child(toggleRow("up-docker", "Docker en el run", "docker")),
      ], [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        this.button("dlg-upgrade", this.busy ? "Actualizando…" : "Actualizar contenedor", "primary", (cx) => this.upgrade(cx)),
      ]);
    }
    if (this.view === "nudge") {
      const gaps = Array.isArray(p.gaps) ? p.gaps : [];
      return this.renderDialog(`Desbloquear «${p.title ?? ""}»`, [
        div().text_size(12.5).text_color(t.muted).child(p.reason ? `Bloqueado: ${p.reason}` : "El run está bloqueado."),
        ...(p.hubBlocked && p.summary ? [div().text_size(11.5).text_color(t.foreground).child(`Resumen del agente: ${p.summary}`)] : []),
        ...(p.hubBlocked ? gaps.map((g) => div().text_size(11.5).text_color(t.dim).child(`◇ ${g.message}`)) : []),
        div().text_size(11.5).text_color(t.dim).child(p.hubBlocked
          ? "El mensaje llega al agente de hub como instrucciones; se reintenta montar lo que falte y el hub se vuelve a analizar."
          : p.hub
            ? "El mensaje llega a todos los agentes del equipo (bond team prompt) y el run vuelve a Running."
            : "El mensaje llega a la terminal del agente y el run vuelve a Running."),
        Textarea.new(this.message).h(110).p(8).rounded(8).border_1().border_color(t.input).bg(t.background).text_size(12.5),
      ], [
        this.button("dlg-back", "Volver", "plain", () => closeOverlay(p.overlay)),
        ...(p.canApprove ? [this.button("dlg-nudge-approve", this.busy ? "Aplicando…" : "Aprobar arreglos", "plain", (cx) => this.approve(cx))] : []),
        ...(p.canProceed ? [this.button("dlg-nudge-proceed", this.busy ? "Arrancando…" : "Seguir sin ellos", "plain", (cx) => this.proceed(cx))] : []),
        this.button("dlg-nudge", this.busy ? "Enviando…" : "Enviar y reanudar", "primary", (cx) => this.nudge(cx)),
      ]);
    }
    return this.renderBoard();
  }
}

// «Nuevo hub» (hub-new.js): its methods live in their own file.
Object.assign(BondBoard.prototype, hubNewMethods);
