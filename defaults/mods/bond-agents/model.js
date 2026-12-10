// bond-agents: model for the right-hand Agents panel (P7 Ampliación / criterion 8).
// Shows per run what the live table showed: agents, repo, state, commits, files,
// fetched from GET /api/v1/runs/:id/team-status.

export const POLL_MS = 3000;
export const SELECTED_RUN_KEY = "bond.selected_run";
export const SELECTED_TICKET_KEY = "bond.selected_ticket";
export const REFRESH_KEY = "bond.refresh";

export const LIVE_STATES = ["running", "waiting", "verifying", "blocked", "finished", "pr_ready"];

/**
 * Texts: this file is pure (tests import it), so the functions that show text take `tr`
 * (herdr's `t`, passed by main.js) and give its texts; without it they give the keys.
 */
const keyOnly = (key) => key;

/** Icons and label keys (bond-agents.<key>) for the states reported by bond team status. */
export const STATE_STYLES = {
  trabajando: { icon: "🔄", key: "state.working", tone: "working" },
  bloqueado: { icon: "⛔", key: "state.blocked", tone: "blocked" },
  "sin commitear": { icon: "✏️", key: "state.uncommitted", tone: "warn" },
  lista: { icon: "📦", key: "state.ready", tone: "ok" },
  integrada: { icon: "✅", key: "state.merged", tone: "dim" },
  "sin commits": { icon: "—", key: "state.no_commits", tone: "dim" },
  "en espera": { icon: "⏳", key: "state.waiting", tone: "blocked" },
  waiting: { icon: "⏳", key: "state.waiting", tone: "blocked" },
  "idle-waiting": { icon: "⏳", key: "state.waiting", tone: "blocked" },
  working: { icon: "🔄", key: "state.working", tone: "working" },
  blocked: { icon: "⛔", key: "state.blocked", tone: "blocked" },
  arrancando: { icon: "🚀", key: "state.starting", tone: "working" },
  live: { icon: "⚡", key: "state.live", tone: "working" },
  idle: { icon: "💤", key: "state.idle", tone: "dim" },
  "sin estado": { icon: "•", key: "state.none", tone: "dim" },
};

/** { icon, label, tone, key }: an unknown state shows as it came. */
export function stateInfo(state, tr = keyOnly) {
  const s = STATE_STYLES[state];
  if (s) return { ...s, label: tr(`bond-agents.${s.key}`) };
  return { icon: "•", key: null, label: state || tr("bond-agents.state.unknown"), tone: "dim" };
}

export function formatAhead(ahead) {
  if (typeof ahead !== "number" || ahead <= 0) return "-";
  return `+${ahead}`;
}

export function formatFiles(files) {
  if (!Array.isArray(files) || files.length === 0) return "-";
  return String(files.length);
}

export function repoDisplayName(row, ticket) {
  if (row?.agent?.name === "hub leader" || row?.path === "/workspace/hub" || row?.repo === "orquestador") {
    return row?.repo || "orquestador";
  }
  if (row?.repo && row.repo !== ".") return String(row.repo);
  if (ticket?.title) return String(ticket.title);
  return "-";
}

// C7 (plan bond-app-agentes-modos-view P2): only coding agents count as agents in the
// panel. A program is the one hc detected for the terminal (`agent` / `program.key`),
// falling back to the terminal's name. Dev servers and shells (npm, node, zsh...) are
// not agents: they get no row, no count in "N activos" and no block in PANELES.
export const CODING_AGENTS = [
  "bond", "pi", "antigravity", "agy", "claude", "codex", "copilot", "opencode",
  "gemini", "aider", "amp", "goose", "qwen", "crush", "cursor", "kiro", "droid",
];
export const NON_AGENT_PROGRAMS = [
  "npm", "npx", "pnpm", "yarn", "bun", "bunx", "deno", "node", "nodejs", "vite",
  "zsh", "bash", "sh", "dash", "fish", "nu", "pwsh", "shell", "python", "python3",
  "uv", "make", "cargo", "go", "docker", "tail", "less", "watch", "nvim", "vim",
];
const LEADER_NAMES = ["gru", "agent", "hub leader", "hub-leader", "leader", "orquestador"];

function programTokens(program) {
  const raw = String(program ?? "").trim().toLowerCase();
  if (!raw) return [];
  const base = raw.split(/[\\/]/).pop() ?? raw;
  return base.split(/[^a-z0-9]+/).filter(Boolean);
}

/** True if the detected program name is a known coding agent (claude-code, dev-agy-1, pi). */
export function isCodingAgentProgram(program) {
  const tokens = programTokens(program);
  if (tokens.length === 0) return false;
  if (NON_AGENT_PROGRAMS.includes(tokens[0])) return false;
  return tokens.some((t) => CODING_AGENTS.includes(t));
}

/**
 * True if a terminal of a run (from /runs/:id/terminals or herdr terminals()) is a coding
 * agent. The run's orchestrator terminal (/t1 or a leader name) always is. A bare address
 * string carries no program, so it is kept (callers filter objects before planning).
 */
export function isAgentTerminal(term) {
  if (!term) return false;
  if (typeof term === "string") return true;
  const addr = String(term.address ?? term.terminal ?? "");
  if (addr.endsWith("/t1") || LEADER_NAMES.includes(String(term.name ?? ""))) return true;
  const program = term.agent || term.program?.key || term.name;
  return isCodingAgentProgram(program);
}

/**
 * The run's agent terminals for the tab/panel planners. A hub run starts its leader (gru)
 * as a later terminal, and the board may have opened the run's space before it, making the
 * plain shell of the "bond-init" tab the machine's /t1: with a terminal named as leader,
 * a shell is not an agent even at /t1 (it used to take the leader's place and gru, sharing
 * its tab, was parked as surplus). Without one, /t1 is the leader as always.
 */
