// Shared source across the three independent mod roots. The folder is never a hub ID.
export function pathKey(folder) {
  const p = (folder || "").replace(/\\/g, "/").replace(/\/+$/, "");
  return /^(?:[a-z]:|\/\/)/i.test(p) ? p.toLowerCase() : p;
}

export function spaceKey(account, id) { return JSON.stringify([account, id]); }

export function binding(sp, cat, records, local) {
  if (!sp?.id || sp.machine || !cat?.account || !sp.folder) return null;
  const folder = pathKey(sp.folder);
  const saved = records?.[spaceKey(cat.account, sp.id)];
  // A confirmed hub membership can outlive its checkout. Its shell at home
  // is never a project path or a destination for a project agent.
  if (saved?.noCheckout) return saved.account === cat.account && saved.folder === folder && saved.hub?.account === cat.account &&
    cat.companies?.some(c => c.slug === saved.company && c.role !== "guest") ? saved : null;
  const legacy = records?.[folder] ?? records?.[sp.folder];
  // Only migrate authenticated, unambiguous old entries. Never guess by hub name.
  const unique = local.filter((s) => !s.machine && pathKey(s.folder) === folder).length === 1;
  const m = saved ?? (unique && legacy?.hub?.account === cat.account && legacy.name === sp.name ? legacy : null);
  const candidates = [];
  for (const c of cat.companies ?? []) for (const p of cat.projects?.[c.slug] ?? []) {
    if (c.role === "guest" || !p.id) continue;
    if (m) {
      if (c.slug === m.company && p.id === m.project && (!saved || (saved.account === cat.account && saved.folder === folder))) return m;
    } else if (p.folder && (folder + "/").startsWith(pathKey(p.folder) + "/")) {
      candidates.push({ company: c.slug, project: p.id, branch: sp.branch || "main" });
    }
  }
  if (m || candidates.length !== 1) return null;
  return { ...candidates[0], ambiguous: !unique || !!legacy };
}
