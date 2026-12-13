// inbox_open from mm: something addressed to this person needs an agent. Reuse a space of that
// project (the shown one first), else open a new one; start pi there with mm's env.
import { run, spaces, shared, notify, window as appWindow } from "herdr";

const norm = (p) => (p || "").replace(/\\/g, "/").replace(/\/+$/, "");
const inside = (dir, root) => Boolean(root) && (norm(dir) + "/").startsWith(norm(root) + "/");

// Spaces made by mm-new-space are recorded in shared "mm.spaces" (by folder); others match by folder.
export function projectOf(space, slug) {
  const m = shared("mm.spaces")?.[norm(space.folder)];
  if (m) return m.company === slug && m.project;
  return (shared("mm.catalog")?.projects?.[slug] ?? []).find((p) => inside(space.folder, p.folder))?.id;
}

function argv(env) {
  const vars = Object.entries(env ?? {}).filter(([k]) => /^MEGAMIND_[A-Z_]+$/.test(k));
  if (appWindow()?.platform !== "windows") return ["env", ...vars.map(([k, v]) => k + "=" + v), "pi"];
  // cmd's set takes the rest of the line literally; quotes keep spaces and & in the value.
  return ["cmd.exe", "/d", "/s", "/c", vars.map(([k, v]) => `set "${k}=${String(v).replace(/"/g, "")}"&& `).join("") + "pi"];
}

export function openInbox(ev) {
  const project = /^project:(.+)$/.exec(ev.target ?? "")?.[1];
  const here = spaces().filter((s) => !s.machine && (project ? projectOf(s, ev.company) === project : inside(ev.cwd, s.folder)));
  const space = here.find((s) => s.active) ?? here[0], name = (ev.title || "pedido").slice(0, 60);
  if (space) run("tab.new", { space: space.id, name, folder: space.folder || ev.cwd, argv: argv(ev.env), focus: false });
  else run("space.new", { name, folder: ev.cwd, argv: argv(ev.env), focus: false });
  notify({ title: "New Megamind request", body: name + (space ? " · opened in " + space.name : " · new space"), level: "info",
    action: space && { name: "space.select", args: { id: space.id } } });
  return "herdr-app:" + (space?.id ?? "new");
}
