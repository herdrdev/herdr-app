// bond-agents: the bond layout's right-hand Agents panel (P7 Ampliación / criterion 8).
// Shows per run what the live table showed: agents, repo, state, commits, files,
// fetched from GET /api/v1/runs/:id/team-status within the container.
import { View, div, svg, image } from "gpui-kit";
import { v_flex, h_flex, TextareaState, Textarea, InputState, Input } from "gpui-base";
import { theme, run, shared, setShared, panes, spaces, terminals, props, openOverlay, closeOverlay, notify, t as tr } from "herdr";
import { api } from "./api.js";
import { UI, stateColor } from "./brand.js";
import { RELAUNCH_REASONS, relaunchPath, relaunchBody, relaunchNameOf, closedNotShown, closedAttentionName, stuckAgentOf, resumePath, loopStripOf, LOOP_ACTIONS, loopActionPath, loopStartBody, loopMessageBody, LOOP_TEXT_MAX, analysisWarnings, preparingNotice, cooldownNotice, POLL_MS, SELECTED_RUN_KEY, SELECTED_TICKET_KEY, REFRESH_KEY, LIVE_STATES, buildAgentsSections, isAgentTerminal, runAgentAddrs, HIDDEN_KEY, INIT_TAB, INIT_ARGV, agentIcon, isLeaderRow, rowName, rowRole, rowStats, attentionOf, machineOf, runMachine, readHidden, pruneHidden, planTabs, planPanels, panelBuildSteps, initTabToClose, runSpaceOf, strayInitSpaces, isLocalRun, localRunSpaceArgs, localInitTabToClose, LOCAL_SPACES_KEY, readLocalSpaces, rememberLocalSpace, localRunSpacePlan } from "./model.js";

// Per-run view mode, shared: { runId: true } for PANELES (E2: one tab of the run's space
// split in up to MAX_PANELS agents); absent is PESTAÑAS (one tab per agent). The layout
// file is never rewritten: both modes are native spaces, tabs and splits.
const PANELS_KEY = "bond.agents.panels";

/** A run's state in the board's words (the session header and the cards say the same):
 *  the key bond-agents.run_state.<state>. */
const RUN_STATES = ["ready", "queued", "analyzing", "running", "verifying", "waiting", "blocked", "finished", "pr_ready", "failed", "error"];

export default class BondAgents extends View {
  init(_props, cx) {
    // Issue #3: this mod also opens as the agent's right-click menu and the
    // «Relanzar con resumen» dialog (props.view); the panel is the default.
    const p = props() ?? {};
    this.view = p.view ?? "panel";
    this.handle = cx.focus_handle();
    if (this.view === "agent-menu" || this.view === "analysis") return;
    if (this.view === "relaunch") {
      this.initRelaunch(p, cx);
      return;
    }
    if (this.view === "loop-start" || this.view === "loop-message") {
      this.initLoopDialog(p, cx);
      return;
    }
    this.closedByRun = {};
    this.runs = [];
    this.tickets = [];
    this.teamStatusByRun = {};
    this.terminalsByRun = {};
    this.loadError = null;
    this.selectedRunId = shared(SELECTED_RUN_KEY) ?? null;
    this.selectedTicketId = shared(SELECTED_TICKET_KEY) ?? null;
    this.seenRefresh = shared(REFRESH_KEY) ?? null;

    this.refresh(cx);
    cx.timer.every(POLL_MS, (cx) => this.refresh(cx));
    cx.timer.every(1000, (cx) => {
      const selectedRun = shared(SELECTED_RUN_KEY) ?? null;
      const selectedTicket = shared(SELECTED_TICKET_KEY) ?? null;
      const marker = shared(REFRESH_KEY) ?? null;
      let dirty = false;
      if (selectedRun !== this.selectedRunId) {
        this.selectedRunId = selectedRun;
        dirty = true;
      }
      if (selectedTicket !== this.selectedTicketId) {
        this.selectedTicketId = selectedTicket;
        dirty = true;
      }
      if (marker !== this.seenRefresh) {
        this.seenRefresh = marker;
        dirty = true;
      }
      if (dirty) this.refresh(cx);
    });
  }

  refresh(cx) {
    cx.spawn(async (cx) => {
      try {
        const [runs, tickets] = await Promise.all([
          api("/runs"),
          api("/tickets"),
        ]);
        this.runs = runs ?? [];
        this.tickets = tickets ?? [];
        this.loadError = null;

        // Fetch team status and terminals only for the selected run
        const statusMap = {};
        const terminalsMap = {};
        const closedMap = {};
        const targetRun = this.selectedRunId
          ? this.runs.find((r) => r.id === this.selectedRunId)
          : (this.selectedTicketId ? this.runs.find((r) => r.ticket_id === this.selectedTicketId) : null);

        if (targetRun) {
          try {
            const [statusRes, termRes, closedRes] = await Promise.allSettled([
              api(`/runs/${targetRun.id}/team-status`),
              api(`/runs/${targetRun.id}/terminals`),
              api(`/runs/${targetRun.id}/closed-agents`),
            ]);
            if (closedRes.status === "fulfilled" && Array.isArray(closedRes.value)) {
              closedMap[targetRun.id] = closedRes.value;
            }
            if (statusRes.status === "fulfilled" && Array.isArray(statusRes.value)) {
              statusMap[targetRun.id] = statusRes.value;
            }
            if (termRes.status === "fulfilled" && Array.isArray(termRes.value)) {
              terminalsMap[targetRun.id] = termRes.value;
            }
          } catch {
            // Graceful fallback if endpoints are unavailable
          }
        }

        this.teamStatusByRun = statusMap;
        this.terminalsByRun = terminalsMap;
        this.closedByRun = closedMap;

        // C1: Reconcile view mode idempotently on EVERY refresh
        await this.reconcileView();
      } catch (e) {
        this.loadError = String(e?.message ?? e);
      }
      cx.notify();
    });
  }

  isRunLive(run) {
    if (!run || typeof run !== "object") return false;
    const state = String(run.state || "").toLowerCase();
    return ["running", "waiting", "verifying", "blocked", "analyzing"].includes(state);
  }

  selectedRun() {
    return this.selectedRunId
      ? this.runs.find((r) => r.id === this.selectedRunId)
      : (this.selectedTicketId ? this.runs.find((r) => r.ticket_id === this.selectedTicketId) : null);
  }

  runTitle(run) {
    const ticket = this.tickets.find((t) => t.id === run?.ticket_id);
    return String(ticket?.title || run?.id || "run");
  }

  /** E4: the hidden list, with the dead terminals of `machine` forgotten (saved if it changed). */
  syncHidden(machine, liveAddrs) {
    const current = shared(HIDDEN_KEY);
    const next = pruneHidden(readHidden(current), machine, liveAddrs);
    if (JSON.stringify([...readHidden(current)].sort()) !== JSON.stringify(next)) setShared(HIDDEN_KEY, next);
    return new Set(next);
  }

  setHidden(addr, hide) {
    const set = readHidden(shared(HIDDEN_KEY));
    if (hide === set.has(addr)) return;
    if (hide) set.add(addr);
    else set.delete(addr);
    setShared(HIDDEN_KEY, [...set].sort());
  }

