// bond-status: what the status bar says. Pure JavaScript with no herdr or gpui imports, so
// Node tests can import it (tests/ui). The view (main.js) only draws what this returns.

/** Minimum versions bond-app is tested with (src/runner/hc-client.ts has the same). */
export const MIN_HERDR_APP = "0.1.12";
export const MIN_HC = "0.1.17";

/** How often the bar asks the API. */
export const POLL_MS = 5000;

/** Run states that hold an active container/session (the board's active states). */
export const ACTIVE = [
  "queued",
  "analyzing",
  "running",
  "waiting",
  "blocked",
  "verifying",
  "finished",
  "pr_ready",
];

export function isRunActive(r) {
  if (!r || r.state === "failed") return false;
  if (r.state === "finished" || r.state === "pr_ready") {
    // If container_name is explicitly null, the container was torn down
    return r.container_name !== null;
  }
  return ACTIVE.includes(r.state);
}

/** -1, 0 or 1, comparing "0.1.20" with "v0.1.17". */
export function compareVersions(a, b) {
  const pa = String(a).replace(/^v/, "").split(".").map((n) => parseInt(n, 10) || 0);
  const pb = String(b).replace(/^v/, "").split(".").map((n) => parseInt(n, 10) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  return 0;
}

/**
 * The bar's items from what the API answered: `state` is `{ api, github, runs, error }`,
 * each null while unknown; `api` is `{ ok, error? }` from GET /health (no token); `error`
 * is why the authenticated calls failed while /health answered (no token file, a rotated
 * token). Tones: ok, warn, bad, unknown.
 */
export function statusSummary(state, versions) {
  const api = state?.api ?? null;
  const apiItem = api === null
    ? { tone: "unknown", text: "API: conectando…" }
    : api.ok
      ? state?.error
        ? { tone: "bad", text: `API: ${String(state.error).slice(0, 60)}` }
        : { tone: "ok", text: "API en marcha" }
      : { tone: "bad", text: "API caída" };
  const gh = state?.github ?? null;
  const githubItem = !api?.ok || gh === null
    ? { tone: "unknown", text: "GitHub: ?" }
    : gh.configured
      ? { tone: "ok", text: `GitHub: ${gh.login ?? "conectado"}` }
      : { tone: "warn", text: "GitHub: sin credencial" };
  const runs = Array.isArray(state?.runs) ? state.runs : null;
  const active = runs ? runs.filter((r) => isRunActive(r)).length : 0;
  const runsItem = runs === null
    ? { active: 0, text: "runs: ?" }
    : { active, text: active === 1 ? "1 run activo" : `${active} runs activos` };
  // Azure DevOps and Jira are optional: an item only when configured (else nothing to say).
  const azure = api?.ok && state?.azure?.configured
    ? { tone: "ok", text: `Azure: ${String(state.azure.org_url ?? "").split("/").filter(Boolean).pop() || "conectado"}` }
    : null;
  const jira = api?.ok && state?.jira?.configured
    ? { tone: "ok", text: `Jira: ${String(state.jira.site ?? "").replace(/^https:\/\//, "").replace(/\.atlassian\.net\/?$/, "") || "conectado"}` }
    : null;
  // A newer bond-app waiting: downloaded by the app (`ready`, a click restarts into it) or
  // installed on disk while this window still runs the old one (restart it by hand).
  const appNewer = [versions?.appReady, versions?.appInstalled]
    .filter((v) => v && versions?.app && compareVersions(v, versions.app) > 0)[0] ?? null;
  return {
    api: apiItem,
    github: githubItem,
    azure,
    jira,
    runs: runsItem,
    versions: {
      app: versions?.app ?? null,
      core: versions?.core ?? null,
      appNewer,
      appRestart: Boolean(appNewer && appNewer === versions?.appReady),
    },
  };
}

/**
 * «Hay versión nueva» in the status bar: what is newer (bond-app first, then bond), from the
 * orchestrator's GET /system/updates. Null when everything is up to date or not known yet.
 */
export function updateNotice(u) {
  if (!u || !u.available) return null;
  const parts = [];
  if (u.bond_app?.update) parts.push(`bond-app ${u.bond_app.latest}`);
  if (u.bond?.update) parts.push(`bond ${u.bond.latest}`);
  if (!parts.length) return null;
  return { text: `${parts.join(" y ")} disponible${parts.length > 1 ? "s" : ""}: actualizar` };
}
