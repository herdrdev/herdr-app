// bond-board: the board's data model. Pure JavaScript with no herdr or gpui imports, so
// Node tests can import it (tests/ui). The view (main.js) only draws what this returns.

/** Board columns, in order: label and the ticket statuses each one shows (P7: 5 fixed columns). */
export const COLUMNS = [
  { id: "ready", label: "Listos", states: ["ready", "queued", "analyzing"] },
  { id: "running", label: "En curso", states: ["running", "verifying"] },
  { id: "waiting", label: "En espera", states: ["waiting", "blocked"] },
  { id: "finished", label: "Terminados", states: ["finished", "pr_ready"] },
  { id: "error", label: "Con error", states: ["failed", "error"] },
];

/** Run states that hold a container (and an hc session once running). */
export const ACTIVE_STATES = ["queued", "analyzing", "running", "verifying", "waiting", "blocked", "finished"];

/** How often the board polls the API (P3 criterion 2: at most 5 s). */
export const POLL_MS = 3000;

/** `https://github.com/org/repo(.git)` -> `org/repo`. */
export function shortRepo(url) {
  const u = String(url ?? "");
  const m = /github\.com\/([^/]+\/[^/]+?)(?:\.git)?$/.exec(u);
  if (m) return m[1];
  // Azure Repos: «org/project/repo» (dev.azure.com or <org>.visualstudio.com).
  const az = /dev\.azure\.com\/([^/]+)\/([^/]+)\/_git\/([^/]+?)\/?$/.exec(u)
    ?? /\/\/(?:[^@/]+@)?([^./]+)\.visualstudio\.com\/(?:DefaultCollection\/)?([^/]+)\/_git\/([^/]+?)\/?$/.exec(u);
  if (az) {
    const dec = (x) => { try { return decodeURIComponent(x); } catch { return x; } };
    return `${az[1]}/${dec(az[2])}/${dec(az[3]).replace(/\.git$/, "")}`;
  }
  return u;
}

/**
 * Strips common prefix shared with the hub or among repos, without shortening down to bare numbers.
 */
export function cleanRepoChips(repos, hubName = "") {
  if (!Array.isArray(repos) || repos.length === 0) return [];
  const names = repos.map((r) =>
    String(typeof r === "object" ? (r?.name || r?.url || "") : (r ?? "")).split("/").pop().replace(/\.git$/, "")
  ).filter(Boolean);
  if (names.length > 1) {
    const hubClean = String(hubName).split("/").pop().replace(/\.git$/, "").replace(/-hub$/, "");
    if (hubClean) {
      const parts = hubClean.split("-");
      for (let i = parts.length; i >= 1; i--) {
        const p = parts.slice(0, i).join("-") + "-";
        if (names.every((n) => n.startsWith(p) && n.length > p.length && !/^\d+$/.test(n.slice(p.length)))) {
          return names.map((n) => n.slice(p.length));
        }
      }
    }
    const first = names[0];
    const parts = first.split("-");
    if (parts.length >= 3) {
      const p = parts.slice(0, -2).join("-") + "-";
      if (p.length > 0 && names.every((n) => n.startsWith(p) && n.length > p.length && !/^\d+$/.test(n.slice(p.length)))) {
        return names.map((n) => n.slice(p.length));
      }
    }
  }
  return names;
}

/**
 * P5: where a ticket works, for the card: its hub (existing, or one the run creates from
 * its repos) and the session's repos (from the run's analysis once there is one).
 */
export function hubInfo(ticket, run) {
  const analysis = run?.hub_analysis ?? null;
  const hubMode = Boolean(ticket?.hub_url) || (ticket?.repos ?? []).length >= 2 || ticket?.mode === "hub";
  if (!hubMode) return null;
  const repos = analysis?.repos?.length
    ? analysis.repos.map((r) => (typeof r === "object" ? (r?.name || r?.url || "") : String(r ?? ""))).filter(Boolean)
    : (ticket?.repos ?? [])
        .map((r) => {
          if (!r) return "";
          if (typeof r === "object") {
            if (r.name) return String(r.name);
            if (r.url) return shortRepo(r.url).split("/").pop() || "";
            return "";
          }
          return shortRepo(r).split("/").pop() || "";
        })
        .filter(Boolean);
  return {
    label: ticket?.hub_url ? `hub ${shortRepo(ticket.hub_url)}` : "hub nuevo",
    repos,
  };
}

/**
 * P5 (B-2): the push destinations fixed by hub.toml for an existing hub:
 * the session repos and the hub itself with their URLs and base branches.
 */
export function hubPushDestinations(ticket, run) {
  if (!ticket?.hub_url) return [];
  const analysis = run?.hub_analysis ?? null;
  const list = [];
  if (analysis?.repos?.length) {
    for (const r of analysis.repos) {
      if (r && typeof r === "object") {
        const name = r.name || (r.url ? shortRepo(r.url).split("/").pop() : "repo");
        const url = r.url || null;
        const base = r.base || "main";
        list.push({ name, url, base });
      }
    }
  } else if (ticket?.repos?.length) {
    for (const r of ticket.repos) {
      if (r && typeof r === "object") {
        const name = r.name || (r.url ? shortRepo(r.url).split("/").pop() : "repo");
        const url = r.url || null;
        const base = r.base_branch || r.base || "main";
        list.push({ name, url, base });
      }
    }
  }
  list.push({ name: "hub", url: ticket.hub_url, base: ticket.hub_base || "main", hub: true });
  return list;
}

/** P5: the hub analysis for the card: status, gaps (with their fix) and notes. */
const HUB_OPINION_GAPS = new Set(["missing_repo", "agent_not_ready"]);

export function analysisInfo(run) {
  const a = run?.hub_analysis;
  if (!a || !Array.isArray(a.gaps)) return null;
  return {
    status: a.status,
    gaps: a.gaps.map((g) => ({ id: g.id, kind: g.kind ?? null, message: g.message, fixable: Boolean(g.fix) })),
    // «Seguir sin ellos»: every gap is the hub agent's opinion, which a person may overrule.
    opinionOnly: a.gaps.length > 0 && a.gaps.every((g) => HUB_OPINION_GAPS.has(g.kind)),
    fixable: a.gaps.filter((g) => g.fix).length,
    warnings: Array.isArray(a.warnings) ? a.warnings : [],
    summary: a.agent_summary ?? null,
  };
}

/**
 * P5: each repo of a hub run (and the hub) with its delivery: status and PR. Before the
 * delivery, the repos of the analysis as pending.
 */
export function repoDeliveries(run) {
  const states = run?.repo_states ?? null;
  const label = { pending: "pendiente", pushed: "rama subida, sin PR", pr_opened: "PR abierto", no_changes: "sin cambios", failed: "falló" };
  if (states && typeof states === "object") {
    return Object.entries(states).map(([key, st]) => ({
      name: st.hub ? "hub" : key,
      status: st.status,
      statusText: label[st.status] ?? st.status,
      prUrl: st.pr_url ?? null,
      prNumber: st.pr_number ?? null,
      error: st.error ?? null,
    }));
  }
  return [];
}

