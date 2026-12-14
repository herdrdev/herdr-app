import { spaces, shared, setShared } from "herdr";
import { connect } from "./api.js";
import { binding, pathKey, spaceKey } from "./binding.js";

const esc = encodeURIComponent;
export function destination(id) {
  const local = spaces(), sp = local.find((s) => s.id === id), cat = shared("mm.catalog");
  const m = binding(sp, cat, shared("mm.spaces"), local);
  if (!m || m.ambiguous || (m.hub && m.hub.account !== cat.account)) throw Error("Cannot verify the destination. Open a new space from the intended project.");
  return { id, name: sp.name, folder: pathKey(sp.folder), account: cat.account, email: cat.email,
    company: m.company, project: m.project, branch: m.branch || "main", hub: m.hub?.id };
}

export async function shareSpace(id, target = destination(id)) {
  const verify = () => {
    if (JSON.stringify(destination(id)) !== JSON.stringify(target)) throw Error("Space or account changed. Open Share again.");
  };
  const api = await connect(target.email, target.account), base = "/v1/companies/" + esc(target.company) + "/spaces";
  let hub = target.hub;
  const list = (await api(base + "?project=" + esc(target.project))).items;
  verify();
  if (hub) {
    if (!list.some((s) => s.id === hub && s.project_id === target.project)) throw Error("This shared space is no longer available.");
  } else {
    const { account, folder, company, project, name, branch } = target;
    hub = (await api(base, "POST", { project, name, branch })).id;
    verify();
    if (!hub) throw Error("The hub did not confirm the space.");
    setShared("mm.spaces", { ...shared("mm.spaces"), [spaceKey(account, id)]: {
      account, folder, company, project, name, branch, shared: true, hub: { id: hub, account },
    } });
  }
  const pass = await api(base + "/" + esc(hub) + "/passes", "POST", { guest_name: "Guest", ttl_hours: 24 });
  await api.verify();
  return pass;
}
