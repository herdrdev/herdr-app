// inbox_open from mm: something addressed to this person needs an agent. Reuse a space of that
// project (the shown one first), else open a new one; start pi there with mm's env.
import { run, spaces, shared, notify, window as appWindow } from "herdr";

import { binding, pathKey as norm, spaceKey } from "./binding.js";
const inside = (dir, root) => Boolean(root) && (norm(dir) + "/").startsWith(norm(root) + "/");

export function projectOf(space, slug) {
  const m = binding(space, shared("mm.catalog"), shared("mm.spaces"), spaces());
  return m?.company === slug && !m.noCheckout ? m.project : undefined;
}

function argv(env) {
  const vars = Object.entries(env ?? {}).filter(([k]) => k !== "MEGAMIND_SPACE" && /^MEGAMIND_[A-Z_]+$/.test(k));
  if (appWindow()?.platform !== "windows") return ["env", ...vars.map(([k, v]) => k + "=" + v), "pi"];
  // cmd's set takes the rest of the line literally; quotes keep spaces and & in the value.
  return ["cmd.exe", "/d", "/s", "/c", vars.map(([k, v]) => `set "${k}=${String(v).replace(/"/g, "")}"&& `).join("") + "pi"];
}

export function openInbox(ev) {
  const project = /^project:(.+)$/.exec(ev.target ?? "")?.[1];
  const local = spaces(), cat = shared("mm.catalog"), records = shared("mm.spaces");
  const here = local.filter(s => {
    if (s.machine) return false;
    const m = binding(s, cat, records, local);
    // A project request has no space ID. Do not send its agent to a shared audience.
    if (m?.hub || m?.noCheckout || records?.[spaceKey(cat?.account, s.id)]?.hub) return false;
    return (project ? m?.company === ev.company && m.project === project : inside(ev.cwd, s.folder));
  });
  const space = here.find((s) => s.active) ?? here[0], name = (ev.title || "pedido").slice(0, 60);
  if (space) run("tab.new", { space: space.id, name, folder: space.folder || ev.cwd, argv: argv(ev.env), focus: false });
  else run("space.new", { name, folder: ev.cwd, argv: argv(ev.env), focus: false });
  notify({ title: "New Megamind request", body: name + (space ? " · opened in " + space.name : " · new space"), level: "info",
    action: space && { name: "space.select", args: { id: space.id } } });
  return "herdr-app:" + (space?.id ?? "new");
}

// session_open from mm: a session it starts without a parent terminal (a hub open, a message that
// needs an agent) goes to a tab of a space linked to its project or folder. mm runs it there with
// the herdr.space label; without such a space it goes to the Agents list's Background group.
export function spaceForSession(ev) {
  const local = spaces(), cat = shared("mm.catalog"), records = shared("mm.spaces");
  const here = local.filter(s => {
    if (s.machine || !s.folder) return false;
    const m = binding(s, cat, records, local);
    // Like inbox_open: a private destination only, never a shared audience.
    if (m?.hub || m?.noCheckout || records?.[spaceKey(cat?.account, s.id)]?.hub) return false;
    return (ev.project_id && ev.company && m?.company === ev.company && m.project === ev.project_id) || inside(ev.cwd, s.folder);
  });
  // The closest folder wins, then the space on screen.
  here.sort((a, b) => norm(b.folder).length - norm(a.folder).length || Number(!!b.active) - Number(!!a.active));
  const space = here[0];
  if (!space) return null;
  const name = (ev.title || "session").slice(0, 60);
  notify({ title: "Megamind opened a session", body: name + " · in " + space.name, level: "info",
    action: { name: "space.select", args: { id: space.id } } });
  return space.id;
}