/** "1 h 02 min", "4 min 05 s", "12 s" from milliseconds. */
export function formatDuration(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const pad = (n) => String(n).padStart(2, "0");
  if (h > 0) return `${h} h ${pad(m)} min`;
  if (m > 0) return `${m} min ${pad(sec)} s`;
  return `${sec} s`;
}

/** The newest run of each ticket (runs come newest first from the API, but don't rely on it). */
export function latestRuns(runs) {
  const byTicket = new Map();
  for (const r of runs ?? []) {
    const prev = byTicket.get(r.ticket_id);
    if (!prev || String(r.created_at) > String(prev.created_at)) byTicket.set(r.ticket_id, r);
  }
  return byTicket;
}

/** P7: Which of the 5 board columns a card belongs to: ready, running, waiting, finished, error. */
export function cardColumn(status, run, hcInfo) {
  if (status === "failed" || status === "error" || run?.state === "failed") return "error";
  if (status === "finished" || status === "pr_ready" || run?.state === "finished" || run?.state === "pr_ready") return "finished";
  if (status === "waiting" || status === "blocked" || run?.state === "waiting" || run?.state === "blocked") return "waiting";
  const hcStatus = statusText(hcInfo?.status);
  if (hcStatus === "blocked") return "waiting";
  if (status === "running" || status === "verifying" || run?.state === "running" || run?.state === "verifying") return "running";
  return "ready";
}

/**
 * One card per ticket, with what the card shows and which actions it offers.
 * `agentStatus`: terminal address -> { state, status } from `hc get` (may be empty).
 * Launching is only ever an action the person clicks (D4): nothing here starts a run.
 */
export function buildCards(tickets, runs, agentStatus = {}, now = Date.now()) {
  const latest = latestRuns(runs);
  return (tickets ?? []).map((t) => {
    const run = latest.get(t.id) ?? null;
    const active = Boolean(run && ACTIVE_STATES.includes(run.state));
    const status = active ? run.state : t.status;
    const startedAt = run?.started_at ? Date.parse(run.started_at) : null;
    const endedAt = run?.finished_at ? Date.parse(run.finished_at) : now;
    const terminal = active && run.hc_terminal ? run.hc_terminal : null;
    const hcInfo = terminal ? agentStatus[terminal] ?? null : null;
    const hub = hubInfo(t, run);
    const analysis = analysisInfo(run);
    const destinations = hubPushDestinations(t, run);
    const hubBlocked = Boolean(run && run.state === "blocked" && run.failure_reason === "hub_incomplete");
    // D23: every live run card offers «Shell del contenedor» and shows the docker exec command
    const isLive = Boolean(run && (
      ["analyzing", "running", "verifying", "waiting", "blocked", "finished", "pr_ready"].includes(run.state) ||
      (run.state === "queued" && Boolean(run.container_name))
    ));
    const containerName = isLive
      ? (run.container_name || (run.hc_machine ? run.hc_machine.replace(/^bond-/, "bond-app-") : (run.id ? `bond-app-${run.id}` : null)))
      : null;
    const containerCommand = containerName ? `docker exec -it -u runner ${containerName} bash` : null;
    const canShell = isLive && Boolean(run?.hc_machine || containerName);
    return {
      id: t.id,
      title: t.title,
      repo: hub ? `${hub.label} · ${hub.repos.length} repos` : shortRepo(t.repo_url),
      hub,
      analysis,
      destinations,
      deliveries: repoDeliveries(run),
      branch: t.target_branch || `feat/${t.id}`,
      agent: t.agent || "pi",
      status,
      // P6 filters: every repo the ticket touches as `org/name` (its repo, its list, its
      // hub), and every agent it runs (the ticket's and each repo's).
      repoKeys: repoKeysOf(t),
      agents: [...new Set([t?.agent || "pi", ...(t?.repos ?? []).map((r) => r?.agent).filter(Boolean)])],
      // P7: the 5 board columns (ready, running, waiting, finished, error)
      column: cardColumn(status, run, hcInfo),
      story: t.story ?? null,
      issueUrl: t.issue_url ?? null,
      repoUrl: t.repo_url ?? null,
      run,
      runState: run?.state ?? null,
      failureReason: run?.failure_reason ?? null,
      elapsed: startedAt ? formatDuration(endedAt - startedAt) : null,
      costUsd: run ? Number(run.cost_usd || 0) : 0,
      budgetUsd: Number(t.budget_usd || 0),
      timeoutMinutes: Number(t.timeout_minutes || 0),
      terminal,
      agentState: agentStateLabel(run, hcInfo),
      canLaunch: !run || run.state === "ready" || run.state === "failed",
      canCancel: Boolean(run && ["queued", "analyzing", "running", "verifying", "waiting", "blocked"].includes(run.state)),
      canDelete: true,
      canOpen: Boolean(terminal) && run.state !== "queued",
      // D23: live run container shell and command
      isLive,
      containerName,
      containerCommand,
      canShell,
      // P4: blocked runs and the PR.
      verifyFailures: Number(run?.verify_failures || 0),
      // P5/P7: nudge on blocked runs (e.g. hub_incomplete)
      canNudge: Boolean(run && run.state === "blocked"),
      canFinish: Boolean(run && (run.state === "running" || run.state === "waiting")),
      hubBlocked,
      canApprove: hubBlocked && Boolean(analysis && analysis.fixable > 0),
      canProceed: hubBlocked && Boolean(analysis?.opinionOnly),
      hostBrowser: Boolean(t.host_browser),
      docker: Boolean(t.docker),
      compressContext: Boolean(t.compress_context),
      imageOutdated: Boolean(run?.image_outdated),
      canUpgrade: Boolean(run && (run.state === "waiting" || run.state === "blocked") && run.container_name),
      prUrl: run?.pr_url ?? null,
      prNumber: run?.pr_number ?? null,
    };
  });
}

/**
 * The card's issue chip: «VEL-123» for Jira, «#42» for GitHub (with its repo when it is not
 * the ticket's), null without an issue.
 */
export function issueChip(issueUrl, repoKey = null) {
  const url = String(issueUrl ?? "");
  const jira = /\/browse\/([A-Z][A-Z0-9]+-\d+)/.exec(url);
  if (jira) return { label: jira[1], host: "jira", url };
  const gh = /github\.com\/([^/]+)\/([^/]+)\/issues\/(\d+)/.exec(url);
  if (gh) return { label: repoKey && `${gh[1]}/${gh[2]}`.toLowerCase() !== String(repoKey).toLowerCase() ? `${gh[2]}#${gh[3]}` : `#${gh[3]}`, host: "github", url };
  return null;
}

/** hc's agent status: `{app, state}` (hc 0.1.20) or a bare string (older cores). */
export function statusText(status) {
  if (typeof status === "string") return status || null;
  if (status && typeof status === "object" && typeof status.state === "string") return status.state || null;
  return null;
}

/** What each hc agent status means on the card (P4 criterion 7). */
const AGENT_STATUS = {
  working: "trabajando",
  blocked: "bloqueado (espera respuesta)",
  idle: "en espera",
  done: "en espera (terminó su turno)",
  error: "error",
  waiting: "en espera",
  "idle-waiting": "en espera",
  "en espera": "en espera",
};

/**
 * The agent's state for the card: hc's report for the agent in the terminal (working,
 * blocked, idle, done, error), else whether its program is alive, else the run state from
 * the API (the plan's fallback when the status does not reach the app).
 */