export function runAgentAddrs(terms) {
  const list = (terms ?? []).filter(isAgentTerminal);
  const named = list.some((t) => typeof t === "object" && ["gru", "hub leader", "hub-leader", "leader", "orquestador"].includes(String(t?.name ?? "")));
  const shell = (t) => typeof t === "object" && !LEADER_NAMES.includes(String(t?.name ?? "")) && !isCodingAgentProgram(t?.agent || t?.program?.key || t?.name);
  return orderLeaderFirst(list.filter((t) => !(named && shell(t))).map((t) => (typeof t === "string" ? t : t.address)))
    .sort((a, b) => Number(!isNamedLeader(list, a)) - Number(!isNamedLeader(list, b)));
}

function isNamedLeader(list, addr) {
  const t = list.find((x) => typeof x === "object" && x.address === addr);
  return Boolean(t) && ["gru", "hub leader", "hub-leader", "leader", "orquestador"].includes(String(t.name ?? ""));
}

/** Team-status row filter (C7): leader rows and rows without a program stay; a row whose
 * detected program (agent.kind) is not a coding agent (e.g. npm in a hub) goes. */
export function isAgentRow(row) {
  const agent = row?.agent ?? {};
  const pane = String(agent.pane ?? row?.pane ?? "");
  if (pane.endsWith("/t1") || row?.repo === "orquestador" || row?.path === "/workspace/hub") return true;
  if (LEADER_NAMES.includes(String(agent.name ?? ""))) return true;
  if (!agent.kind) return true;
  return isCodingAgentProgram(agent.kind);
}

/**
 * bond-app's icons (icons/<name>.svg in its home) for the coding agents, and whether each is a
 * one-color glyph to tint (`currentColor`) or a picture with its own colors. Used when herdr
 * has not detected the terminal's program (its `program.icon` wins).
 */
const AGENT_ICONS = {
  // pi's icon is plain white: tinted like copilot and opencode so it shows on the light theme.
  pi: true, antigravity: false, claude: false, codex: false, crush: false, gemini: false,
  copilot: true, opencode: true,
};
const ICON_ALIASES = { agy: "antigravity", "claude-code": "claude", "github-copilot": "copilot", "gemini-cli": "gemini" };

/** The icon of an agent row: herdr's program for its terminal, else the agent kind's icon.
 *  { icon, tint } or null (then the row shows initials). */
export function agentIcon(program, kind) {
  if (program?.icon) return { icon: program.icon, tint: Boolean(program.tint) };
  const k = String(kind ?? "").trim().toLowerCase();
  const name = ICON_ALIASES[k] ?? k;
  return Object.prototype.hasOwnProperty.call(AGENT_ICONS, name) ? { icon: `icons/${name}.svg`, tint: AGENT_ICONS[name] } : null;
}

/** The terminal's own name to show before its program («gru · pi», «kevin · antigravity»):
 *  gru, a minion or any given name; not hc's generic `agent` nor `tN`, nor the program again. */
export function terminalName(term) {
  const name = String(term?.name ?? "").trim();
  if (!name || name === "agent" || /^t\d+$/.test(name)) return null;
  const kind = String(term?.agent ?? term?.program?.key ?? "").trim();
  return name === kind ? null : name;
}

/**
 * Builds the display list of run sections for the agents panel.
 * Shows ONLY the selected card's run/ticket; when none is selected, returns empty array
 * (so the panel can prompt the user to select a card).
 * @param {Array} runs - List of runs from /runs
 * @param {Array} tickets - List of tickets from /tickets
 * @param {string|null} selectedRunId - Run ID selected in the board (shared)
 * @param {Record<string, Array>} teamStatusByRun - Map of runId -> team status rows
 * @param {string|null} [selectedTicketId] - Ticket ID selected in the board (shared)
 * @param {Record<string, Array>} [terminalsByRun] - Map of runId -> live terminals from /runs/:id/terminals (P4)
 * @param {Function} [tr] - herdr's t, for the texts (state labels, fallback names)
 */