  /** E1: show the run's space (its machine's), making it when missing. space.new brings a
   *  shell in an INIT_TAB tab that the reconciler closes once the orchestrator has its own. */
  showRunSpace(machine, title) {
    if (!machine) return;
    const sp = runSpaceOf(spaces() ?? [], panes() ?? [], machine);
    if (sp) {
      if (!sp.active) run("space.select", { id: sp.id });
    } else {
      run("space.new", { machine, name: title, tab: INIT_TAB, argv: INIT_ARGV });
    }
  }

  /**
   * One reconciler, run on every refresh (C1, E3): the desired view (the run's live agents,
   * its mode, the hidden list) against what really shows (panes() of the run's machine).
   */
  async reconcileView() {
    try {
      const targetRun = this.selectedRun();
      // The selected run's terminals are known only if /terminals answered this refresh.
      const termsKnown = Boolean(targetRun && Array.isArray(this.terminalsByRun[targetRun.id]));
      if (!targetRun || !this.isRunLive(targetRun)) return;
      // /terminals failed this refresh: leave tabs and layout as they are (no churn).
      if (!termsKnown) return;

      const liveTerms = this.terminalsByRun[targetRun.id].filter((t) => {
        if (t.exit_code !== null && t.exit_code !== undefined) return false;
        if (t.state && t.state !== "live") return false;
        return true;
      });
      // C7: only coding agents are shown as tabs or blocks; dev servers/shells are not.
      const agentAddrs = runAgentAddrs(liveTerms);
      if (isLocalRun(targetRun)) {
        this.reconcileLocalRun(targetRun, agentAddrs);
        return;
      }
      const machine = runMachine(targetRun);
      const paneList = (panes() ?? []).filter((p) => p?.terminal && machineOf(p.terminal) === machine);
      const allSpaces = spaces() ?? [];
      const space = runSpaceOf(allSpaces, paneList, machine, agentAddrs);
      if (!space) {
        // The run is selected but its space is gone (closed, or emptied): make it again.
        this.showRunSpace(machine, this.runTitle(targetRun));
        return;
      }
      // Opened early, the run got a bond-init space and bond put gru in another: show gru's
      // space and close the leftover one (its only terminal is the bond-init shell).
      const stray = strayInitSpaces(allSpaces, paneList, machine, space, agentAddrs);
      if (stray.length > 0) {
        try {
          if (!space.active) run("space.select", { id: space.id });
          for (const id of stray) run("space.close", { id, confirmed: true });
        } catch {}
        return;
      }
      const hidden = this.syncHidden(machine, liveTerms.map((t) => t.address));

      const canKeep = Boolean(space?.active);
      const park = (list) => {
        for (const addr of list) {
          try {
            run("terminal.park", { terminal: addr });
          } catch {}
        }
      };
      if (this.isPanels(targetRun.id)) {
        // PANELES (E2): rebuilt in two passes (park now, build on a pass where none shows).
        const plan = planPanels({ machine, agentAddrs, paneList, hidden, canKeep });
        park(plan.park);
        for (const [cmd, args] of panelBuildSteps(plan.build, plan.baseShown)) {
          try {
            run(cmd, args);
          } catch {}
        }
      } else {
        const plan = planTabs({ machine, agentAddrs, paneList, hidden, canKeep });
        park(plan.park);
        for (const addr of plan.keep) {
          try {
            run("terminal.keep", { terminal: addr, place: "tab" });
          } catch {}
        }
      }
      const init = initTabToClose(space, panes() ?? [], machine, agentAddrs, agentAddrs[0] ?? null);
      if (init) {
        try {
          run("tab.close", { id: init });
        } catch {}
      }
    } catch {}
  }

  /**
   * Dockerless in a host folder: the run's agents are terminals of this computer and the run
   * gets a space of this computer made for it (never one of the person's). Each pass does one
   * step: make the space, show it, keep each agent as a tab there, close the init shell.
   */
  reconcileLocalRun(targetRun, agentAddrs) {
    const title = this.runTitle(targetRun);
    const paneList = panes() ?? [];
    const now = Date.now();
    const records = readLocalSpaces(shared(LOCAL_SPACES_KEY));
    const rec = records[targetRun.id];
    const found = localRunSpacePlan(rec, spaces() ?? [], paneList, agentAddrs, title, now);
    if (found === "wait") return;
    if (found === "make") {
      run("space.new", localRunSpaceArgs(title));
      setShared(LOCAL_SPACES_KEY, rememberLocalSpace(records, targetRun.id, { at: now }, now));
      return;
    }
    if (rec?.id !== found.space.id) {
      setShared(LOCAL_SPACES_KEY, rememberLocalSpace(records, targetRun.id, { id: found.space.id, at: now }, now));
    }
    if (!found.space.active) {
      run("space.select", { id: found.space.id });
      return;
    }
    const shown = new Set(paneList.map((p) => p?.terminal).filter(Boolean));
    const hidden = readHidden(shared(HIDDEN_KEY));
    for (const addr of agentAddrs) {
      if (shown.has(addr) || hidden.has(addr)) continue;
      try {
        run("terminal.keep", { terminal: addr, place: "tab" });
      } catch {}
    }
    const init = localInitTabToClose(found.space, panes() ?? [], agentAddrs);
    if (init) {
      try {
        run("tab.close", { id: init });
      } catch {}
    }
  }

  /** «Sincronizar Terminal»: un-hide the agent and bring it to the front, giving it a tab
   *  in its run's space when it has no pane (E4) — in PANELES too, for an agent beyond the
   *  grid; a hidden one of the grid goes back to it on the next rebuild. terminal.keep only
   *  lands in the shown space of its own machine, so that space is shown first. */
  focusAgent(row) {
    if (!row.pane) return;
    const addr = String(row.pane);
    try {
      // Dockerless in a host folder: a bare address is the run's agent on this computer.
      const target = this.selectedRun();
      if (!addr.includes("/") && isLocalRun(target)) {
        this.setHidden(addr, false);
        if ((panes() ?? []).some((p) => p?.terminal === addr)) run("pane.focus", { terminal: addr });
        else this.reconcileLocalRun(target, [addr]);
        return;
      }
      if (!addr.includes("/")) {
        run("pane.focus", { pane: addr });
        return;
      }
      this.setHidden(addr, false);
      const hasPane = (panes() ?? []).some((p) => p?.terminal === addr);
      if (!hasPane) {
        this.showRunSpace(machineOf(addr), this.runTitle(this.selectedRun()));
        run("terminal.keep", { terminal: addr, place: "tab" });
      }
      run("pane.focus", { terminal: addr });
    } catch {}
  }

  /** «Ocultar» (E4): the pane goes, the agent keeps running; back only with «Sincronizar». */
  hideAgent(row) {
    const addr = String(row?.pane ?? "");
    if (!addr.includes("/") && !isLocalRun(this.selectedRun())) return;
    this.setHidden(addr, true);
    try {
      run("terminal.park", { terminal: addr });
    } catch {}
  }

  panelModes() {
    const m = shared(PANELS_KEY);
    return m && typeof m === "object" ? m : {};
  }

  isPanels(runId) {
    return Boolean(runId && this.panelModes()[runId]);
  }

  /** PESTAÑAS <-> PANELES for one run; other runs keep their mode. */
  togglePanels(runId) {
    if (!runId) return;
    const modes = { ...this.panelModes() };
    if (modes[runId]) delete modes[runId];
    else modes[runId] = true;
    setShared(PANELS_KEY, modes);
    this.reconcileView();
  }