export function agentStateLabel(run, hcInfo) {
  if (!run) return "sin run";
  const status = statusText(hcInfo?.status);
  if (status) return `agente: ${AGENT_STATUS[status] ?? status}`;
  if (hcInfo?.state === "finished") return "agente: terminó";
  if (run.state === "queued") return "arrancando…";
  if (run.state === "analyzing") return "analizando el hub…";
  if (run.state === "waiting") return run.failure_reason ? String(run.failure_reason) : "esperando respuesta…";
  return `run: ${run.state}`;
}

/** Cards grouped into the board columns (P7: 5 columns). */
export function groupByColumn(cards) {
  return COLUMNS.map((c) => ({
    ...c,
    cards: (cards ?? []).filter((card) => card.column === c.id || (!card.column && c.states.includes(card.status))),
  }));
}

/**
 * Load the board: tickets, runs and, for active runs, the agent status from hc.
 * `api(path, opts)` and `hcGet(address)` are injected so tests can count calls: a refresh
 * only ever reads (GET), it never starts or cancels anything (D4, criterion 1).
 */
export async function loadBoard(api, hcGet) {
  const [tickets, runs] = await Promise.all([api("/tickets"), api("/runs")]);
  const agentStatus = {};
  const terminals = [...latestRuns(runs).values()]
    .filter((r) => ACTIVE_STATES.includes(r.state) && r.hc_terminal)
    .map((r) => r.hc_terminal);
  await Promise.all(terminals.map(async (address) => {
    try {
      agentStatus[address] = await hcGet(address);
    } catch {
      // No status from hc: the card falls back to the API's run state.
    }
  }));
  return { tickets: tickets ?? [], runs: runs ?? [], agentStatus };
}

/**
 * Launch a ticket after the person confirmed it: reuse its run if it is still `ready`,
 * otherwise create one, then start it with the GitHub token (D5, D8).
 */
export async function launchTicket(api, ticketId, runs, githubToken) {
  const existing = latestRuns(runs).get(ticketId);
  const run = existing && existing.state === "ready"
    ? existing
    : await api("/runs", { method: "POST", body: { ticket_id: ticketId } });
  const body = githubToken ? { github_token: githubToken } : {};
  return api(`/runs/${encodeURIComponent(run.id)}/start`, { method: "POST", body });
}

/** Cancel an active run. */
export async function cancelRun(api, runId) {
  return api(`/runs/${encodeURIComponent(runId)}/cancel`, { method: "POST", body: {} });
}

/** P4: verify, commit, push the ticket branch and open its PR (the API answers at once). */
export async function deliverRun(api, runId) {
  return api(`/runs/${encodeURIComponent(runId)}/deliver`, { method: "POST", body: {} });
}

/** P4 criterion 4: a person's message to a blocked run's agent; the run goes back to running. */
export async function nudgeRun(api, runId, message) {
  const text = String(message ?? "").trim();
  if (!text) throw new Error("Escribe qué le dices al agente");
  return api(`/runs/${encodeURIComponent(runId)}/nudge`, { method: "POST", body: { message: text } });
}

/** P7: mark a running or waiting run as finished (keeping container and session alive). */
export async function finishRun(api, runId) {
  return api(`/runs/${encodeURIComponent(runId)}/finish`, { method: "POST", body: {} });
}

/** «Seguir sin ellos»: start the hub team despite the hub agent's gaps. */
export async function proceedHub(api, runId) {
  return api(`/runs/${encodeURIComponent(runId)}/hub/proceed`, { method: "POST", body: {} });
}

/** P5 «Aprobar arreglos»: apply the analysis' fixes in the hub and analyse again. */
export async function approveHubFixes(api, runId) {
  return api(`/runs/${encodeURIComponent(runId)}/hub/approve`, { method: "POST", body: {} });
}

/** Plan 2026-11-30 P3: replace a waiting/blocked run's container with the current runner image. */
export async function upgradeRunContainer(api, runId, body = {}) {
  return api(`/runs/${encodeURIComponent(runId)}/upgrade-container`, { method: "POST", body });
}

/** Default capabilities when upgrading a run's container: keeps ticket flags and enables current kind defaults. */
export function upgradeDefaults(card) {
  const isHub = Boolean(card?.hub);
  return {
    host_browser: Boolean(card?.hostBrowser || isHub),
    compress_context: Boolean(card?.compressContext || isHub),
    docker: Boolean(card?.docker || isHub),
  };
}

/** "Estimated cost" shown before launching: the run's budget cap and timeout. */
export function launchSummary(ticket) {
  const budget = Number(ticket?.budget_usd || 0).toFixed(2);
  const base = `Coste estimado: hasta $${budget} USD (tope del run) · ${timeoutLabel(ticket?.timeout_minutes)} · agente ${ticket?.agent ?? "pi"}`;
  if (ticket?.source_pr_url && ticket?.target_branch) {
    const branch = ticket.base_branch ? `${ticket.target_branch} → ${ticket.base_branch}` : ticket.target_branch;
    return `${base} · rama ${branch}`;
  }
  return base;
}

/** «sin timeout» for 0 or nothing (the default), «timeout N min» otherwise. */
export function timeoutLabel(minutes) {
  const n = Number(minutes);
  return Number.isFinite(n) && n > 0 ? `timeout ${n} min` : "sin timeout";
}

// ---- P6: header counters, filters and the new-ticket form ----

/** Every repo a ticket touches, as `org/name`: its repo_url, its list of repos, its hub. */
export function repoKeysOf(ticket) {
  const urls = [ticket?.repo_url, ...(ticket?.repos ?? []).map((r) => r?.url), ticket?.hub_url].filter(Boolean);
  return [...new Set(urls.map((u) => shortRepo(u)).filter((k) => k.includes("/")))];
}

/** Tickets per column, for the header: `{ ready: 2, running: 1, ... }` (P7: 5 columns). */
export function columnCounts(cards) {
  const counts = Object.fromEntries(COLUMNS.map((c) => [c.id, 0]));
  for (const card of cards ?? []) {
    const col = card.column || COLUMNS.find((c) => c.states.includes(card.status))?.id;
    if (col && counts[col] !== undefined) counts[col]++;
  }
  return counts;
}

/** The repos and agents the cards use, for the filter pickers (sorted, no repeats). */
export function filterOptions(cards) {
  const repos = new Set();
  const agents = new Set();
  for (const c of cards) {
    for (const r of c.repoKeys ?? []) repos.add(r);
    for (const a of c.agents ?? [c.agent]) if (a) agents.add(a);
  }
  return { repos: [...repos].sort(), agents: [...agents].sort() };
}

/**
 * Cards that pass the filter `{ repo, agent, text }` (each optional; empty means all).
 * `repo` (`org/name`) matches any repo the ticket touches, hub included; `agent` any agent
 * it runs; `text` the title, repo, branch or agent, case-insensitive.
 */