export function buildAgentsSections(runs, tickets, selectedRunId, teamStatusByRun, selectedTicketId, terminalsByRun, tr = keyOnly) {
  if (!selectedRunId && !selectedTicketId) {
    return [];
  }

  const ticketMap = new Map((tickets || []).map((t) => [t.id, t]));

  let targetRun = null;
  if (selectedRunId) {
    targetRun = (runs || []).find((r) => r.id === selectedRunId) || null;
  }
  if (!targetRun && selectedTicketId) {
    targetRun = (runs || []).find((r) => r.ticket_id === selectedTicketId) || null;
  }

  if (targetRun) {
    const ticket = ticketMap.get(targetRun.ticket_id) || null;
    let rows = teamStatusByRun?.[targetRun.id] ? teamStatusByRun[targetRun.id].filter(isAgentRow) : [];

    // Fallback if rows is empty (e.g. while API request is in flight)
    if (rows.length === 0) {
      let state = "sin estado";
      let status = "sin estado";
      let question = undefined;
      if (targetRun.state === "queued" || targetRun.state === "ready") {
        state = "arrancando";
        status = "arrancando";
      } else if (targetRun.state === "waiting") {
        state = "en espera";
        status = "en espera";
        question = targetRun.failure_reason || undefined;
      } else if (targetRun.state === "running") {
        state = "arrancando";
        status = "arrancando";
      } else if (targetRun.state === "finished") {
        state = "lista";
        status = "finished";
      } else if (targetRun.state === "failed") {
        state = "bloqueado";
        status = "failed";
      }
      rows = [{
        branch: ticket?.target_branch || "",
        path: ticket?.mode === "hub" ? "/workspace/hub" : "/workspace/repo",
        repo: "orquestador",
        state,
        ahead: 0,
        files: [],
        dirty: 0,
        integrated: false,
        agent: {
          name: ticket?.mode === "hub" ? "hub leader" : (ticket?.agent || "pi"),
          kind: ticket?.agent || "pi",
          status,
          question,
          pane: targetRun.hc_terminal || (targetRun.hc_machine ? `${targetRun.hc_machine}/t1` : null),
        },
      }];
    }

    // P4: Merge delegate terminals reported by GET /runs/:id/terminals
    const runTerminals = terminalsByRun?.[targetRun.id];
    if (Array.isArray(runTerminals) && runTerminals.length > 0) {
      const knownPanes = new Set(
        rows.map((r) => r?.agent?.pane || r?.pane).filter(Boolean)
      );
      if (targetRun.hc_terminal) knownPanes.add(targetRun.hc_terminal);
      if (targetRun.hc_machine) knownPanes.add(`${targetRun.hc_machine}/t1`);

      const liveTerminals = runTerminals.filter((t) => {
        if (t.exit_code !== null && t.exit_code !== undefined) return false;
        if (t.state && t.state !== "live") return false;
        return isAgentTerminal(t); // C7: dev servers and shells are not agents
      });

      for (const term of liveTerminals) {
        const addr = term.address;
        const isLeader = addr?.endsWith('/t1') || term.name === 'gru' || term.name === 'agent' || term.name === 'hub leader';
        if (isLeader) {
          if (rows[0]) {
            rows[0].agent = rows[0].agent || {};
            if (!rows[0].agent.pane || rows[0].agent.pane.endsWith('/t1')) {
              rows[0].agent.pane = addr;
            }
            if (term.status && (!rows[0].agent.status || rows[0].agent.status === 'sin estado')) {
              rows[0].agent.status = term.status;
            }
            rows[0].minion = rows[0].minion || terminalName(term);
          }
          knownPanes.add(addr);
          continue;
        }

        if (knownPanes.has(addr)) {
          continue;
        }

        const agentName = term.agent || term.name || tr("bond-agents.role.delegate");
        const where = term.where || term.cwd || "/workspace/repo";
        const status = term.status || term.state || "working";
        rows.push({
          branch: ticket?.target_branch || "",
          path: where,
          where,
          repo: where,
          state: typeof status === "string" ? status : (status?.state || "trabajando"),
          ahead: 0,
          files: [],
          dirty: 0,
          integrated: false,
          isDelegate: true,
          minion: terminalName(term),
          agent: {
            name: agentName,
            kind: agentName,
            status,
            pane: addr,
          },
        });
        knownPanes.add(addr);
      }
    }

    return [{
      run: targetRun,
      ticket,
      isSelected: true,
      title: ticket?.title || targetRun.id,
      state: targetRun.state,
      rows: rows.map((r) => {
        const agent = r?.agent || {};
        const stateKey = agent.status === "idle-waiting" || agent.status === "en espera" || r?.state === "en espera"
          ? "en espera"
          : (r?.state || agent.status || "desconocido");
        const agentStatus = agent.status === "idle-waiting" ? "en espera" : (agent.status || r?.state || "desconocido");
        return {
          ...r,
          agentName: agent.name || agent.kind || tr("bond-agents.agent.fallback"),
          agentStatus,
          pane: agent.pane ?? r.pane ?? null,
          question: agent.question ?? null,
          aheadLabel: formatAhead(r?.ahead),
          filesLabel: formatFiles(r?.files),
          repoLabel: r.isDelegate ? (r.where || r.path || tr("bond-agents.role.delegate")) : repoDisplayName(r, ticket),
          where: r.where || r.path || null,
          style: stateInfo(typeof stateKey === "string" ? stateKey : stateKey?.state, tr),
        };
      }),
    }];
  }

  if (selectedTicketId) {
    const ticket = ticketMap.get(selectedTicketId) || null;
    if (ticket) {
      return [{
        run: null,
        ticket,
        isSelected: true,
        title: ticket.title || ticket.id,
        state: ticket.status || "ready",
        rows: [],
      }];
    }
  }

  return [];
}

// --- Plan bond-app-pestanas-paneles P1: each live run in its own space (E1), a
// desired-vs-actual reconciler for PESTAÑAS (E3) and hiding without killing (E4). ---

/** Addresses the person hid (terminal.park): they stay out until «Sincronizar». Shared
 *  with bond-tabs, which hides from the tab bar. */
export const HIDDEN_KEY = "bond.agents.hidden";
/** Name of the first tab `space.new` makes (with a shell nobody asked for): closed once the
 *  run's orchestrator has its own tab in the space. */
export const INIT_TAB = "bond-init";

/**
 * What the run's first tab (INIT_TAB) runs: a note saying the run is being prepared (an
 * analysed hub can take minutes before gru starts), then a shell. The tab closes on its own
 * once the run's leader has its own (initTabToClose). Same text in bond-board.
 */
export const INIT_ARGV = ["sh", "-c", [
  "printf '\\n  bond-app · preparando el run\\n\\n'",
  "printf '  Se clona el código y, en un hub, un agente de solo lectura revisa si al hub le falta\\n'",
  "printf '  algo para la historia (hasta 5 minutos). Después arranca gru, el agente principal,\\n'",
  "printf '  y esta pestaña se cierra sola. El estado está en el panel Agentes.\\n\\n'",
  "exec sh",
].join("; ")];

/** "bond-run-x/t3" -> "bond-run-x"; null for a terminal of this computer. */
export function machineOf(addr) {
  const s = String(addr ?? "");
  const i = s.indexOf("/");
  return i > 0 ? s.slice(0, i) : null;
}

/** The run's hc machine: hc_machine, else the machine of its terminal. */
export function runMachine(run) {
  return run?.hc_machine || machineOf(run?.hc_terminal) || null;
}

const termIndex = (addr) => {
  const m = /\/t(\d+)$/.exec(String(addr ?? ""));
  return m ? Number(m[1]) : Number.MAX_SAFE_INTEGER;
};

/** The orchestrator (/t1) first, then the rest by terminal number, without duplicates. */
export function orderLeaderFirst(addrs) {
  return [...new Set((addrs ?? []).filter(Boolean))].sort((a, b) => termIndex(a) - termIndex(b) || (a < b ? -1 : a > b ? 1 : 0));
}

