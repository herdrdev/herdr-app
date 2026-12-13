// Share a space from the Spaces list (the "+" after its people): a one-day guest link, copied.
// The space goes to the hub first when it is only on this computer.
import { spaces, shared, setShared } from "herdr";
import { connect } from "./api.js";
import { projectOf } from "./inbox.js";

const norm = (p) => (p || "").replace(/\\/g, "/").replace(/\/+$/, "");
const esc = encodeURIComponent;

export async function shareSpace(id) {
  const sp = spaces().find((s) => s.id === id), cat = shared("mm.catalog");
  if (!sp || !cat?.email) throw Error("This space is not in a Megamind company.");
  const key = norm(sp.folder), meta = { ...(shared("mm.spaces") ?? {}) }, m = meta[key] ?? meta[sp.folder];
  const slug = m?.company ?? (cat.companies ?? []).map((c) => c.slug).find((s) => projectOf(sp, s));
  const project = m?.project ?? (slug && projectOf(sp, slug));
  if (!slug || !project) throw Error("This space is not in a Megamind company.");
  const api = await connect(cat.email), base = "/v1/companies/" + esc(slug) + "/spaces";
  let hub = m?.hub?.id;
  if (!hub) {
    const same = (await api(base + "?project=" + esc(project))).items.find((s) => s.name === sp.name);
    hub = same?.id ?? (await api(base, "POST", { project, name: sp.name, branch: m?.branch || "main" })).id;
    meta[key] = { ...m, company: slug, project, shared: true, name: sp.name, hub: { id: hub } };
    setShared("mm.spaces", meta);
  }
  return api(base + "/" + esc(hub) + "/passes", "POST", { guest_name: "Guest", ttl_hours: 24 });
}