export function filterCards(cards, filter) {
  const repo = filter?.repo || null;
  const agent = filter?.agent || null;
  const text = String(filter?.text ?? "").trim().toLowerCase();
  return cards.filter((c) => {
    if (repo && !(c.repoKeys ?? []).includes(repo)) return false;
    if (agent && !(c.agents ?? [c.agent]).includes(agent)) return false;
    if (text) {
      const hay = [c.title, c.repo, c.branch, c.agent, ...(c.hub?.repos ?? [])].join(" ").toLowerCase();
      if (!hay.includes(text)) return false;
    }
    return true;
  });
}

/** Agents a ticket can name (the orchestrator's list, src/db/ticket-repo.ts). */
export const AGENTS = ["pi", "claude", "codex", "copilot", "agy"];

/** Where a new ticket works: one repo or an existing hub. */
export const TICKET_MODES = [
  { id: "repo", label: "Un repo" },
  { id: "hub", label: "Hub existente" },
];

/** Team terminal engine for hub tickets (P9). */
export const TEAM_ENGINES = [
  { id: "hc", label: "Paneles nativos (hc)" },
  { id: "herdr", label: "TUI clásica (herdr)" },
];

/** At most this many repos in a list (the orchestrator's MAX_TICKET_REPOS). */
export const MAX_REPOS = 8;