  /** One agent as a list row (lista compacta, 2026-11-23): its icon, name, state with a fixed
   *  width (never past the edge), «program · role», stats only when there are some. Click:
   *  its terminal; the eye button hides it (or shows it again when hidden). */
  agentRow(row, t, hidden = false, runId = null) {
    const name = rowName(row, tr);
    const leader = isLeaderRow(row);
    const slug = String(row.pane ?? name).replace(/[^a-zA-Z0-9]/g, "_");
    let program = null;
    try {
      program = row.pane ? (terminals() ?? []).find((x) => x.address === row.pane)?.program ?? null : null;
    } catch {}
    const pic = agentIcon(program, row.agent?.kind || row.agentName);
    // «en espera» in the waiting yellow (its style tone is the red `blocked`); the rest as styled.
    const tone = row.style?.key === "state.waiting" ? stateColor(t, "waiting") : (t[row.style?.tone] ?? t.dim);
    const stateLabel = String(row.style?.label ?? "—").toLowerCase();
    const stats = rowStats(row, tr);
    const remote = String(row.pane ?? "").includes("/");
    const mono = (el) => el.font_family("JetBrains Mono");

    const avatar = div().size(26).flex_none().rounded(UI.radius).bg(t.raised).border_1()
      .border_color(leader ? (t.bond_indigo ?? t.accent) : t.border)
      .flex().items_center().justify_center()
      .child(pic
        ? (pic.tint ? svg(pic.icon).size(15).text_color(t.foreground) : image(pic.icon).w(15).h(15))
        : mono(div().text_size(UI.text.tiny).font_semibold().text_color(t.muted)).child(leader ? "👑" : name.slice(0, 2).toUpperCase()));

    return h_flex().id(`agent-row-${name}-${slug}`).w_full().min_w(0).items_start().gap(8).px(6).py(6)
      .rounded(UI.radius).cursor_pointer().hover((st) => st.bg(t.hover))
      .when(hidden, (el) => el.opacity(0.6))
      .on_click(() => this.focusAgent(row))
      .on_mouse_down("right", (_e, cx) => {
        cx.stop_propagation();
        this.openAgentMenu(row, runId);
      })
      .child(avatar)
      .child(v_flex().flex_1().min_w(0).gap(1)
        .child(h_flex().w_full().min_w(0).items_center().gap(6)
          .child(mono(div().flex_1().min_w(0).truncate().text_size(UI.text.body).font_semibold().text_color(t.foreground)).child(name))
          .child(mono(h_flex().flex_none().items_center().gap(4).text_size(UI.text.tiny).text_color(tone))
            .child(div().size(6).flex_none().rounded(3).bg(tone))
            .child(div().max_w(76).truncate().child(stateLabel))))
        .child(mono(div().w_full().truncate().text_size(UI.text.tiny).text_color(t.dim)).child(rowRole(row, tr)))
        .when(Boolean(stats), (el) => el.child(mono(div().w_full().truncate().text_size(UI.text.tiny).text_color(t.muted)).child(stats))))
      .when(remote, (el) => el.child(
        div().id(`agent-${hidden ? "show" : "hide"}-${slug}`).flex_none().p(3).rounded(4).text_color(t.dim)
          .hover((st) => st.bg(t.raised).text_color(t.foreground))
          .tooltip(hidden ? tr("bond-agents.row.show") : tr("bond-agents.row.hide"))
          .on_click((_e, cx) => {
            cx.stop_propagation();
            if (hidden) this.focusAgent(row);
            else this.hideAgent(row);
          })
          .child(svg(`mods/bond-agents/${hidden ? "eye" : "eye-off"}.svg`).size(14))));
  }