/** The hidden list from shared, as a Set (anything else: empty). */
export function readHidden(value) {
  return new Set(Array.isArray(value) ? value.filter((a) => typeof a === "string" && a) : []);
}

/** Hidden addresses of `machine` that are no longer live are forgotten; other machines' stay. */
export function pruneHidden(hidden, machine, liveAddrs) {
  const live = new Set(liveAddrs ?? []);
  return [...readHidden([...(hidden ?? [])])].filter((a) => machineOf(a) !== machine || live.has(a)).sort();
}

/** Agents per PANELES tab (E2): the orchestrator and up to 3 delegates. */
export const MAX_PANELS = 4;

/** Agent panes of `machine`: [{tab, terminal}] whose terminal is one of `agentAddrs`. */
function agentPanesOf(machine, agentAddrs, paneList) {
  const agents = new Set((agentAddrs ?? []).filter((a) => machineOf(a) === machine));
  return (paneList ?? []).filter((p) => p && p.terminal && agents.has(p.terminal));
}

/**
 * PESTAÑAS (E3): what to keep and park so the run's space shows one tab per live agent,
 * the orchestrator first, minus the hidden ones. Only agent terminals of the run's machine
 * are touched: a shell the person opened in the space is never parked.
 * An agent sharing a tab with another one (the PANELES grid) is parked this pass and given
 * its own tab on the next: park + keep of the same terminal in one pass is not reliable
 * (spike 2026-11-23). `terminal.keep` only lands in the shown space and fails on another
 * machine's, so nothing is kept unless the run's space is shown (`canKeep`).
 * `paneList`: panes() as [{tab, terminal}].
 */
export function planTabs({ machine, agentAddrs = [], paneList = [], hidden = [], canKeep = false } = {}) {
  if (!machine) return { keep: [], park: [] };
  const hid = readHidden([...hidden]);
  const agents = orderLeaderFirst(agentAddrs.filter((a) => machineOf(a) === machine));
  const panes = agentPanesOf(machine, agents, paneList);
  const shown = new Set(panes.map((p) => p.terminal));
  const byTab = new Map();
  for (const p of panes) byTab.set(p.tab, [...(byTab.get(p.tab) ?? []), p.terminal]);
  const extras = new Set();
  for (const list of byTab.values()) for (const a of orderLeaderFirst(list).slice(1)) extras.add(a);
  const park = agents.filter((a) => shown.has(a) && (hid.has(a) || extras.has(a)));
  const keep = canKeep ? agents.filter((a) => !hid.has(a) && !shown.has(a)) : [];
  return { keep, park };
}

/**
 * PANELES (E2): the run's agents (orchestrator first, minus hidden, at most MAX_PANELS)
 * as native splits of the tab of the first of them (the base). When that tab already holds
 * exactly them, nothing changes. Otherwise, in two passes: first `park` the strays (the
 * other agents of the grid wherever they show, and any other agent in the base's tab), then,
 * with the base alone, `build` the rest around it. The base is never parked: a space whose
 * every tab goes is closed by bond-app, and the run would vanish from the window.
 * Agents beyond MAX_PANELS are left as they are (one opened as a tab with «Sincronizar»
 * stays). Nothing is touched while another space is shown (`canKeep` false), except
 * parking hidden agents.
 * @returns {{ park: string[], build: string[], baseShown: boolean }}
 */
export function planPanels({ machine, agentAddrs = [], paneList = [], hidden = [], canKeep = false } = {}) {
  const none = (park = []) => ({ park, build: [], baseShown: false });
  if (!machine) return none();
  const hid = readHidden([...hidden]);
  const agents = orderLeaderFirst(agentAddrs.filter((a) => machineOf(a) === machine));
  const panes = agentPanesOf(machine, agents, paneList);
  const hiddenShown = [...new Set(panes.filter((p) => hid.has(p.terminal)).map((p) => p.terminal))];
  const want = agents.filter((a) => !hid.has(a)).slice(0, MAX_PANELS);
  if (!want.length) return none(hiddenShown);
  const base = want[0];
  const baseTab = panes.find((p) => p.terminal === base)?.tab ?? null;
  const inGrid = baseTab ? panes.filter((p) => p.tab === baseTab && !hid.has(p.terminal)).map((p) => p.terminal) : [];
  const same = baseTab && inGrid.length === want.length && want.every((a) => inGrid.includes(a));
  if (same || !canKeep) return none(hiddenShown);
  const wantSet = new Set(want);
  const stray = [...new Set(panes
    .filter((p) => p.terminal !== base && (wantSet.has(p.terminal) || p.tab === baseTab || hid.has(p.terminal)))
    .map((p) => p.terminal))];
  if (stray.length) return none(orderLeaderFirst(stray));
  return { park: [], build: want, baseShown: Boolean(baseTab) };
}

/** The commands that build a PANELES grid (2x2 at most) around the base `build[0]`:
 *  [command, args] pairs; the base gets its tab first unless it already shows. */
export function panelBuildSteps(build, baseShown = false) {
  const [a, b, c, d] = build ?? [];
  if (!a) return [];
  const steps = baseShown ? [] : [["terminal.keep", { terminal: a, place: "tab" }]];
  if (b) steps.push(["pane.focus", { terminal: a }], ["terminal.keep", { terminal: b, place: "right" }]);
  if (c) steps.push(["pane.focus", { terminal: a }], ["terminal.keep", { terminal: c, place: "down" }]);
  if (d) steps.push(["pane.focus", { terminal: b }], ["terminal.keep", { terminal: d, place: "down" }]);
  steps.push(["pane.focus", { terminal: a }]);
  return steps;
}

/**
 * The run's space when its machine has more than one. The board may open the run's space
 * (a bond-init shell) while the hub is still being analysed, and bond then starts gru in a
 * space of its own (labels herdr.space/herdr.tab from the container): the run's space is the
 * one showing its agents, the leader's first; else the shown one, else the first.
 */
