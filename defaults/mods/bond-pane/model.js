// bond-pane: pure helpers of the pane header (testable without bond-app).

/** An agent of a run: a terminal on another machine (`machine/tN`) running an agent,
 *  or the run's orchestrator (`/t1`). */
export function isRunAgent(terminal, program) {
  const addr = String(terminal ?? "");
  if (!addr.includes("/")) return false;
  return Boolean(program?.agent) || /\/t1$/.test(addr);
}

/** «kevin · agy», «gru · pi»: the terminal's own name (gru, a minion) before its program;
 *  just the program when the name says nothing more (hc's `agent`, `tN`, the same word). */
export function paneTitle(name, termName) {
  const n = String(name ?? "").trim() || "shell";
  const t = String(termName ?? "").trim();
  if (!t || t === n || /^t\d+$/.test(t) || t === "agent") return n;
  return `${t} · ${n}`;
}