const GITHUB_URL = /^https:\/\/github\.com\/[a-zA-Z0-9_.-]+\/[a-zA-Z0-9_.-]+(?:\.git)?$/;
/** Plan bond-app-azure-jira P1: Azure Repos (dev.azure.com or the older visualstudio.com). */
const AZURE_URL = /^https:\/\/(?:[A-Za-z0-9][A-Za-z0-9_.-]*@)?(?:dev\.azure\.com\/[A-Za-z0-9][A-Za-z0-9_.-]*|[A-Za-z0-9][A-Za-z0-9_.-]*\.visualstudio\.com(?:\/DefaultCollection)?)\/[A-Za-z0-9_.~%'()+-]+\/_git\/[A-Za-z0-9_.~%'()+-]+\/?$/;
const BRANCH = /^(?!-)(?!.*\.\.)(?!.*\/\/)(?!.*@\{)[A-Za-z0-9._/-]{1,200}(?<![./])$/;

/**
 * Check the new-ticket form and build the API body (POST /tickets). `form` holds the
 * fields as typed: { title, mode, repo, repos (one "url [agent]" per line), hub, base,
 * agent, budget, timeout, description, prompt, verify (one command per line) }.
 * Returns `{ ok, errors: { field: message }, body }`; the API checks again.
 */
export function validateNewTicket(form) {
  const f = form ?? {};
  const errors = {};
  const title = String(f.title ?? "").trim();
  if (!title) errors.title = "Pon un título";
  else if (title.length > 200) errors.title = "Máximo 200 caracteres";

  const sourcePrUrl = String(f.source_pr_url ?? "").trim();
  const fromPr = f.kind === "pr" || Boolean(sourcePrUrl);

  // El botón «Lista de repos» ya no se ofrece en el dialog (TICKET_MODES), pero el modo
  // sigue siendo válido: la funcionalidad de equipo por lista de repos se conserva.
  const mode = ["repo", "list", "hub"].includes(f.mode) ? f.mode : "repo";
  const agent = String(f.agent || "pi");
  if (!AGENTS.includes(agent)) errors.agent = `Agente desconocido: ${agent}`;

  const base = String(f.base ?? "").trim();
  if (!fromPr && base && !BRANCH.test(base)) errors.base = "Rama no válida";

  const model = agent === "pi" && f.model ? String(f.model).trim() : null;

  const body = { title, agent };
  body.bondify = f.bondify !== undefined ? Boolean(f.bondify) : true;
  // «Docker en el run»: on unless unticked (decision 2026-11-25); always sent explicitly.
  body.docker = f.docker !== false;
  // «Navegador del host»: only when ticked (the agents drive a Chrome of this machine).
  if (f.host_browser === true) body.host_browser = true;
  // «Comprimir contexto (headroom)»: only when ticked (pi's own providers through headroom).
  if (f.compress_context === true) body.compress_context = true;
  // Issue #4 (P2): «Login de Azure» only when ticked (the form ticks it while there is a session); its subscription when it differs (D4).
  if (f.azure_login) {
    body.azure_login = true;
    if (f.azure_subscription) body.azure_subscription = String(f.azure_subscription);
  }
  if (model) body.model = model;
  if ((mode !== "repo" || f.is_hub || Boolean(f.hub_url)) && f.team_engine) {
    body.team_engine = f.team_engine === "herdr" ? "herdr" : "hc";
  }
  if (fromPr) {
    if (!sourcePrUrl) {
      errors.source_pr_url = "Elige una PR o pega su URL";
    } else if (!/^https:\/\/.+/.test(sourcePrUrl)) {
      errors.source_pr_url = "URL no válida: pega la URL de una PR o rama de GitHub o Azure Repos";
    } else {
      body.source_pr_url = sourcePrUrl;
      const hubUrl = String(f.hub_url ?? "").trim();
      if (hubUrl) body.hub_url = hubUrl;
    }
  } else if (mode === "repo") {
    const url = String(f.repo ?? "").trim();
    if (!GITHUB_URL.test(url) && !AZURE_URL.test(url)) {
      errors.repo = "URL de GitHub (https://github.com/org/repo) o de Azure Repos (https://dev.azure.com/org/proyecto/_git/repo)";
    }
    body.repo_url = url;
    if (base) body.base_branch = base;
  } else if (mode === "list") {
    const lines = String(f.repos ?? "").split("\n").map((l) => l.trim()).filter(Boolean);
    const repos = [];
    const seen = new Set();
    for (const line of lines) {
      const [url, repoAgent, ...rest] = line.split(/\s+/);
      if (!GITHUB_URL.test(url) || rest.length) {
        errors.repos = `Línea no válida: «${line}» (URL de GitHub y, si quieres, un agente)`;
        break;
      }
      if (repoAgent && !AGENTS.includes(repoAgent)) {
        errors.repos = `Agente desconocido en «${line}»`;
        break;
      }
      // Same key as the server: the repo's name (it names the repo's folder in the hub).
      const key = url.replace(/\.git$/, "").split("/").pop().toLowerCase();
      if (seen.has(key)) {
        errors.repos = `Repo repetido: dos repos se llaman «${key}» (${url})`;
        break;
      }
      seen.add(key);
      repos.push({ url, ...(base ? { base_branch: base } : {}), ...(repoAgent ? { agent: repoAgent } : {}) });
    }
    if (!errors.repos && repos.length < 2) errors.repos = "Una lista lleva al menos dos repos (uno por línea)";
    if (!errors.repos && repos.length > MAX_REPOS) errors.repos = `Como mucho ${MAX_REPOS} repos`;
    body.repos = repos;
  } else {
    const url = String(f.hub ?? "").trim();
    if (!GITHUB_URL.test(url) && !AZURE_URL.test(url)) errors.hub = "URL del hub: https://github.com/org/hub o https://dev.azure.com/org/proyecto/_git/hub";
    body.hub_url = url;
    if (base) body.hub_base = base;
  }

  const budget = Number(String(f.budget ?? "").replace(",", "."));
  if (!Number.isFinite(budget) || budget <= 0 || budget > 1000) errors.budget = "Tope en USD: un número mayor que 0 y hasta 1000";
  else body.budget_usd = budget;
  // Empty or 0: no timeout (the default, decision 2026-11-24); otherwise whole minutes.
  const timeoutText = String(f.timeout ?? "").trim();
  const timeout = timeoutText === "" ? 0 : Number(timeoutText);
  if (!Number.isInteger(timeout) || timeout < 0 || timeout > 1440) errors.timeout = "Minutos: un entero entre 0 (sin timeout) y 1440";
  else body.timeout_minutes = timeout;

  const description = String(f.description ?? "").trim();
  if (description) body.description = description;
  const prompt = String(f.prompt ?? "").trim();
  if (prompt) body.prompt = prompt;
  const verify = String(f.verify ?? "").split("\n").map((l) => l.trim()).filter(Boolean);
  if (verify.length > 20) errors.verify = "Como mucho 20 comandos";
  else if (verify.some((c) => c.length > 2000)) errors.verify = "Un comando es demasiado largo";
  else body.verify_commands = verify;

  // La US: el cuerpo de la issue elegida (check mediante). Un "" explícito (check
  // desmarcado a propósito) debe viajar tal cual: distingue «sin historia» de «sin dato».
  if (f.story !== undefined && f.story !== null) {
    body.story = String(f.story).trim().slice(0, 8000);
  }

  const issueUrl = String(f.issue_url ?? f.issue ?? "").trim();
  if (issueUrl) {
    const isGh = /^https:\/\/github\.com\/[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+\/issues\/[1-9][0-9]*(?:[#?].*)?$/.test(issueUrl);
    const isJira = /^https:\/\/[A-Za-z0-9_-]+\.atlassian\.net\/browse\/[A-Za-z0-9_-]+(?:[#?].*)?$/.test(issueUrl);
    if (!isGh && !isJira) {
      errors.issue = "URL de issue no válida (GitHub o Jira Cloud: https://site.atlassian.net/browse/KEY-123)";
    } else {
      body.issue_url = issueUrl;
    }
  }

  // LOOP P1 (issue #2): «Modo loop», hub tickets only (v1, D7). Iterations 1-1000, or
  // «sin límite» (null). Not sent at all when off: the API keeps it disabled.
  if (f.loop) {
    const isHub = mode === "hub" || mode === "list" || Boolean(f.is_hub) || Boolean(f.hub_url);
    if (!isHub) {
      errors.loop = "El modo loop solo está disponible en tickets de hub";
    } else if (f.loop_unlimited) {
      body.loop = { enabled: true, max_iterations: null };
    } else {
      const n = Number(String(f.loop_max ?? "").trim());
      if (!Number.isInteger(n) || n < 1 || n > 1000) errors.loop = "Iteraciones: un entero de 1 a 1000, o «sin límite»";
      else body.loop = { enabled: true, max_iterations: n };
    }
  }

  return { ok: Object.keys(errors).length === 0, errors, body };
}

/** Create the ticket (it lands in Ready; nothing starts it, D4). */
export async function createTicket(api, body) {
  return api("/tickets", { method: "POST", body });
}

/**
 * Plan bond-app-nuevo-ticket (P2): issues to link a ticket to — the ones assigned to the
 * user on the provider (open; `ready` first). The backend answers `github_not_configured`
 * when there is no session, and `github_api_error` when the provider refuses.
 */
export async function listAssignedIssues(api, provider = "github") {
  return api(`/issues/assigned?provider=${encodeURIComponent(provider)}`);
}

/** Paso 1 de la búsqueda combinada: repos por nombre (buscador de GitHub). */
export async function searchRepos(api, term) {
  return api(`/repos/search?provider=github&q=${encodeURIComponent(term)}`);
}

/** Paso 2: issues abiertas de un repo (ready primero, las asignadas a mí después). */
export async function listRepoIssues(api, owner, repo) {
  return api(`/issues/repo?provider=github&owner=${encodeURIComponent(owner)}&repo=${encodeURIComponent(repo)}`);
}

/** Búsqueda de issues de Jira por texto y/o proyecto */
export async function searchJiraIssues(api, { q = "", project = "", mine = false } = {}) {
  const params = new URLSearchParams();
  if (q) params.set("q", q);
  if (mine) params.set("mine", "1");
  if (project) params.set("project", project);
  return api(`/issues/jira/search?${params.toString()}`);
}

/** D1: the id the backend will give the ticket for this issue (`gh-<owner>-<repo>-<n>` or `jira-<site>-<key>`). */
export function issueTicketId(issue) {
  const url = String(issue?.url ?? "").trim();
  const m = /^https:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/issues\/([1-9][0-9]*)(?:[#?].*)?$/.exec(url);
  if (m) {
    const slug = (s) => s.replace(/[^A-Za-z0-9_.-]/g, "-").replace(/^[-.]+|[-.]+$/g, "");
    const id = `gh-${slug(m[1])}-${slug(m[2])}-${m[3]}`.replace(/\.{2,}/g, "-");
    return id.length <= 80 ? id : null;
  }
  const j = /^https:\/\/([a-zA-Z0-9_-]+)\.atlassian\.net\/browse\/([a-zA-Z0-9_-]+)(?:[#?].*)?$/.exec(url);
  if (j) {
    const slug = (s) => s.replace(/[^A-Za-z0-9_.-]/g, "-").replace(/^[-.]+|[-.]+$/g, "");
    // El tenant entra en el id: dos sitios pueden compartir claves de proyecto.
    const id = `jira-${slug(j[1].toLowerCase())}-${slug(j[2].toLowerCase())}`.replace(/\.{2,}/g, "-");
    return id.length <= 80 ? id : null;
  }
  return null;
}

/**
 * cambio de proveedor de historia: deja el estado de búsqueda/pools a cero para el
 * proveedor entrante (sin resultados Jira obsoletos ni pools mezclados). Se pasa el
 * propio objeto de la vista; devuelve el mismo para encadenar.
 */
export function resetIssueProviderState(board) {
  board.assignedPool = null;
  board.issuePanel = null;
  board.issues = null;
  board.reposError = null;
  board.jiraResults = null;
  return board;
}

/** P7: Delete ticket and tear down all associated resources (container, network, machine, worktrees, branches). */
export async function deleteTicket(api, ticketId, force = false) {
  const query = force ? "?force=true" : "";
  return api(`/tickets/${encodeURIComponent(ticketId)}${query}`, { method: "DELETE" });
}

/** P7: Preview resources to delete and remote branch merge status for the delete confirmation dialog. */
export async function getDeletePreview(api, ticketId) {
  return api(`/tickets/${encodeURIComponent(ticketId)}/delete_preview`);
}

/**
 * W-P2: does the board offer the setup wizard on load? Only when the orchestrator
 * says the setup is not complete and the person has never finished the wizard
 * (setup_done). With setup_done the wizard never bothers again; Ajustes is the
 * permanent editor with «Reabrir asistente» (D-W2).
 */
export function needsWizard(state) {
  return Boolean(state) && state.complete === false && state.setup_done === false;
}

const SOURCE_ERROR_MESSAGES = {
  source_invalid: "URL no válida: pega la URL de una PR o rama de GitHub o Azure Repos",
  source_not_found: "No se encontró esa PR o rama (o la credencial no tiene acceso)",
  source_fork: "La PR viene de un fork: bond-app no puede hacer push a su rama",
  source_closed: "La PR está cerrada o mergeada: solo se pueden usar PRs abiertas",
  source_azure_hub: "Los hubs de Azure DevOps todavía no se pueden lanzar desde una PR",
  github_not_configured: "GitHub no está configurado: conéctalo en Ajustes",
  azure_not_configured: "Azure DevOps no está configurado: conéctalo en Ajustes",
  github_api_error: "Error al consultar GitHub",
  azure_api_error: "Error al consultar Azure DevOps",
  ticket_invalid: "No se pudo crear el ticket con esa PR (¿ya existe un ticket para ella?)",
};

/** Map API error codes from PR search/resolve/create (`source_*`, `github_*`, `azure_*`) to Spanish. */
export function formatSourceError(err) {
  const code = String(err?.message ?? err ?? "").trim();
  if (!code) return "Error desconocido";
  if (SOURCE_ERROR_MESSAGES[code]) return SOURCE_ERROR_MESSAGES[code];
  if (code.startsWith("github_api_error")) return "Error al consultar GitHub";
  if (code.startsWith("azure_api_error")) return "Error al consultar Azure DevOps";
  return code;
}

/** Split `owner/repo` (optionally followed by filter words) from a plain search query. */
export function parsePrSearchInput(raw) {
  const s = String(raw ?? "").trim();
  const m = /^([A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+)(?:\s+(.*))?$/.exec(s);
  if (m) return { repo: m[1], q: (m[2] ?? "").trim() };
  return { repo: "", q: s };
}

/** P3: search open pull requests in GitHub and Azure DevOps. */
export async function searchPullRequests(api, { q = "", repo = "", host = "", mine = "" } = {}) {
  const params = new URLSearchParams();
  if (q) params.set("q", q);
  if (repo) params.set("repo", repo);
  // Filtros del alta: host «github» | «azure»; de quién «assigned» (asignadas a mí) | «author» (mías).
  if (host === "github" || host === "azure") params.set("host", host);
  if (mine === "assigned" || mine === "author") params.set("mine", mine);
  const qs = params.toString();
  return api(`/prs/search${qs ? `?${qs}` : ""}`);
}

/** P3/P5: resolve a PR or branch URL (GitHub or Azure Repos) to its metadata (and optional hub). */
export async function resolvePullRequest(api, url, hubUrl) {
  const params = new URLSearchParams({ url: String(url ?? "").trim() });
  if (hubUrl) params.set("hub_url", String(hubUrl).trim());
  return api(`/prs/resolve?${params.toString()}`);
}

/**
 * The query of GET /repos/devcontainer (devcontainer? hub?) for a repo URL, with the branch:
 * `owner=&repo=` for GitHub, `url=` for Azure Repos (dev.azure.com or *.visualstudio.com), whose
 * API reads hub.toml with the Azure credential. null for anything else. Before, only GitHub was
 * checked, so an Azure hub stayed «Un repo» in «Nuevo ticket».
 */
export function repoCheckQuery(url, base = "") {
  const u = String(url ?? "").trim();
  const ref = base ? `&ref=${encodeURIComponent(base)}` : "";
  const gh = /github\.com[/:]([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+?)(?:\.git)?\/?$/.exec(u);
  if (gh) return { key: `${gh[1]}/${gh[2]}@${base}`, label: `${gh[1]}/${gh[2]}`, query: `owner=${encodeURIComponent(gh[1])}&repo=${encodeURIComponent(gh[2])}${ref}` };
  if (AZURE_URL.test(u)) {
    const name = /\/_git\/([^/?#]+)/.exec(u)?.[1] ?? u;
    return { key: `${u}@${base}`, label: decodeURIComponent(name), query: `url=${encodeURIComponent(u)}${ref}` };
  }
  return null;
}

/**
 * What the run's first tab (INIT_TAB) runs: a note saying the run is being prepared (an
 * analysed hub can take minutes before gru starts), then a shell. The tab closes on its own
 * once the run's leader has its own (initTabToClose). Same text as bond-agents' INIT_ARGV.
 */
export const INIT_ARGV = ["sh", "-c", [
  "printf '\\n  bond-app · preparando el run\\n\\n'",
  "printf '  Se clona el código y, en un hub, un agente de solo lectura revisa si al hub le falta\\n'",
  "printf '  algo para la historia (hasta 5 minutos). Después arranca gru, el agente principal,\\n'",
  "printf '  y esta pestaña se cierra sola. El estado está en el panel Agentes.\\n\\n'",
  "exec sh",
].join("; ")];

/**
 * «Login de Azure» in a new ticket: the tenants the Azure session sees (by their name when az
 * knows it), the chosen one (by default the tenant of the session's default subscription),
 * its subscriptions and the chosen subscription (the default one when it is in that tenant,
 * else the first). `tenantSel`/`subSel` are the person's picks, null for the defaults.
 */
export function azureChoices(session, tenantSel = null, subSel = null) {
  const subs = Array.isArray(session?.subscriptions) ? session.subscriptions : [];
  const tenants = [];
  for (const x of subs) {
    if (!x?.tenant_id || tenants.some((t) => t.id === x.tenant_id)) continue;
    tenants.push({ id: x.tenant_id, label: x.tenant_name || `tenant ${x.tenant_id.slice(0, 8)}` });
  }
  const defSub = subs.find((x) => x.id === session?.subscription?.id) ?? subs[0] ?? null;
  const tenant = tenants.some((t) => t.id === tenantSel) ? tenantSel : defSub?.tenant_id ?? tenants[0]?.id ?? null;
  const inTenant = subs.filter((x) => !tenant || x.tenant_id === tenant);
  const subscription = inTenant.some((x) => x.id === subSel)
    ? subSel
    : (inTenant.find((x) => x.id === defSub?.id) ?? inTenant[0])?.id ?? null;
  return { tenants, tenant, subs: inTenant, subscription };
}

// ---- «Nuevo hub» (menu Hubs) ----------------------------------------------------------

/** What the orchestrator accepts as a hub name (hub-create.ts HUB_NAME_RE). */
export const HUB_NAME_RE = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/;

/** A clone URL the hub can hold (GitHub or Azure Repos), as the API checks it. */
export function isHubRepoUrl(url) {
  const u = String(url ?? "").trim();
  return /^https:\/\/github\.com\/[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+?(\.git)?\/?$/.test(u)
    || /^https:\/\/(?:[A-Za-z0-9][A-Za-z0-9_.-]*@)?dev\.azure\.com\/[A-Za-z0-9][A-Za-z0-9_.-]*\/[^/\s]+\/_git\/[^/\s]+\/?$/.test(u);
}

/**
 * The «Nuevo hub» form as the POST /hubs body, or the errors by field. `f` is
 * { name, base, source: "create" | "existing", host: "github" | "azure", owner, project,
 * repoName, private, url, repos: [{ url, base, description }] }.
 */
export function hubCreateBody(f) {
  const errors = {};
  const name = String(f?.name ?? "").trim();
  if (!HUB_NAME_RE.test(name)) errors.name = "Letras, números, «-», «_» o «.» (sin espacios)";
  const base = String(f?.base ?? "").trim() || "main";
  if (!/^[A-Za-z0-9_./-]+$/.test(base) || base.includes("..") || base.startsWith("-")) errors.base = "Rama no válida";
  let target;
  if (f?.source === "existing") {
    const url = String(f?.url ?? "").trim();
    if (!isHubRepoUrl(url)) errors.target = "Pega la URL de un repo vacío de GitHub o Azure Repos";
    target = { kind: "existing", url };
  } else {
    const explicit = String(f?.repoName ?? "").trim();
    const repo = explicit || name;
    if (explicit && !/^[A-Za-z0-9_.-]{1,100}$/.test(explicit)) errors.repoName = "Letras, números, «-», «_» o «.»";
    if (f?.host === "azure") {
      if (!f?.project) errors.target = "Elige el proyecto de Azure DevOps";
      target = { kind: "azure", project: String(f?.project ?? ""), repo };
    } else {
      if (!f?.owner) errors.target = "Elige dónde crearlo en GitHub";
      target = { kind: "github", owner: String(f?.owner ?? ""), repo, private: f?.private !== false };
    }
  }
  const repos = (Array.isArray(f?.repos) ? f.repos : []).map((r) => {
    const description = String(r?.description ?? "").trim().replace(/\s+/g, " ");
    return { url: r.url, base: r.base || "main", ...(description ? { description } : {}) };
  });
  if (repos.some((r) => (r.description ?? "").length > 200)) errors.repos = "Una descripción pasa de 200 caracteres";
  if (repos.some((r) => !/^[A-Za-z0-9_./-]+$/.test(r.base) || r.base.includes(".."))) errors.repos = "Una rama base no es válida";
  return Object.keys(errors).length > 0 ? { errors } : { body: { name, base, target, repos, align: f?.align !== false } };
}

/**
 * The base branch preselected for a repo of a new hub: with a gitflow hub (base develop) its
 * `develop` when it has one; otherwise its default branch (main as the last resort). Also
 * whether it is missing the hub's develop, to say so on its row.
 */
export function pickRepoBase(info, hubBase) {
  const branches = Array.isArray(info?.branches) ? info.branches : [];
  const def = info?.default_branch || (branches.includes("main") ? "main" : branches[0]) || "main";
  const gitflow = hubBase === "develop";
  if (gitflow && branches.includes("develop")) return { base: "develop", noDevelop: false };
  return { base: def, noDevelop: gitflow && branches.length > 0 };
}

/** The job (GET /hubs/jobs/:id) as the dialog shows it. */
export function hubJobView(job) {
  if (!job) return null;
  const done = job.state === "done";
  const failed = job.state === "failed";
  return {
    running: job.state === "running",
    done,
    failed,
    title: done ? `${job.kind === "catalog" ? "Catálogo" : "Hub"} ${job.name} creado` : failed ? `No se ha podido crear el ${job.kind === "catalog" ? "catálogo" : "hub"}` : `${job.step ?? "Creando"}…`,
    detail: done
      ? (job.kind === "catalog" ? `${job.hub_url} · úsalo en un repo con: bond catalog add ${job.hub_url}` : `${job.hub_url} · está en tus favoritos: elígelo en «Nuevo ticket»`)
      : failed ? String(job.error ?? "") : null,
    log: Array.isArray(job.log) ? job.log.slice(-8) : [],
    prs: Array.isArray(job.prs) ? job.prs : [],
    prProblems: Array.isArray(job.pr_problems) ? job.pr_problems : [],
  };
}

/**
 * The «Nuevo ticket» options by kind (decision 2026-11-27, the person's): a hub ticket comes
 * with Login de Azure (when bond-app has a usable session), Docker en el run, Navegador del
 * host, Modo loop and Comprimir contexto ticked; a repo ticket with none of them. Bondificar
 * is on for both.
 */
export function kindDefaults(hub, usableAzure) {
  return {
    bondify: true,
    docker: Boolean(hub),
    host_browser: Boolean(hub),
    azure_login: Boolean(hub && usableAzure),
    loop: Boolean(hub),
    compress_context: Boolean(hub),
  };
}

/**
 * «Nuevo hub»: where its repo can be created, filtered by what is typed: the person's GitHub
 * user, their organizations and the Azure organization's projects. A GitHub organization
 * typed by hand that is not in the list comes last, to be checked (`typed`).
 */
export function ownerOptions(targets, q = "") {
  const all = [];
  const gh = targets?.github;
  const az = targets?.azure;
  if (gh?.login) all.push({ key: `gh:${gh.login}`, host: "github", kind: "user", owner: gh.login, label: gh.login });
  for (const o of gh?.orgs ?? []) all.push({ key: `gh:${o}`, host: "github", kind: "org", owner: o, label: o });
  for (const p of az?.projects ?? []) all.push({ key: `az:${p}`, host: "azure", kind: "project", project: p, label: p, org: az.org_url });
  const typed = String(q ?? "").trim();
  const ql = typed.toLowerCase();
  const list = ql ? all.filter((x) => x.label.toLowerCase().includes(ql)) : all;
  if (gh && /^[A-Za-z0-9-]{1,39}$/.test(typed) && !all.some((x) => x.host === "github" && x.label.toLowerCase() === ql)) {
    list.push({ key: `gh?:${typed}`, host: "github", kind: "typed", owner: typed, label: typed });
  }
  return list;
}

/** The hub's name from its repo: the last part of «owner/repo» or of the URL, if it is a valid name. */
export function hubNameFromRepo(labelOrUrl) {
  const last = String(labelOrUrl ?? "").replace(/\.git$/, "").replace(/\/+$/, "").split("/").pop() ?? "";
  const name = decodeURIComponent(last).replace(/[^A-Za-z0-9_.-]+/g, "-").replace(/^[^A-Za-z0-9]+/, "");
  return HUB_NAME_RE.test(name) ? name : "";
}

/**
 * «Qué va a pasar» of «Nuevo hub», in plain sentences: `lines` (what will be done), `warnings`
 * (worth a look, not blocking) and `blockers` (what keeps «Crear hub» off). `s` is the dialog:
 * { pick: null | { kind: "create", owner: <ownerOptions item>|null, ownerCheck?: { state, error } , private }
 *        | { kind: "existing", url, label, empty: true|false|null|undefined, error },
 *   name, hubBase, align, repos: [{ label, base, branches (null = loading), noDevelop, otherHubs, branchError }] }.
 */
export function hubPlan(s) {
  const lines = [];
  const warnings = [];
  const blockers = [];
  const name = String(s?.name ?? "").trim();
  const pick = s?.pick ?? null;
  const short = (label) => String(label ?? "").split("/").pop();
  if (!pick) {
    blockers.push("Elige el repo del hub, o crea uno nuevo.");
  } else if (pick.kind === "create") {
    if (!HUB_NAME_RE.test(name)) blockers.push("El nombre del hub: letras, números, «-», «_» o «.», sin espacios.");
    const o = pick.owner;
    if (!o) blockers.push("Elige dónde crear el repo del hub.");
    else if (o.kind === "typed" && pick.ownerCheck?.state !== "ok") {
      blockers.push(pick.ownerCheck?.state === "bad" ? pick.ownerCheck.error : `Comprobando la organización «${o.owner}»…`);
    } else if (o.host === "azure") {
      lines.push(`Se crea el repo ${name || "…"} en el proyecto ${o.project} de Azure DevOps.`);
    } else {
      lines.push(`Se crea el repo ${o.owner}/${name || "…"} en GitHub (${pick.private === false ? "público" : "privado"}).`);
    }
    if (o?.kind === "typed" && pick.ownerCheck?.state === "ok" && pick.ownerCheck.note) warnings.push(pick.ownerCheck.note);
  } else {
    if (!HUB_NAME_RE.test(name)) blockers.push("El nombre del hub: letras, números, «-», «_» o «.», sin espacios.");
    if (pick.empty === false) blockers.push(`${pick.label} tiene commits: elige un repo vacío o crea uno nuevo.`);
    else if (pick.empty === undefined) blockers.push(`Comprobando si ${pick.label} está vacío…`);
    else {
      if (pick.empty === null) warnings.push(`No sé si ${pick.label} está vacío${pick.error ? ` (${pick.error})` : ""}: si tiene commits, la creación se parará.`);
      lines.push(`Se usa el repo ${pick.label}${pick.empty ? " (vacío)" : ""}.`);
    }
  }
  lines.push(s?.hubBase === "develop"
    ? "El hub trabaja en develop: su primer commit va a main y se suben main y develop."
    : "El hub trabaja en main.");
  const repos = Array.isArray(s?.repos) ? s.repos : [];
  if (repos.length === 0) {
    lines.push("Sin repos por ahora: se añaden después desde un run o con bond hub add.");
  } else {
    const loading = repos.filter((r) => r.branches === null);
    if (loading.length) blockers.push(`Leyendo las ramas de ${loading.map((r) => short(r.label)).join(", ")}…`);
    lines.push(`Repos y su rama base: ${repos.map((r) => `${short(r.label)} → ${r.base}`).join(", ")}.`);
    for (const r of repos) {
      if (r.branchError) warnings.push(`${short(r.label)}: no pude leer sus ramas (${r.branchError}); entra en ${r.base}.`);
      else if (r.noDevelop && r.base !== "develop") warnings.push(`${short(r.label)}: no tiene develop; entra en ${r.base}.`);
      for (const o of r.otherHubs ?? []) {
        if (r.branches !== null && o.base !== r.base) warnings.push(`${short(r.label)}: en el hub ${o.hub} usa ${o.base}; las PR de cada hub irán a su base.`);
      }
    }
    lines.push(s?.align === false
      ? "Sin PR de config de bond: cada run la prepara él mismo, con un aviso."
      : "A los repos que aún no tienen bond se les abre una PR con su config hacia su base (si otro hub ya la abrió, se reutiliza).");
  }
  return { lines, warnings, blockers };
}

const HUB_JOB_STEPS = [
  { key: "repo", label: "Crear el repo", re: /^Creando el repo/ },
  { key: "box", label: "Preparar", re: /^Preparando/ },
  { key: "hub", label: "Montar el hub", re: /^Creando el (hub|catálogo)/ },
  { key: "push", label: "Subir", re: /^Subiendo/ },
  { key: "prs", label: "PR de config", re: /^Abriendo la PR/ },
];

/** The job as a list of steps (done, doing, todo, failed); «Crear el repo» only when it creates one. */
export function hubJobSteps(job) {
  if (!job) return [];
  const log = Array.isArray(job.log) ? job.log : [];
  const seen = (st) => log.some((l) => st.re.test(l)) || st.re.test(String(job.step ?? ""));
  const steps = HUB_JOB_STEPS.filter((st) => st.key !== "repo" || job.created_repo || seen(st))
    .filter((st) => st.key !== "prs" || seen(st) || (job.prs ?? []).length > 0);
  let current = -1;
  steps.forEach((st, i) => { if (seen(st)) current = i; });
  return steps.map((st, i) => ({
    key: st.key,
    label: st.key === "hub" && job.kind === "catalog" ? "Montar el catálogo" : st.label,
    state: job.state === "done" ? "done"
      : i < current ? "done"
      : i === current ? (job.state === "failed" ? "failed" : "doing")
      : "todo",
  }));
}

/**
 * «Comprimir contexto (headroom)» applies only with pi as the ticket's agent and pi providers of
 * its own (OpenAI-style, API key). `status` is GET /settings/headroom (null while loading).
 * Returns whether it applies and, if not, why (for the disabled row).
 */
export function compressApplies(agent, status) {
  if (agent !== "pi") return { applies: false, why: `Solo para pi con un modelo propio. ${agent} va con login de suscripción: tiene el MCP de headroom y rtk, nunca el proxy (riesgo para la cuenta).` };
  if (!status) return { applies: false, why: "Comprobando los proveedores de pi…" };
  if (!status.configured) return { applies: false, why: "pi no está configurado (Ajustes → Agentes)." };
  if (!status.providers?.length) return { applies: false, why: "pi no tiene proveedores propios con clave de API (un servidor compatible con OpenAI): no hay nada que comprimir con el proxy." };
  return { applies: true, why: null };
}

/**
 * «Nuevo catálogo»: its «Qué va a pasar» (the repo part is the hub's: same rules and blockers)
 * and what it does: bond catalog create, a commit on main, the push; then how to use it.
 */
export function catalogPlan(s) {
  const hub = hubPlan({ ...s, hubBase: "main", repos: [] });
  const repoLines = hub.lines.filter((l) => l.startsWith("Se crea el repo") || l.startsWith("Se usa el repo"));
  return {
    lines: [
      ...repoLines,
      "Se prepara como catálogo de bond: catalog.toml y las carpetas skills/, commands/ y mcps/, cada una con un README que explica cómo añadir lo suyo.",
      "Se sube la rama main.",
      "Para usarlo en un repo: bond catalog add <url del catálogo> (o desde el agente del repo).",
    ],
    warnings: hub.warnings,
    blockers: hub.blockers.map((b) => b.replace("el repo del hub", "el repo del catálogo").replace("El nombre del hub", "El nombre del catálogo")),
  };
}

/** The POST /catalogs body: the hub's form without its flow and repos. */
export function catalogCreateBody(f) {
  const res = hubCreateBody({ ...f, base: "main", repos: [], align: false });
  if (!res.body) return res;
  const { name, target } = res.body;
  return { body: { name, target } };
}

/** Format an active agent budget cooldown for «Nuevo ticket» and «Lanzar run», or null if expired. */
export function cooldownNotice(agent, cooldown, now = Date.now()) {
  if (!cooldown?.until) return null;
  const ms = Date.parse(cooldown.until);
  if (!Number.isFinite(ms) || ms <= now) return null;
  const d = new Date(ms);
  const hhmm = d.toLocaleTimeString("es-ES", { hour: "2-digit", minute: "2-digit" });
  const sameDay = d.toDateString() === new Date(now).toDateString();
  const when = sameDay ? hhmm : `${d.toLocaleDateString("es-ES", { day: "numeric", month: "short" })} a las ${hhmm}`;
  return {
    chip: `congelado · ${hhmm}`,
    when,
    message: `${agent || "Este agente"} tiene el presupuesto congelado hasta ${sameDay ? `las ${hhmm}` : `el ${when}`} (si lo lanzas ahora quedará en espera hasta entonces, o elige otro agente).`,
  };
}