export function runSpaceOf(spaceList, paneList, machine, agentAddrs = []) {
  const mine = (spaceList ?? []).filter((s) => s && s.machine === machine);
  if (mine.length <= 1) return mine[0] ?? null;
  const spaceOfTab = new Map();
  for (const sp of mine) for (const t of sp.tabs ?? []) spaceOfTab.set(t.id, sp);
  for (const addr of agentAddrs ?? []) {
    const pane = (paneList ?? []).find((p) => p && p.terminal === addr && spaceOfTab.has(p.tab));
    if (pane) return spaceOfTab.get(pane.tab);
  }
  return mine.find((sp) => sp.active) ?? mine[0];
}

/**
 * Other spaces of the run's machine holding only the bond-init shell, once the run's space
 * shows an agent: they are left over from opening the run early, and can be closed.
 */
export function strayInitSpaces(spaceList, paneList, machine, runSpace, agentAddrs = []) {
  if (!runSpace) return [];
  const agents = new Set(agentAddrs ?? []);
  const showsAgent = (sp) => {
    const tabs = new Set((sp.tabs ?? []).map((t) => t.id));
    return (paneList ?? []).some((p) => p && agents.has(p.terminal) && tabs.has(p.tab));
  };
  if (!showsAgent(runSpace)) return [];
  return (spaceList ?? [])
    .filter((sp) => sp && sp.machine === machine && sp.id !== runSpace.id)
    .filter((sp) => (sp.tabs ?? []).length > 0 && sp.tabs.every((t) => t.name === INIT_TAB) && !showsAgent(sp))
    .map((sp) => sp.id);
}

/**
 * The INIT_TAB of the run's space to close once the orchestrator shows in another tab of
 * that space (its shell was made by space.new, not by the person), else null. Never a tab
 * that holds an agent: tab.close ends every terminal in it.
 * `space`: a SpaceInfo; `paneList`: panes() ({tab, terminal}); `agentAddrs`: live agents.
 */
export function initTabToClose(space, paneList, machine, agentAddrs = [], leader = null) {
  if (!space || !machine || space.machine !== machine) return null;
  const init = (space.tabs ?? []).find((t) => t.name === INIT_TAB);
  if (!init) return null;
  const agents = new Set(agentAddrs ?? []);
  if ((paneList ?? []).some((p) => p.tab === init.id && agents.has(p.terminal))) return null;
  const tabIds = new Set((space.tabs ?? []).filter((t) => t.id !== init.id).map((t) => t.id));
  // The run's leader (gru in a hub run, else /t1) has its own tab: bond-init can go.
  const isLeader = (addr) => (leader ? addr === leader : termIndex(addr) === 1);
  const leaderShown = (paneList ?? []).some((p) => tabIds.has(p.tab) && isLeader(p.terminal) && machineOf(p.terminal) === machine);
  return leaderShown ? init.id : null;
}

// --- Dockerless in a host folder (host_path): the run has no machine of its own. ---
// Its agent is a terminal of this computer's core (a bare address, «t3»). Its space is a
// space of this computer (machine null) made for it: never one of the person's own spaces.

/** A run whose agent is a terminal of this computer without a run machine (host_path). */
export function isLocalRun(run) {
  return !runMachine(run) && Boolean(run?.hc_terminal);
}

/**
 * The space of a local run: the space of this computer showing one of its agents
 * (`showsAgent`), else the one made for it (named as the run, holding only the INIT_TAB
 * shell), else null.
 * @returns {{ space: object, showsAgent: boolean } | null}
 */
export function localRunSpaceOf(spaceList, paneList, agentAddrs = [], title = "") {
  const local = (spaceList ?? []).filter((sp) => sp && !sp.machine);
  const agents = new Set(agentAddrs ?? []);
  for (const sp of local) {
    const tabs = new Set((sp.tabs ?? []).map((t) => t.id));
    if ((paneList ?? []).some((p) => p && agents.has(p.terminal) && tabs.has(p.tab))) return { space: sp, showsAgent: true };
  }
  const made = local.find((sp) => sp.name === title && (sp.tabs ?? []).length > 0 && sp.tabs.every((t) => t.name === INIT_TAB));
  return made ? { space: made, showsAgent: false } : null;
}

/**
 * The space.new arguments of a local run's space: on this computer (machine ""), always.
 * A mod's space.new without a machine lands on the shown space's machine, and with a
 * container run shown the space went there, was never found and was made again each pass.
 */
export function localRunSpaceArgs(title) {
  return { machine: "", name: title, tab: INIT_TAB, argv: INIT_ARGV };
}

/**
 * Shared record of the space each local run got: { [runId]: { id?, at } }. `at` is when it
 * was made (no id yet) or last seen; `id` is the space once found. Kept by bond-agents and
 * bond-board (same shape there): the space is known by its id after that, whatever its name
 * or tabs become, and a space made but not yet seen is not made again for a while.
 */
export const LOCAL_SPACES_KEY = "bond.local_run_spaces";
/** How long a space made for a run but not yet seen holds off making another. */
export const LOCAL_SPACE_RETRY_MS = 60_000;
const LOCAL_SPACE_KEEP_MS = 7 * 24 * 3600_000;

/** The record from shared storage, with anything malformed dropped. */
export function readLocalSpaces(value) {
  const out = {};
  if (!value || typeof value !== "object" || Array.isArray(value)) return out;
  for (const [run, rec] of Object.entries(value)) {
    if (!rec || typeof rec !== "object" || !Number.isFinite(rec.at)) continue;
    out[run] = typeof rec.id === "string" && rec.id ? { id: rec.id, at: rec.at } : { at: rec.at };
  }
  return out;
}

/** The record with `run` set to `rec`, and entries older than a week dropped. */
export function rememberLocalSpace(records, run, rec, now) {
  const out = {};
  for (const [k, v] of Object.entries(records ?? {})) {
    if (k !== run && now - v.at < LOCAL_SPACE_KEEP_MS) out[k] = v;
  }
  out[run] = rec;
  return out;
}

