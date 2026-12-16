// personal_spaces from mm: the owner's connectors (the Duet, among others) list and change this
// computer's spaces through the account's personal area. The spaces are this app's; mm only relays.
// Ops: list, create, rename, delete, visibility (only_me <-> company: a shared Space on the hub).
import { run, spaces, shared, setShared, exec, home, window as appWindow } from "herdr";
import { binding, pathKey, spaceKey } from "./binding.js";

const esc = encodeURIComponent;
const fail = (code) => Object.assign(Error(code), { code });

// mm's hub proxy as the account; status and mm's error code on failure.
async function hub(api, account, method, path, body) {
  const r = await fetch(api.url + path, { method, body: body && JSON.stringify(body), headers: {
    Authorization: "Bearer " + api.token, "Megamind-Account": account, ...(body && { "Content-Type": "application/json" }) } });
  if (!r.ok) {
    const e = fail((await r.json().catch(() => null))?.error ?? "");
    e.status = r.status;
    throw e;
  }
  return r.status === 204 ? null : r.json();
}

function record(account, id) { return shared("mm.spaces")?.[spaceKey(account, id)]; }
function remember(account, id, value) {
  const all = { ...(shared("mm.spaces") ?? {}) };
  if (value) all[spaceKey(account, id)] = value; else delete all[spaceKey(account, id)];
  setShared("mm.spaces", all);
}

function view(sp, cat) {
  const local = spaces(), m = sp.machine ? null : binding(sp, cat, shared("mm.spaces"), local);
  const rec = sp.machine ? null : record(cat.account, sp.id);
  const linked = m?.hub ?? rec?.hub;
  const company = linked && linked.account === cat.account;
  return {
    id: sp.id, name: sp.name, folder: sp.folder || "", branch: sp.branch || "", machine: sp.machine || "",
    active: !!sp.active, status: sp.status || "", tabs: sp.tabs?.length ?? 0,
    visibility: company ? "company" : "only_me",
    company: company ? (m?.company ?? rec?.company ?? "") : "", project: company ? (m?.project ?? rec?.project ?? "") : "",
    hub_space_id: company ? linked.id : "",
  };
}

function find(id) {
  const sp = spaces().find((s) => s.id === id);
  if (!sp) throw fail("unknown_space");
  if (sp.machine) throw fail("remote_space");
  return sp;
}

function projectIn(cat, company, project) {
  const c = cat.companies?.find((x) => x.slug === company && x.role !== "guest");
  const p = c && cat.projects?.[company]?.find((x) => x.id === project);
  if (!p) throw fail("unknown_project");
  return p;
}

async function hubCreate(api, account, company, body) {
  try {
    const { id } = await hub(api, account, "POST", "/v1/companies/" + esc(company) + "/spaces", body);
    if (!id) throw fail("sharing_unavailable");
    return id;
  } catch (e) {
    if (e.status === 404 && e.code === "not_found") throw fail("unknown_project");
    throw fail("sharing_unavailable");
  }
}

// Polls check() every 100 ms on the app's timer until it returns something or ms pass.
async function until(cx, check, ms = 5000) {
  for (let i = 0; i < ms / 100; i++) {
    const v = check();
    if (v) return v;
    await cx.sleep(100);
  }
  return null;
}

export async function personalSpaces(cx, api, ev) {
  const cat = shared("mm.catalog"), a = ev.args ?? {};
  if (!cat?.account || cat.account !== ev.account) throw fail("account_changed");
  const account = cat.account;
  switch (ev.op) {
    case "list":
      return { spaces: spaces().map((sp) => view(sp, cat)) };

    case "create": {
      const share = a.visibility === "company";
      const project = a.company ? projectIn(cat, a.company, a.project) : null;
      const folder = a.folder || project?.folder || home();
      if (appWindow()?.platform !== "windows" && (await exec("test", ["-d", folder])).code !== 0) throw fail("cwd_invalid");
      const branch = a.branch || "main";
      const hubId = share ? await hubCreate(api, account, a.company, { project: a.project, name: a.name, branch }) : null;
      const before = new Set(spaces().map((s) => s.id));
      run("space.new", { name: a.name, folder, focus: false });
      const added = await until(cx, () => {
        const fresh = spaces().filter((s) => !s.machine && !before.has(s.id) && s.name === a.name && pathKey(s.folder) === pathKey(folder));
        return fresh.length === 1 ? fresh[0] : null;
      });
      if (!added) {
        // Never leave a shared Space without its local space.
        if (hubId) await hub(api, account, "DELETE", "/v1/companies/" + esc(a.company) + "/spaces/" + esc(hubId)).catch(() => null);
        throw fail("timeout");
      }
      if (project) remember(account, added.id, { account, folder: pathKey(folder), company: a.company, project: a.project,
        shared: !!hubId, name: a.name, branch, hub: hubId ? { id: hubId, account } : null });
      return { space: view(added, cat) };
    }

    case "rename": {
      const sp = find(a.space), rec = record(account, sp.id);
      run("space.rename", { id: sp.id, name: a.name });
      if (rec?.hub?.account === account) {
        // Only the Space's owner renames it on the hub; a member keeps the company name there.
        await hub(api, account, "PATCH", "/v1/companies/" + esc(rec.company) + "/spaces/" + esc(rec.hub.id), { name: a.name }).catch(() => null);
        remember(account, sp.id, { ...rec, name: a.name });
      }
      const renamed = await until(cx, () => spaces().find((s) => s.id === sp.id && s.name === a.name), 3000);
      return { space: view(renamed ?? sp, cat) };
    }

    case "delete": {
      const sp = find(a.space);
      run("space.close", { id: sp.id, confirmed: true });
      const gone = await until(cx, () => !spaces().some((s) => s.id === sp.id));
      if (!gone) throw fail("timeout");
      remember(account, sp.id, null);
      return { deleted: true };
    }

    case "visibility": {
      const sp = find(a.space), rec = record(account, sp.id), current = view(sp, cat);
      if (a.visibility === "company") {
        if (current.visibility === "company") throw fail("already_shared");
        projectIn(cat, a.company, a.project);
        const branch = a.branch || rec?.branch || sp.branch || "main";
        const hubId = await hubCreate(api, account, a.company, { project: a.project, name: sp.name, branch });
        remember(account, sp.id, { account, folder: pathKey(sp.folder), company: a.company, project: a.project,
          shared: true, name: sp.name, branch, hub: { id: hubId, account } });
      } else {
        if (current.visibility !== "company") throw fail("not_shared");
        const company = current.company, hubId = current.hub_space_id;
        try {
          await hub(api, account, "DELETE", "/v1/companies/" + esc(company) + "/spaces/" + esc(hubId));
        } catch (e) {
          if (e.status === 403) throw fail("not_owner");
          if (e.status !== 404) throw fail("sharing_unavailable");
        }
        const base = rec ?? { account, folder: pathKey(sp.folder), company, project: current.project, name: sp.name, branch: sp.branch || "main" };
        remember(account, sp.id, { ...base, shared: false, hub: null });
      }
      return { space: view(find(sp.id), cat) };
    }
  }
  throw fail("invalid_request");
}