  /** The run: title (two lines at most), branch and state, the PESTAÑAS | PANELES switch,
   *  one attention notice when an agent waits for the person, then the agents and the
   *  hidden ones apart. */
  renderSection(s, t) {
    const color = stateColor(t, s.state) ?? t.foreground;
    const waitColor = stateColor(t, "waiting");
    const title = String(s.title ?? s.run?.id ?? s.ticket?.id ?? "Run");
    const stateText = RUN_STATES.includes(s.state) ? tr(`bond-agents.run_state.${s.state}`) : String(s.state ?? "").toUpperCase();
    const hiddenSet = readHidden(shared(HIDDEN_KEY));
    const isHidden = (r) => String(r.pane ?? "").includes("/") && hiddenSet.has(String(r.pane));
    const shown = s.rows.filter((r) => !isHidden(r));
    const hiddenRows = s.rows.filter(isHidden);
    // Closed agents not already shown as a row (a dead gru still shows as its run's agent).
    const closed = closedNotShown(this.closedByRun?.[s.run?.id], s.rows);
    const att = attentionOf(shown, s.state === "waiting" ? s.run?.failure_reason : null, tr);
    const stuck = s.state === "waiting" && s.run ? stuckAgentOf(s.run.failure_reason) : null;
    // The notice points at a closed terminal (a restart, an ended tab): the action is to
    // relaunch the agent from a handoff, not to answer a terminal that is not running.
    const attRelaunch = closedAttentionName(att?.row, this.closedByRun?.[s.run?.id], this.terminalsByRun?.[s.run?.id], s.run);
    const loop = loopStripOf(s.run, s.ticket, tr);
    const warn = analysisWarnings(s.run, s.ticket, tr);
    const preparing = preparingNotice(s.run, Date.now(), tr);
    const panels = Boolean(s.run && this.isPanels(s.run.id));
    const mono = (el) => el.font_family("JetBrains Mono");
    const divider = () => div().w_full().h(1).bg(t.border);

    const seg = (id, label, on) => mono(div().id(id).flex_1().py(3).rounded(UI.radius).flex().justify_center()
      .text_size(UI.text.tiny).font_semibold().cursor_pointer()
      .bg(on ? t.surface : t.raised).text_color(on ? t.foreground : t.dim)
      .border_1().border_color(on ? t.border : t.raised)
      .hover((st) => st.text_color(t.foreground))
      .on_click(() => {
        if (!on && s.run) this.togglePanels(s.run.id);
      }))
      .child(label);

    return v_flex().id(`agents-section-${s.run?.id ?? s.ticket?.id ?? "run"}`).w_full().min_w(0).gap(8)
      // Run header: the title and branch are in the session header beside it; here only the
      // run's state (its title as tooltip) and the PESTAÑAS | PANELES switch.
      .child(v_flex().w_full().min_w(0).gap(5)
        .child(h_flex().id("agents-run-state").w_full().min_w(0).items_center().gap(6).tooltip(title)
          .child(mono(div().flex_1().min_w(0).truncate().text_size(UI.text.tiny).text_color(t.dim)).child("Run"))
          .child(mono(h_flex().flex_none().items_center().gap(4).text_size(UI.text.tiny).font_semibold().text_color(color))
            .child(div().size(6).rounded(3).bg(color))
            .child(stateText)))
        .when(Boolean(s.run), (el) => el.child(h_flex().w_full().p(2).gap(2).rounded(UI.radius).bg(t.raised).border_1().border_color(t.border)
          .child(seg("agents-mode-tabs", tr("bond-agents.mode.tabs"), !panels))
          .child(seg("agents-mode-panels", tr("bond-agents.mode.panels"), panels)))))
      // LOOP P3: the loop's state and the person's actions on it.
      .when(Boolean(loop), (el) => el.child(h_flex().id("agents-loop").w_full().min_w(0).items_center().gap(8).px(8).py(6)
        .rounded(UI.radius).bg(t.popover).border_1().border_color(t.border)
        .child(div().size(6).flex_none().rounded(3).bg(loop.tone === "dim" ? t.dim : stateColor(t, loop.tone)))
        .child(mono(div().flex_1().min_w(0).truncate().text_size(UI.text.tiny).font_semibold().text_color(t.foreground)).child(loop.label))
        .children(loop.actions.map((a) => mono(div().id(`agents-loop-${a}`).flex_none().text_size(UI.text.tiny).font_semibold()
          .text_color(a === "stop" ? t.blocked : t.accent).cursor_pointer().hover((st) => st.text_color(t.foreground))
          .on_click((_e, cx) => this.loopAction(s.run.id, a, cx, { max: loop.max, title }))).child(tr(LOOP_ACTIONS[a]))))))
      // One attention notice
      .when(Boolean(att), (el) => el.child(v_flex().w_full().p(8).gap(4).rounded(UI.radius).bg(t.popover).border_1().border_color(waitColor)
        .child(h_flex().items_center().gap(6)
          .child(div().size(7).rounded(4).flex_none().bg(waitColor))
          .child(div().flex_1().min_w(0).truncate().text_size(UI.text.small).font_semibold().font_family(UI.fontSans).text_color(waitColor).child(tr("bond-agents.attention.title", { name: att.name }))))
        .when(Boolean(att.text), (sub) => sub.child(div().text_size(UI.text.small).font_family(UI.fontSans).text_color(t.foreground).child(`«${att.text}»`)))
        .when(Boolean(att.row?.pane) || Boolean(stuck) || Boolean(attRelaunch), (sub) => sub.child(h_flex().justify_end().gap(12)
          // Issue #3 P3: a stuck agent (full context, exhausted budget) is relaunched, not answered.
          // P4: a budget stop with a known reset time can wait for it, with the same agent.
          .when(Boolean(stuck?.resets) && !stuck?.scheduled && !attRelaunch, (row) => row.child(mono(div().id("agents-resume").text_size(UI.text.tiny).font_semibold().text_color(t.accent).cursor_pointer()
            .hover((st) => st.text_color(t.foreground)).on_click((_e, cx) => this.scheduleResume(s.run.id, stuck.name, cx))).child(tr("bond-agents.attention.resume", { time: stuck.resets }))))
          .when(Boolean(stuck) && !attRelaunch, (row) => row.child(mono(div().id("agents-relaunch").text_size(UI.text.tiny).font_semibold().text_color(t.accent).cursor_pointer()
            .hover((st) => st.text_color(t.foreground)).on_click(() => this.openRelaunch(s.run.id, stuck.name, stuck.reason))).child(tr("bond-agents.attention.relaunch"))))
          // The terminal behind the notice has closed: relaunching it (with its handoff) is the
          // way back; «Responder» could only fail on a terminal that is not running.
          .when(Boolean(attRelaunch), (row) => row.child(mono(div().id("agents-relaunch-closed").text_size(UI.text.tiny).font_semibold().text_color(t.accent).cursor_pointer()
            .hover((st) => st.text_color(t.foreground)).on_click(() => this.openRelaunch(s.run.id, attRelaunch))).child(tr("bond-agents.attention.relaunch"))))
          .when(Boolean(att.row?.pane) && !attRelaunch, (row) => row.child(mono(div().id("agents-answer").text_size(UI.text.tiny).font_semibold().text_color(t.accent).cursor_pointer()
            .hover((st) => st.text_color(t.foreground)).on_click(() => this.focusAgent(att.row))).child(tr("bond-agents.attention.answer"))))))))
      // Why it failed, when nobody is waiting (a waiting run says it in the notice)
      .when(!att && Boolean(s.run?.failure_reason), (el) => el.child(h_flex().w_full().min_w(0).gap(4).items_center()
        .child(mono(div().flex_none().text_size(UI.text.tiny).font_semibold().text_color(color)).child(tr("bond-agents.section.reason")))
        .child(mono(div().flex_1().min_w(0).truncate().text_size(UI.text.tiny).text_color(t.foreground)).child(String(s.run.failure_reason)))))
      // The hub analysis as one warnings line; «Ver» opens the detail in a dialog.
      .when(Boolean(warn), (el) => el.child(h_flex().id("agents-analysis").w_full().min_w(0).items_center().gap(8).px(8).py(6)
        .rounded(UI.radius).bg(t.popover).border_1().border_color(warn.blocking ? t.blocked : t.border)
        .cursor_pointer().hover((st) => st.bg(t.hover)).on_click(() => this.openAnalysis(warn, title))
        .child(mono(div().flex_none().text_size(UI.text.tiny).text_color(warn.blocking ? t.blocked : stateColor(t, "waiting"))).child("⚠"))
        .child(mono(div().flex_1().min_w(0).truncate().text_size(UI.text.tiny).font_semibold().text_color(warn.blocking ? t.blocked : t.foreground)).child(warn.label))
        .child(mono(div().flex_none().text_size(UI.text.tiny).font_semibold().text_color(t.accent)).child(tr("bond-agents.analysis.view")))))
      .child(divider())
      // Before the agents start (container, hub analysis): say what is going on and for how long.
      .when(s.rows.length === 0 && Boolean(preparing), (el) => el.child(v_flex().id("agents-preparing").w_full().p(8).gap(4)
        .rounded(UI.radius).bg(t.popover).border_1().border_color(stateColor(t, "working"))
        .child(h_flex().items_center().gap(6)
          .child(div().size(6).rounded(3).bg(stateColor(t, "working")))
          .child(mono(div().text_size(UI.text.tiny).font_semibold().text_color(t.foreground)).child(preparing.title)))
        .child(div().text_size(UI.text.tiny).font_family(UI.fontSans).text_color(t.dim).child(preparing.detail))))
      .when(s.rows.length === 0 && !preparing, (el) => el.child(mono(div().p(6).text_size(UI.text.small).text_color(t.dim)).child(tr("bond-agents.section.no_team"))))
      .when(shown.length > 0, (el) => el.child(v_flex().w_full().gap(2).children(shown.map((r) => this.agentRow(r, t, false, s.run?.id)))))
      .when(hiddenRows.length > 0, (el) => el
        .child(divider())
        .child(mono(div().px(6).text_size(UI.text.tiny).font_semibold().text_color(t.dim)).child(tr("bond-agents.section.hidden", { count: hiddenRows.length })))
        .child(v_flex().w_full().gap(2).children(hiddenRows.map((r) => this.agentRow(r, t, true, s.run?.id)))))
      // Issue #3: agents that ended and were not replaced (NAV-4588's gru): relaunch them.
      .when(closed.length > 0, (el) => el
        .child(divider())
        .child(mono(div().px(6).text_size(UI.text.tiny).font_semibold().text_color(t.dim)).child(tr("bond-agents.section.closed", { count: closed.length })))
        .child(v_flex().w_full().gap(2).children(closed.map((c) => this.closedRow(c, s.run.id, t)))));
  }