/**
 * What to do for a local run's space: { space, showsAgent } when it has one (the recorded
 * id first, else localRunSpaceOf), "make" when it has none, "wait" when one was made less
 * than LOCAL_SPACE_RETRY_MS ago and is not seen yet (never one space per refresh).
 */
export function localRunSpacePlan(rec, spaceList, paneList, agentAddrs = [], title = "", now = Date.now()) {
  const local = (spaceList ?? []).filter((sp) => sp && !sp.machine);
  const agents = new Set(agentAddrs ?? []);
  const known = rec?.id ? local.find((sp) => sp.id === rec.id) : null;
  if (known) {
    const tabs = new Set((known.tabs ?? []).map((t) => t.id));
    return { space: known, showsAgent: (paneList ?? []).some((p) => p && agents.has(p.terminal) && tabs.has(p.tab)) };
  }
  const found = localRunSpaceOf(spaceList, paneList, agentAddrs, title);
  if (found) return found;
  if (rec && !rec.id && now - rec.at < LOCAL_SPACE_RETRY_MS) return "wait";
  return "make";
}

/** The INIT_TAB of a local run's space once one of its agents shows in another tab, else null. */
export function localInitTabToClose(space, paneList, agentAddrs = []) {
  if (!space || space.machine) return null;
  const init = (space.tabs ?? []).find((t) => t.name === INIT_TAB);
  if (!init) return null;
  const agents = new Set(agentAddrs ?? []);
  const others = new Set((space.tabs ?? []).filter((t) => t.id !== init.id).map((t) => t.id));
  if ((paneList ?? []).some((p) => p && p.tab === init.id && agents.has(p.terminal))) return null;
  return (paneList ?? []).some((p) => p && others.has(p.tab) && agents.has(p.terminal)) ? init.id : null;
}

// --- Panel Agentes, lista compacta (2026-11-23): one row per agent, no nested cards. ---

/** Is this row the run's orchestrator (gru / the hub leader)? */
export function isLeaderRow(row) {
  // A delegate (another agent's terminal in the run, e.g. gru's kevin) is never the leader,
  // even working at the hub's root.
  if (row?.isDelegate) return false;
  const pane = String(row?.pane ?? row?.agent?.pane ?? "");
  return row?.repo === "orquestador" || row?.repoLabel === "orquestador" || row?.agent?.name === "hub leader"
    || row?.path === "/workspace/hub" || pane.endsWith("/t1");
}

/** The row's name: its terminal's (gru, a minion), else its program's. */
export function rowName(row, tr = keyOnly) {
  return String(row?.minion || row?.agentName || tr("bond-agents.agent.fallback"));
}

/** Short program names for the role line (the command people type). */
const KIND_SHORT = { antigravity: "agy", "claude-code": "claude", "github-copilot": "copilot", "gemini-cli": "gemini" };

/** «agy · orquestador», «pi · delegado», «claude · web» (a hub worker shows its repo). */
export function rowRole(row, tr = keyOnly) {
  const raw = String(row?.agentName || row?.agent?.kind || tr("bond-agents.agent.fallback"));
  const kind = KIND_SHORT[raw.toLowerCase()] ?? raw;
  const role = isLeaderRow(row) ? tr("bond-agents.role.leader") : row?.isDelegate ? tr("bond-agents.role.delegate") : String(row?.repoLabel || "worker");
  return `${kind} · ${role}`;
}

/** «3 commits · 5 ficheros», or null when there is nothing to say (no empty dashes). */
export function rowStats(row, tr = keyOnly) {
  const ahead = Number(row?.ahead) || 0;
  const files = Array.isArray(row?.files) ? row.files.length : Number(row?.files) || 0;
  const dirty = Number(row?.dirty) || 0;
  const parts = [];
  if (ahead > 0) parts.push(tr("bond-agents.stats.commits", { count: ahead }));
  if (files > 0 || dirty > 0) parts.push(tr("bond-agents.stats.files", { count: files || dirty }));
  return parts.length ? parts.join(" · ") : null;
}

const GENERIC_WAIT = /^\s*esperando respuesta\s*:?/i;

/**
 * The one attention notice of a run: the first row that waits for the person (a question,
 * or a waiting state), as { row, name, text }; `text` is the question itself, or null when
 * it only says «Esperando respuesta: x» (the title already says who). Null when none waits.
 */
export function attentionOf(rows, runReason = null, tr = keyOnly) {
  // The run's own reason (failure_reason of a waiting run) is the question when no row has one.
  const fallback = runReason == null ? "" : String(runReason);
  for (const row of rows ?? []) {
    const q = row?.question ?? (isLeaderRow(row) && fallback ? fallback : null);
    const text = q == null ? "" : typeof q === "object" ? String(q.text ?? "") : String(q);
    const waiting = row?.style?.tone === "blocked" || /espera|blocked|bloque/i.test(String(row?.agentStatus ?? ""));
    if (text.trim() || waiting) {
      return { row, name: rowName(row, tr), text: text.trim() && !GENERIC_WAIT.test(text) ? text.trim() : null };
    }
  }
  return null;
}


// ---- issue #3: «Relanzar con resumen» ----

/** Why an agent is relaunched: the chip's text key and the text the run records (and the
 *  handoff says; the orchestrator's words, not translated). */
export const RELAUNCH_REASONS = [
  { id: "contexto", key: "bond-agents.relaunch.reason.context", text: "contexto lleno (la compactación falló)" },
  { id: "presupuesto", key: "bond-agents.relaunch.reason.budget", text: "presupuesto agotado" },
  { id: "rinde", key: "bond-agents.relaunch.reason.model", text: "el modelo no rinde" },
  { id: "otro", key: "bond-agents.relaunch.reason.other", text: "relanzado a mano" },
];

const reasonText = (id) => (RELAUNCH_REASONS.find((r) => r.id === id) ?? RELAUNCH_REASONS[RELAUNCH_REASONS.length - 1]).text;