  /** A closed agent: its name and «cerrado»; a click or right-click relaunches it. */
  closedRow(c, runId, t) {
    const mono = (el) => el.font_family("JetBrains Mono");
    const open = (cx) => {
      cx?.stop_propagation?.();
      this.openRelaunch(runId, c.name);
    };
    return h_flex().id(`agent-closed-${c.name}`).w_full().min_w(0).items_center().gap(8).px(6).py(5)
      .rounded(UI.radius).cursor_pointer().opacity(0.7).hover((st) => st.bg(t.hover).opacity(1))
      .tooltip(tr("bond-agents.relaunch.menu"))
      .on_click((_e, cx) => open(cx))
      .on_mouse_down("right", (_e, cx) => open(cx))
      .child(mono(div().flex_1().min_w(0).truncate().text_size(UI.text.body).font_semibold().text_color(t.muted)).child(c.name))
      .child(mono(div().flex_none().text_size(UI.text.tiny).text_color(t.dim)).child(tr("bond-agents.closed.relaunch")));
  }

  // ---- issue #3: «Relanzar con resumen» ----

  /** The terminal name of a row (what the API relaunches): from the run's terminals. */
  terminalNameOf(row, runId) {
    return relaunchNameOf(row, this.terminalsByRun?.[runId], this.closedByRun?.[runId], this.runs?.find((r) => r.id === runId));
  }

  openAgentMenu(row, runId) {
    const name = this.terminalNameOf(row, runId);
    if (!runId || !name) {
      notify({ title: tr("bond-agents.menu.none.title"), body: tr("bond-agents.menu.none.body"), level: "info" });
      return;
    }
    openOverlay({ mod: "bond-agents", kind: "popup", width: 250, props: { view: "agent-menu", runId, name } });
  }

  /** LOOP P3: start, pause, resume or stop the run's loop. Start and «Mensaje a gru» open a dialog. */
  loopAction(runId, action, cx, ctx = {}) {
    if (action === "start" || action === "message") {
      openOverlay({ mod: "bond-agents", kind: "dialog", modal: true, width: 680,
        props: { view: action === "start" ? "loop-start" : "loop-message", runId, max: ctx.max ?? null, title: ctx.title ?? "" } });
      return;
    }
    cx.spawn(async (cx) => {
      try {
        await api(loopActionPath(runId, action), { method: "POST", body: {} });
        if (action === "start") notify({ title: tr("bond-agents.loop.started.title"), body: tr("bond-agents.loop.started.body"), level: "success" });
        setShared(REFRESH_KEY, Date.now());
      } catch (e) {
        notify({ title: tr(`bond-agents.loop.error.${action}`), body: String(e?.message ?? e), level: "error" });
      }
      cx.notify();
    });
  }

  /** P4: «Reanudar al restablecerse»: the same agent goes on when its budget is back. */
  scheduleResume(runId, name, cx) {
    cx.spawn(async (cx) => {
      try {
        await api(resumePath(runId, name), { method: "POST", body: {} });
        notify({ title: tr("bond-agents.resume.done.title", { name }), body: tr("bond-agents.resume.done.body"), level: "success" });
        setShared(REFRESH_KEY, Date.now());
      } catch (e) {
        notify({ title: tr("bond-agents.resume.error"), body: String(e?.message ?? e), level: "error" });
      }
      cx.notify();
    });
  }

  openAnalysis(warn, title) {
    openOverlay({ mod: "bond-agents", kind: "dialog", modal: true, width: 680, props: { view: "analysis", warn, title } });
  }

  renderAnalysis() {
    const t = theme();
    const p = props() ?? {};
    const w = p.warn ?? { gaps: [], warnings: [] };
    const mono = (el) => el.font_family("JetBrains Mono");
    const head = (text) => div().pt(4).text_size(UI.text.small).font_semibold().text_color(t.muted).child(text);
    const item = (text, color) => div().text_size(12).text_color(color).child(String(text));
    return v_flex().id("bond-analysis").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .size_full().min_h(0).p(18).gap(8).bg(t.popover).rounded(UI.radiusLg).border_1().border_color(t.border).text_color(t.foreground).font_family("JetBrains Mono")
      .max_h(640)
      .child(h_flex().flex_none().items_center()
        .child(div().flex_1().text_size(UI.text.title + 2).font_semibold().child(tr("bond-agents.analysis.title")))
        .child(div().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .when(Boolean(p.title), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.dim).truncate().child(String(p.title))))
      .child(div().flex_none().text_size(UI.text.small).text_color(t.dim).child(w.blocking
        ? tr("bond-agents.analysis.blocking")
        : tr("bond-agents.analysis.not_blocking")))
      .child(v_flex().id("an-body").w_full().flex_1().min_h(0).gap(8).pr(4).overflow_y_scrollbar()
        .when((w.gaps ?? []).length > 0, (el) => el
          .child(head(w.blocking ? tr("bond-agents.analysis.gaps_heading") : tr("bond-agents.analysis.gaps_heading_skipped")))
          .children(w.gaps.map((g) => item(g.fixable ? tr("bond-agents.analysis.gap_fixable", { message: g.message }) : `· ${g.message}`, w.blocking ? t.blocked : t.foreground))))
        .when((w.warnings ?? []).length > 0, (el) => el
          .child(head(tr("bond-agents.analysis.warnings_heading")))
          .children(w.warnings.map((x) => item(`· ${x}`, t.foreground))))
        .when(Boolean(w.summary), (el) => el.child(head(tr("bond-agents.analysis.summary_heading"))).child(item(w.summary, t.dim)))
        .when(Boolean(w.checkedAt), (el) => el.child(mono(div().pt(4).text_size(UI.text.tiny).text_color(t.dim)).child(tr("bond-agents.analysis.checked_at", { when: w.checkedAt })))))
      .when(Boolean(this.anError), (el) => el.child(div().flex_none().text_size(12).text_color(t.blocked).child(String(this.anError))))
      .child(h_flex().flex_none().pt(6).gap(8).justify_end()
        .when(Boolean(w.blocking && w.runId), (el) => el
          .child(h_flex().id("an-nudge").h(28).px(14).items_center().rounded(UI.radius).text_size(12.5).font_semibold()
            .when(!w.canApprove && !w.canProceed, (b) => b.bg(t.accent).text_color(t.chrome))
            .when(Boolean(w.canApprove || w.canProceed), (b) => b.border_1().border_color(t.border).bg(t.surface))
            .cursor_pointer()
            .on_click(() => {
              closeOverlay(p.overlay);
              openOverlay({
                mod: "bond-board", kind: "dialog", modal: true, width: 520,
                props: {
                  view: "nudge", runId: w.runId, title: p.title, reason: "hub_incomplete",
                  hubBlocked: true, hub: true, canApprove: Boolean(w.canApprove), canProceed: Boolean(w.canProceed),
                  gaps: w.gaps ?? [], summary: w.summary ?? null,
                },
              });
            })
            .child(tr("bond-agents.analysis.unblock"))))
        .when(Boolean(w.canApprove && w.runId), (el) => el
          .child(h_flex().id("an-approve").h(28).px(14).items_center().rounded(UI.radius).text_size(12.5).font_semibold()
            .bg(t.accent).text_color(t.chrome).cursor_pointer()
            .on_click((_e, cx) => this.approveAnalysis(w.runId, p.title, p.overlay, cx))
            .child(this.anBusy ? tr("bond-agents.analysis.approving") : tr("bond-agents.analysis.approve"))))
        .when(Boolean(w.canProceed && w.runId), (el) => el
          .child(h_flex().id("an-proceed").h(28).px(14).items_center().rounded(UI.radius).text_size(12.5).font_semibold()
            .bg(w.canApprove ? t.surface : t.accent).text_color(w.canApprove ? t.foreground : t.chrome)
            .when(Boolean(w.canApprove), (b) => b.border_1().border_color(t.border))
            .cursor_pointer()
            .on_click((_e, cx) => this.proceedAnalysis(w.runId, p.title, p.overlay, cx))
            .child(this.anBusy ? tr("bond-agents.analysis.proceeding") : tr("bond-agents.analysis.proceed"))))
        .child(h_flex().id("an-close").h(28).px(14).items_center().rounded(UI.radius).text_size(12.5).font_semibold()
          .border_1().border_color(t.border).bg(t.surface).cursor_pointer().on_click(() => closeOverlay(p.overlay)).child(tr("bond-agents.analysis.close"))));
  }