/** The API path for one agent's relaunch; with agent/reason, the preview's query. */
export function relaunchPath(runId, name, agent = null, reason = null) {
  const base = `/runs/${encodeURIComponent(String(runId))}/agents/${encodeURIComponent(String(name))}/relaunch`;
  const q = [];
  if (agent) q.push(`agent=${encodeURIComponent(agent)}`);
  if (reason) q.push(`reason=${encodeURIComponent(reasonText(reason))}`);
  return q.length ? `${base}?${q.join("&")}` : base;
}

/** The POST body: the model only for pi and only when given; the handoff as shown. */
export function relaunchBody({ agent, model, reason, handoff }) {
  const body = { agent, reason: reasonText(reason) };
  const m = String(model ?? "").trim();
  if (agent === "pi" && m) body.model = m;
  const h = String(handoff ?? "");
  if (h.trim()) body.handoff = h;
  return body;
}

const AGENT_NAME_RE = /^[a-z][a-z0-9_-]{0,31}$/;

/**
 * The terminal name to relaunch for a panel row: the live terminal's name, else a closed agent
 * at that address (NAV-4588: the dead gru still shows as the run's «pi» row from team-status),
 * else gru when the row is the run's main terminal. null when none is a valid name.
 */
export function relaunchNameOf(row, terminals, closed, run) {
  const pane = row?.pane;
  const live = (terminals ?? []).find((x) => x.address === pane)?.name;
  const dead = (closed ?? []).find((x) => x.address === pane)?.name;
  const main = pane && run?.hc_terminal === pane ? "gru" : null;
  for (const candidate of [live, dead, row?.minion, main]) {
    const name = String(candidate ?? "").trim();
    if (AGENT_NAME_RE.test(name)) return name;
  }
  return null;
}

/** Closed agents whose terminal is not already a row of the panel. */
export function closedNotShown(closed, rows) {
  const panes = new Set((rows ?? []).map((r) => r?.pane).filter(Boolean));
  return (closed ?? []).filter((c) => !panes.has(c.address));
}

/**
 * The attention notice points at a terminal that has closed (the machine restarted under the
 * run, the tab was ended): the name to relaunch it with — the closed agent's own — or null
 * when the row's terminal is alive or unknown (there the notice offers «Responder», which
 * would only fail on a terminal that is not running).
 */
export function closedAttentionName(row, closed, terminals, run) {
  const pane = row?.pane;
  if (!pane) return null;
  const dead = (closed ?? []).find((c) => c.address === pane);
  if (!dead) return null;
  return relaunchNameOf(row, terminals, closed, run) ?? (String(dead.name ?? "").trim() || null);
}

/**
 * Issue #3 P3: the stuck agent a run's waiting reason names («gru: contexto lleno…»,
 * «kevin: presupuesto agotado…», as the orchestrator writes it), with the dialog's reason id.
 */
export function stuckAgentOf(reason) {
  const text = String(reason ?? "");
  const m = /^([a-z][a-z0-9_-]{0,31}): (contexto lleno|presupuesto agotado)/.exec(text);
  if (!m) return null;
  const budget = m[2] === "presupuesto agotado";
  // P4: when the budget comes back (as the screen said it), and whether a resume is set.
  const resets = budget ? (/se restablece a las ([^()]+?)\s*[()]/.exec(text)?.[1] ?? null) : null;
  return { name: m[1], reason: budget ? "presupuesto" : "contexto", resets, scheduled: /Se reanudará a las/.test(text) };
}

/** P4: the API path that schedules «Reanudar al restablecerse» for one agent. */
export function resumePath(runId, name) {
  return `/runs/${encodeURIComponent(String(runId))}/agents/${encodeURIComponent(String(name))}/resume`;
}

// ---- LOOP P3 (issue #2): the run's loop strip ----

/**
 * What the Agents panel shows of a run's loop: null when the ticket has no loop; else a label
 * («Loop · iteración 3 de 10») and the actions the person can take now.
 */
export function loopStripOf(run, ticket, tr = keyOnly) {
  const loop = ticket?.loop;
  if (!run || !loop?.enabled) return null;
  // The limit chosen at «Iniciar loop» (run.loop_config) wins over the ticket's.
  const cfg = run.loop_config;
  const max = cfg && cfg.max_iterations !== undefined ? cfg.max_iterations : (loop.max_iterations ?? null);
  const n = Number(run.loop_iteration ?? 0);
  // bond-agents.loop.<state>, or .<state>_unlimited without a limit.
  const label = (state) => tr(`bond-agents.loop.${state}${max === null ? "_unlimited" : ""}`, { iteration: n, max });
  const live = run.state === "running" || run.state === "waiting";
  switch (run.loop_state ?? null) {
    case null:
      return { label: label("not_started"), tone: "dim", actions: live ? ["start"] : [], max };
    case "running":
      return { label: label("running"), tone: "working", actions: ["message", "pause", "stop"], max };
    case "finishing":
      return { label: label("finishing"), tone: "working", actions: ["message", "stop"], max };
    case "paused":
      return { label: label("paused"), tone: "waiting", actions: ["message", "resume", "stop"], max };
    case "finished":
      // A finished loop can start again while the run lives (a negative evaluation leaves it
      // waiting for the person; the orchestrator restarts the loop from there).
      return { label: tr("bond-agents.loop.finished", { count: n }), tone: "dim", actions: live ? ["start"] : [], max };
    case "stopped":
      return { label: tr("bond-agents.loop.stopped", { count: n }), tone: "blocked", actions: live ? ["start"] : [], max };
    default:
      return null;
  }
}

/** The label key of each loop action, and its API path. */
export const LOOP_ACTIONS = {
  start: "bond-agents.loop.action.start", message: "bond-agents.loop.action.message",
  pause: "bond-agents.loop.action.pause", resume: "bond-agents.loop.action.resume", stop: "bond-agents.loop.action.stop",
};
export const loopActionPath = (runId, action) => `/runs/${encodeURIComponent(String(runId))}/loop/${action}`;

/** The longest instructions or message the orchestrator takes (LOOP_TEXT_MAX). */
export const LOOP_TEXT_MAX = 2000;

/**
 * «Iniciar loop» dialog → the request body, or the error to show. `maxText` is the iterations
 * field; `unlimited` the «sin límite» box.
 */
export function loopStartBody({ plan, instructions, maxText, unlimited }, tr = keyOnly) {
  // plan "" (or null): the plan is the ticket's story.
  const text = String(instructions ?? "").trim();
  if (text.length > LOOP_TEXT_MAX) return { error: tr("bond-agents.loop.error.instructions_long", { max: LOOP_TEXT_MAX, length: text.length }) };
  let max = null;
  if (!unlimited) {
    max = Number(String(maxText ?? "").trim());
    if (!Number.isInteger(max) || max < 1 || max > 1000) return { error: tr("bond-agents.loop.error.iterations") };
  }
  return { body: { plan: plan || "", instructions: text, max_iterations: max } };
}

/** «Mensaje a gru» → the request body, or the error to show. */
export function loopMessageBody(textIn, tr = keyOnly) {
  const text = String(textIn ?? "").trim();
  if (!text) return { error: tr("bond-agents.loop.error.message_empty") };
  if (text.length > LOOP_TEXT_MAX) return { error: tr("bond-agents.loop.error.message_long", { max: LOOP_TEXT_MAX, length: text.length }) };
  return { body: { text } };
}

/**
 * The hub analysis of a run as warnings: null when there is nothing to say (ready, no
 * warnings). `blocking`: the run is stopped by the gaps; else they are notices (the person
 * went on without them, or bond hub check warnings). The detail goes in a dialog.
 */
const HUB_OPINION_GAPS = new Set(["missing_repo", "agent_not_ready"]);

export function analysisWarnings(run, ticket, tr = keyOnly) {
  const a = run?.hub_analysis || ticket?.analysis;
  if (!a || typeof a !== "object") return null;
  const gaps = (Array.isArray(a.gaps) ? a.gaps : []).map((g) => ({
    id: String(g?.id ?? ""),
    repo: g?.repo ? String(g.repo) : null,
    message: String(g?.message || g?.id || tr("bond-agents.analysis.gap_fallback")),
    fixable: Boolean(g?.fix || g?.fixable),
  }));
  const warnings = (Array.isArray(a.warnings) ? a.warnings : []).map((w) => String(w));
  const summary = a.summary ?? a.agent_summary ?? null;
  const ready = a.status === "ready";
  const blocking = !ready && gaps.length > 0 && Boolean(run) && ["analyzing", "blocked"].includes(run.state);
  const count = gaps.length + warnings.length;
  if (count === 0) return null;
  const parts = [];
  if (gaps.length) parts.push(tr(blocking ? "bond-agents.analysis.gaps" : "bond-agents.analysis.gaps_skipped", { count: gaps.length }));
  if (warnings.length) parts.push(tr("bond-agents.analysis.warnings", { count: warnings.length }));
  const fixable = gaps.filter((g) => g.fixable).length;
  const canApprove = Boolean(run && run.state === "blocked" && run.failure_reason === "hub_incomplete" && fixable > 0);
  const canProceed = Boolean(
    run && run.state === "blocked" && run.failure_reason === "hub_incomplete" &&
    gaps.length > 0 && a.gaps.every((g) => HUB_OPINION_GAPS.has(g?.kind))
  );
  return { blocking, canApprove, canProceed, runId: run?.id ?? null, count, label: tr("bond-agents.analysis.label", { details: parts.join(" · ") }), gaps, warnings, summary: summary ? String(summary) : null, checkedAt: a.checked_at ?? null };
}

/**
 * While the run has no agents yet: what bond-app is doing and for how long («m:ss»), so a
 * hub analysis (minutes) does not look like a hung run. Null once the run is past it.
 * The start is the run's last change (updated_at): the analysis changes nothing while it runs.
 */
export function preparingNotice(run, now = Date.now(), tr = keyOnly) {
  if (!run) return null;
  const since = Date.parse(run.updated_at ?? run.started_at ?? run.created_at ?? "");
  const secs = Number.isFinite(since) ? Math.max(0, Math.floor((now - since) / 1000)) : null;
  const clock = secs === null ? "" : ` · ${Math.floor(secs / 60)}:${String(secs % 60).padStart(2, "0")}`;
  if (run.state === "queued") {
    return { title: tr("bond-agents.preparing.queued.title", { clock }), detail: tr("bond-agents.preparing.queued.detail") };
  }
  if (run.state === "analyzing") {
    return { title: tr("bond-agents.preparing.analyzing.title", { clock }), detail: tr("bond-agents.preparing.analyzing.detail") };
  }
  return null;
}

/** Format an active agent budget cooldown for «Relanzar con resumen», or null if expired. */
export function cooldownNotice(agent, cooldown, now = Date.now(), tr = keyOnly) {
  if (!cooldown?.until) return null;
  const ms = Date.parse(cooldown.until);
  if (!Number.isFinite(ms) || ms <= now) return null;
  const d = new Date(ms);
  // The language's date format (bond-agents.cooldown.locale: "es-ES", "en-GB"); without tr, Spanish.
  const loc = tr === keyOnly ? "es-ES" : tr("bond-agents.cooldown.locale");
  const time = d.toLocaleTimeString(loc, { hour: "2-digit", minute: "2-digit" });
  const date = d.toLocaleDateString(loc, { day: "numeric", month: "short" });
  const day = d.toDateString() === new Date(now).toDateString() ? "today" : "later";
  const vars = { agent: agent || tr("bond-agents.cooldown.this_agent"), time, date };
  return {
    chip: tr("bond-agents.cooldown.chip", vars),
    when: tr(`bond-agents.cooldown.when_${day}`, vars),
    message: tr(`bond-agents.cooldown.message_${day}`, vars),
  };
}