  approveAnalysis(runId, title, overlay, cx) {
    if (this.anBusy || !runId) return;
    this.anBusy = true;
    this.anError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/runs/${encodeURIComponent(runId)}/hub/approve`, { method: "POST", body: {} });
        const run = title || runId;
        notify(res?.failed?.length
          ? { title: tr("bond-agents.approve.partial.title"), body: tr("bond-agents.approve.partial.body", { run, failed: res.failed.join("; ") }), level: "warning" }
          : { title: tr("bond-agents.approve.done.title"), body: tr("bond-agents.approve.done.body", { run }), level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(overlay);
      } catch (e) {
        this.anError = String(e?.message ?? e);
        this.anBusy = false;
        cx.notify();
      }
    });
  }

  proceedAnalysis(runId, title, overlay, cx) {
    if (this.anBusy || !runId) return;
    this.anBusy = true;
    this.anError = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await api(`/runs/${encodeURIComponent(runId)}/hub/proceed`, { method: "POST", body: {} });
        notify({ title: tr("bond-agents.proceed.done.title"), body: tr("bond-agents.proceed.done.body", { run: title || runId }), level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(overlay);
      } catch (e) {
        this.anError = String(e?.message ?? e);
        this.anBusy = false;
        cx.notify();
      }
    });
  }

  openRelaunch(runId, name, reason = null) {
    openOverlay({ mod: "bond-agents", kind: "dialog", modal: true, width: 760, props: { view: "relaunch", runId, name, reason } });
  }

  key(e, cx) {
    if (e.key === "escape") {
      closeOverlay(props().overlay);
      cx.stop_propagation();
    }
  }

  renderAgentMenu(p) {
    const t = theme();
    return v_flex().id("bond-agent-menu").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .w_full().p(4).gap(2).bg(t.popover).text_color(t.foreground).font_family("JetBrains Mono")
      .child(div().px(10).py(4).text_size(UI.text.tiny).text_color(t.dim).child(String(p.name ?? "")))
      .child(h_flex().id("agent-menu-relaunch").h(28).px(10).gap(8).items_center().rounded(UI.radius)
        .text_size(UI.text.small).cursor_pointer().hover((st) => st.bg(t.hover))
        .on_click((_e, cx) => {
          cx.stop_propagation();
          closeOverlay(p.overlay);
          this.openRelaunch(p.runId, p.name);
        })
        .child(div().w(16).text_center().child("↻"))
        .child(div().truncate().child(tr("bond-agents.relaunch.menu"))));
  }

  initRelaunch(p, cx) {
    const reason = RELAUNCH_REASONS.some((r) => r.id === p.reason) ? p.reason : RELAUNCH_REASONS[0].id;
    this.rl = { runId: p.runId, name: p.name, options: null, agent: null, reason, loading: true, busy: false, error: null, generated: "" };
    this.model = InputState.new({ placeholder: tr("bond-agents.relaunch.model_placeholder") });
    this.handoff = TextareaState.new({ placeholder: tr("bond-agents.relaunch.handoff_placeholder") });
    this.handoff.set_rows(18);
    this.loadHandoff(cx);
  }

  /** Fetches the options and a fresh handoff for the chosen agent and reason. */
  loadHandoff(cx) {
    const rl = this.rl;
    rl.loading = true;
    rl.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const res = await api(relaunchPath(rl.runId, rl.name, rl.agent, rl.reason));
        rl.options = res;
        if (!rl.agent) {
          const from = (res.agents ?? []).find((a) => a.agent === res.from && a.available);
          rl.agent = from ? from.agent : ((res.agents ?? []).find((a) => a.available)?.agent ?? null);
        }
        rl.generated = String(res.handoff ?? "");
        this.handoff.set_value(rl.generated);
      } catch (e) {
        rl.error = String(e?.message ?? e);
      }
      rl.loading = false;
      cx.notify();
    });
  }

  /** A change of agent or reason regenerates the handoff, unless the person edited it. */
  pick(field, value, cx) {
    const rl = this.rl;
    if (rl[field] === value) return;
    rl[field] = value;
    const edited = String(this.handoff.value() ?? "") !== rl.generated;
    if (!edited) this.loadHandoff(cx);
    else cx.notify();
  }

  submitRelaunch(cx) {
    const rl = this.rl;
    if (rl.busy || rl.loading || !rl.agent) return;
    rl.busy = true;
    rl.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        const body = relaunchBody({ agent: rl.agent, model: this.model.value(), reason: rl.reason, handoff: this.handoff.value() });
        await api(relaunchPath(rl.runId, rl.name), { method: "POST", body });
        notify({ title: tr("bond-agents.relaunch.done.title", { name: rl.name, agent: rl.agent }), body: tr("bond-agents.relaunch.done.body"), level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(props().overlay);
      } catch (e) {
        rl.error = String(e?.message ?? e);
        rl.busy = false;
        cx.notify();
      }
    });
  }

  renderRelaunch() {
    const t = theme();
    const rl = this.rl;
    const mono = (el) => el.font_family("JetBrains Mono");
    const opts = rl.options;
    const edited = !rl.loading && String(this.handoff.value() ?? "") !== rl.generated;
    const choice = (id, label, on, enabled, tip, action) => h_flex().id(id).flex_none().h(24).px(9).items_center().rounded(UI.radius).border_1()
      .border_color(on ? t.accent : t.input).bg(on ? t.selected : t.surface)
      .text_size(12).text_color(enabled ? (on ? t.foreground : t.muted) : t.dim)
      .when(!enabled, (el) => el.opacity(0.5))
      .when(Boolean(tip), (el) => el.tooltip(tip))
      .when(enabled, (el) => el.cursor_pointer().hover((st) => st.bg(t.hover)).on_click((_e, cx) => action(cx)))
      .child(label);
    const label = (text) => div().text_size(UI.text.small).font_medium().text_color(t.muted).child(text);
    const sameBudget = rl.reason === "presupuesto" && opts && rl.agent === opts.from;
    const button = (id, text, primary, enabled, action) => h_flex().id(id).h(28).px(14).items_center().rounded(UI.radius)
      .text_size(12.5).font_semibold().border_1()
      .border_color(primary ? t.accent : t.border).bg(primary ? t.accent : t.surface).text_color(primary ? t.background : t.foreground)
      .when(!enabled, (el) => el.opacity(0.5))
      .when(enabled, (el) => el.cursor_pointer().on_click((_e, cx) => action(cx)))
      .child(text);

    return v_flex().id("bond-relaunch").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .size_full().min_h(0).p(18).gap(10).bg(t.popover).rounded(UI.radiusLg).border_1().border_color(t.border).text_color(t.foreground).font_family("JetBrains Mono")
      .child(h_flex().flex_none().items_center()
        .child(div().flex_1().text_size(UI.text.title + 2).font_semibold().child(tr("bond-agents.relaunch.title", { name: rl.name })))
        .child(div().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .child(v_flex().id("rl-body").flex_1().min_h(0).gap(10).pr(4).overflow_y_scrollbar()
      .child(div().text_size(UI.text.small).text_color(t.dim).child(opts
        ? tr("bond-agents.relaunch.now", { agent: opts.from, cwd: opts.cwd })
        : tr("bond-agents.relaunch.loading")))
      .child(v_flex().gap(4).child(label(tr("bond-agents.relaunch.agent")))
        .child(h_flex().gap(6).flex_wrap().children((opts?.agents ?? []).map((a) => {
          const cd = a.available ? cooldownNotice(a.agent, a.cooldown, Date.now(), tr) : null;
          const text = cd ? `${a.agent} (${cd.chip})` : a.agent;
          return choice(`rl-agent-${a.agent}`, text, rl.agent === a.agent, a.available, a.available ? null : a.reason, (cx) => this.pick("agent", a.agent, cx));
        }))))
      .when(rl.agent === "pi", (el) => el.child(v_flex().gap(4).child(label(tr("bond-agents.relaunch.model")))
        .child(Input.new(this.model).h(28).px(9).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12))))
      .child(v_flex().gap(4).child(label(tr("bond-agents.relaunch.reason")))
        .child(h_flex().gap(6).flex_wrap().children(RELAUNCH_REASONS.map((r) =>
          choice(`rl-reason-${r.id}`, tr(r.key), rl.reason === r.id, true, null, (cx) => this.pick("reason", r.id, cx))))))
      .when(sameBudget, (el) => el.child(div().text_size(UI.text.small).text_color(t.waiting ?? t.blocked)
        .child(tr("bond-agents.relaunch.same_budget"))))
      .when(!sameBudget && Boolean(cooldownNotice(rl.agent, (opts?.agents ?? []).find((a) => a.agent === rl.agent)?.cooldown, Date.now(), tr)), (el) =>
        el.child(div().text_size(UI.text.small).text_color(t.waiting ?? t.blocked)
          .child(`⚠ ${cooldownNotice(rl.agent, (opts?.agents ?? []).find((a) => a.agent === rl.agent)?.cooldown, Date.now(), tr).message}`)))
      .child(v_flex().gap(4)
        .child(h_flex().items_center().gap(8)
          .child(div().flex_1().child(label(edited ? tr("bond-agents.relaunch.handoff_edited") : tr("bond-agents.relaunch.handoff"))))
          .when(edited, (el) => el.child(mono(div().id("rl-regenerate").text_size(UI.text.tiny).text_color(t.accent).cursor_pointer()
            .on_click((_e, cx) => this.loadHandoff(cx))).child(tr("bond-agents.relaunch.regenerate")))))
        .child(Textarea.new(this.handoff).h(300).p(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(11.5))))
      .when(Boolean(rl.error), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.blocked).child(rl.error)))
      .child(h_flex().flex_none().pt(6).gap(8).justify_end()
        .child(button("rl-cancel", tr("bond-agents.dialog.cancel"), false, !rl.busy, () => closeOverlay(props().overlay)))
        .child(button("rl-go", rl.busy ? tr("bond-agents.relaunch.busy") : tr("bond-agents.relaunch.go"), true, !rl.busy && !rl.loading && Boolean(rl.agent), (cx) => this.submitRelaunch(cx))));
  }

  /** «Iniciar loop» (plan, instructions, iterations) and «Mensaje a gru». */
  initLoopDialog(p, cx) {
    const start = p.view === "loop-start";
    // plan "": the ticket's story (the default: the hub's newest plan may be another ticket's).
    this.ld = { runId: p.runId, start, plans: [], plan: "", loading: start, busy: false, error: null,
      unlimited: start && (p.max === null || p.max === undefined) };
    this.ldText = TextareaState.new({ placeholder: start
      ? tr("bond-agents.loop.start.placeholder")
      : tr("bond-agents.loop.message.placeholder") });
    this.ldText.set_rows(start ? 8 : 6);
    this.ldMax = InputState.new({ placeholder: "1–1000" });
    if (start && p.max !== null && p.max !== undefined) this.ldMax.set_value(String(p.max));
    if (!start) return;
    cx.spawn(async (cx) => {
      try {
        const res = await api(`/runs/${encodeURIComponent(p.runId)}/loop/plans`);
        this.ld.plans = Array.isArray(res?.plans) ? res.plans : [];
      } catch (e) {
        this.ld.error = String(e?.message ?? e);
      }
      this.ld.loading = false;
      cx.notify();
    });
  }

  submitLoopDialog(cx) {
    const ld = this.ld;
    if (ld.busy) return;
    const built = ld.start
      ? loopStartBody({ plan: ld.plan, instructions: this.ldText.value(), maxText: this.ldMax.value(), unlimited: ld.unlimited }, tr)
      : loopMessageBody(this.ldText.value(), tr);
    if (built.error) {
      ld.error = built.error;
      cx.notify();
      return;
    }
    ld.busy = true;
    ld.error = null;
    cx.notify();
    cx.spawn(async (cx) => {
      try {
        await api(loopActionPath(ld.runId, ld.start ? "start" : "message"), { method: "POST", body: built.body });
        notify(ld.start
          ? { title: tr("bond-agents.loop.started.title"), body: ld.plan ? tr("bond-agents.loop.started.plan", { plan: ld.plan.replace(/^docs\/plans\//, "") }) : tr("bond-agents.loop.started.story"), level: "success" }
          : { title: tr("bond-agents.loop.message.sent.title"), body: tr("bond-agents.loop.message.sent.body"), level: "success" });
        setShared(REFRESH_KEY, Date.now());
        closeOverlay(props().overlay);
      } catch (e) {
        ld.error = String(e?.message ?? e);
        ld.busy = false;
        cx.notify();
      }
    });
  }

  renderLoopDialog() {
    const t = theme();
    const ld = this.ld;
    const mono = (el) => el.font_family("JetBrains Mono");
    const label = (text) => div().text_size(UI.text.small).font_medium().text_color(t.muted).child(text);
    const choice = (id, text, on, action) => h_flex().id(id).flex_none().h(24).px(9).items_center().rounded(UI.radius).border_1()
      .border_color(on ? t.accent : t.input).bg(on ? t.selected : t.surface)
      .text_size(12).text_color(on ? t.foreground : t.muted)
      .cursor_pointer().hover((st) => st.bg(t.hover)).on_click((_e, cx) => action(cx))
      .child(text);
    const button = (id, text, primary, enabled, action) => h_flex().id(id).h(28).px(14).items_center().rounded(UI.radius)
      .text_size(12.5).font_semibold().border_1()
      .border_color(primary ? t.accent : t.border).bg(primary ? t.accent : t.surface).text_color(primary ? t.background : t.foreground)
      .when(!enabled, (el) => el.opacity(0.5))
      .when(enabled, (el) => el.cursor_pointer().on_click((_e, cx) => action(cx)))
      .child(text);
    const length = String(this.ldText.value() ?? "").trim().length;
    const ready = !ld.busy && !ld.loading;
    const title = props()?.title;

    return v_flex().id("bond-loop-dialog").track_focus(this.handle).on_key_down((e, cx) => this.key(e, cx))
      .size_full().min_h(0).p(18).gap(10).bg(t.popover).rounded(UI.radiusLg).border_1().border_color(t.border).text_color(t.foreground).font_family("JetBrains Mono")
      .child(h_flex().flex_none().items_center()
        .child(div().flex_1().text_size(UI.text.title + 2).font_semibold().child(ld.start ? tr("bond-agents.loop.action.start") : tr("bond-agents.loop.action.message")))
        .child(div().text_size(UI.text.small).text_color(t.dim).child("Esc")))
      .when(Boolean(title), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.dim).truncate().child(String(title))))
      // With many plans the dialog outgrows the window: its body scrolls, the buttons stay.
      .child(v_flex().id("ld-body").flex_1().min_h(0).gap(10).pr(4).overflow_y_scrollbar()
      .child(div().text_size(UI.text.small).text_color(t.dim).child(ld.start
        ? tr("bond-agents.loop.start.intro")
        : tr("bond-agents.loop.message.intro")))
      .when(ld.start, (el) => el
        .child(v_flex().gap(4).child(label(tr("bond-agents.loop.start.plan")))
          .child(ld.loading
            ? div().text_size(UI.text.small).text_color(t.dim).child(tr("bond-agents.loop.start.plans_loading"))
            : h_flex().flex_wrap().gap(6)
              .child(choice("ld-plan-story", tr("bond-agents.loop.start.story"), ld.plan === "", (cx) => { ld.plan = ""; cx.notify(); }))
              .children(ld.plans.map((pl, i) =>
                choice(`ld-plan-${i}`, pl.replace(/^docs\/plans\//, ""), ld.plan === pl, (cx) => { ld.plan = pl; cx.notify(); }))))
          .child(div().text_size(UI.text.tiny).text_color(t.dim).child(ld.plan === ""
            ? tr("bond-agents.loop.start.story_hint")
            : tr("bond-agents.loop.start.plan_hint", { plan: ld.plan }))))
        .child(v_flex().gap(4).child(label(tr("bond-agents.loop.start.iterations")))
          .child(h_flex().gap(8).items_center()
            .when(!ld.unlimited, (row) => row.child(div().w(90).child(Input.new(this.ldMax))))
            .child(choice("ld-unlimited", tr("bond-agents.loop.start.unlimited"), ld.unlimited, (cx) => { ld.unlimited = !ld.unlimited; cx.notify(); })))))
      .child(v_flex().gap(4)
        .child(h_flex().items_center()
          .child(div().flex_1().child(label(ld.start ? tr("bond-agents.loop.start.instructions") : tr("bond-agents.loop.message.instruction"))))
          .child(mono(div().text_size(UI.text.tiny).text_color(length > LOOP_TEXT_MAX ? t.blocked : t.dim)).child(`${length}/${LOOP_TEXT_MAX}`)))
        .child(Textarea.new(this.ldText).p(8).rounded(UI.radius).border_1().border_color(t.input).bg(t.background).text_size(12))))
      .when(Boolean(ld.error), (el) => el.child(div().flex_none().text_size(UI.text.small).text_color(t.blocked).child(String(ld.error))))
      .child(h_flex().flex_none().pt(6).gap(8).justify_end()
        .child(button("ld-cancel", tr("bond-agents.dialog.cancel"), false, !ld.busy, () => closeOverlay(props().overlay)))
        .child(button("ld-go", ld.busy ? (ld.start ? tr("bond-agents.loop.start.busy") : tr("bond-agents.loop.message.busy")) : (ld.start ? tr("bond-agents.loop.action.start") : tr("bond-agents.loop.message.send")), true, ready, (cx) => this.submitLoopDialog(cx))));
  }

  render() {
    if (this.view === "agent-menu") return this.renderAgentMenu(props() ?? {});
    if (this.view === "relaunch") return this.renderRelaunch();
    if (this.view === "loop-start" || this.view === "loop-message") return this.renderLoopDialog();
    if (this.view === "analysis") return this.renderAnalysis();
    const t = theme();
    const hasSelected = Boolean(this.selectedRunId || this.selectedTicketId);
    const sections = buildAgentsSections(
      this.runs,
      this.tickets,
      this.selectedRunId,
      this.teamStatusByRun,
      this.selectedTicketId,
      this.terminalsByRun,
      tr
    );
    const hasRun = Boolean(sections[0]?.run);
    const activeCount = sections[0]?.rows?.length ?? 0;
    const pillText = hasRun
      ? tr("bond-agents.panel.active", { count: Math.max(activeCount, 1) })
      : tr("bond-agents.panel.no_run");
    const pillActive = hasRun;

    return v_flex()
      .id("bond-agents")
      .size_full()
      .p(10)
      .gap(8)
      .bg(t.chrome)
      .text_color(t.foreground)
      .overflow_y_scrollbar()
      .child(
        h_flex()
          .items_center()
          .justify_between()
          .p(2)
          .child(
            div()
              .text_size(UI.text.small)
              .font_semibold()
              .font_family(UI.fontSans)
              .text_color(t.muted)
              .child(tr("bond-agents.panel.title"))
          )
          .child(
            h_flex()
              .items_center()
              .gap(4)
              .child(
                div()
                  .px(8)
                  .py(1)
                  .rounded(12)
                  .bg(t.raised)
                  .border_1()
                  .border_color(pillActive ? (t.bond_indigo ?? t.accent) : t.border)
                  .text_size(UI.text.tiny)
                  .font_family("JetBrains Mono")
                  .font_semibold()
                  .text_color(pillActive ? (t.bond_indigo ?? t.accent) : t.dim)
                  .child(pillText)
              )
              .child(
                div()
                  .id("agents-close")
                  .w(24)
                  .h(22)
                  .rounded(UI.radius)
                  .flex()
                  .items_center()
                  .justify_center()
                  .text_color(t.muted)
                  .cursor_pointer()
                  .hover((s) => s.bg(t.hover).text_color(t.foreground))
                  .on_click(() => run("layout.toggle", { id: "agents" }))
                  .child("✕")
              )
          )
      )
      .when(Boolean(this.loadError), (el) =>
        el.child(
          div()
            .p(6)
            .rounded(UI.radius)
            .bg(t.raised)
            .border_1()
            .border_color(t.blocked)
            .text_size(UI.text.small)
            .font_family("JetBrains Mono")
            .text_color(t.blocked)
            .child(String(`API: ${this.loadError}`))
        )
      )
      .when(!hasSelected, (el) =>
        el.child(
          v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p(16)
            .gap(6)
            .child(
              div()
                .size(46)
                .rounded(UI.radiusLg)
                .bg(t.raised)
                .border_1()
                .border_color(t.border)
                .flex()
                .items_center()
                .justify_center()
                .text_size(18)
                .text_color(t.dim)
                .child("↖")
            )
            .child(
              div()
                .text_size(UI.text.body + 1)
                .font_semibold()
                .font_family(UI.fontSans)
                .text_color(t.foreground)
                .child(tr("bond-agents.panel.empty.title"))
            )
            .child(
              div()
                .text_size(UI.text.small)
                .font_family(UI.fontSans)
                .text_color(t.dim)
                .text_center()
                .child(tr("bond-agents.panel.empty.body"))
            )
        )
      )
      .when(hasSelected && sections.length === 0, (el) =>
        el.child(
          div()
            .p(8)
            .text_size(UI.text.small)
            .font_family("JetBrains Mono")
            .text_color(t.dim)
            .child(tr("bond-agents.panel.nothing"))
        )
      )
      .children(sections.map((s) => this.renderSection(s, t)));
  }
}
