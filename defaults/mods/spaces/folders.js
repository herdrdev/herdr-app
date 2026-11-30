// Folders in the spaces sidebar: only how the list is drawn, kept in shared state
// ("space.folders"), never in the machine's layout document. A folder belongs to one
// machine and nests at most MAX_DEPTH deep; a space not in a folder sits at the top.
//   { folders: [{ id, name, parent, machine, folded }], of: { <space id>: <folder id> } }
// Array order is sibling order.

export const KEY = "space.folders";
export const MAX_DEPTH = 3;

export function load(value) {
  const folders = Array.isArray(value?.folders)
    ? value.folders.filter((f) => f && typeof f.id === "string" && typeof f.name === "string")
      .map((f) => ({ id: f.id, name: f.name, parent: f.parent ?? null, machine: f.machine ?? null, folded: Boolean(f.folded) }))
    : [];
  const ids = new Set(folders.map((f) => f.id));
  for (const f of folders) if (f.parent !== null && !ids.has(f.parent)) f.parent = null;
  const of = {};
  for (const [space, folder] of Object.entries(value?.of ?? {})) if (ids.has(folder)) of[space] = folder;
  return { folders, of };
}

const byId = (d, id) => d.folders.find((f) => f.id === id);
const kids = (d, id) => d.folders.filter((f) => f.parent === id);

// The folders from the top down to this one.
export function chain(d, id) {
  const out = [];
  for (let f = byId(d, id); f && out.length <= d.folders.length; f = byId(d, f.parent)) out.unshift(f);
  return out;
}

export const depth = (d, id) => chain(d, id).length;

// How many levels a folder and the folders under it take.
function height(d, id) {
  return 1 + Math.max(0, ...kids(d, id).map((k) => height(d, k.id)));
}

export function isUnder(d, id, ancestor) {
  return chain(d, id).some((f) => f.id === ancestor);
}

export function canNest(d, id, parent) {
  if (parent === null) return true;
  const f = byId(d, id), p = byId(d, parent);
  if (!f || !p || f.machine !== p.machine || isUnder(d, parent, id)) return false;
  return depth(d, parent) + height(d, id) <= MAX_DEPTH;
}

const fresh = () => `f${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;

export function add(d, name, parent, machine) {
  if (parent !== null && depth(d, parent) >= MAX_DEPTH) return d;
  return { ...d, folders: [...d.folders, { id: fresh(), name, parent, machine: machine ?? null, folded: false }] };
}

const edit = (d, id, change) => ({ ...d, folders: d.folders.map((f) => (f.id === id ? { ...f, ...change } : f)) });

export const rename = (d, id, name) => edit(d, id, { name });
export const setFolded = (d, id, folded) => edit(d, id, { folded });

// Its spaces and folders move up a level; nothing closes.
export function remove(d, id) {
  const f = byId(d, id);
  if (!f) return d;
  const of = {};
  for (const [space, folder] of Object.entries(d.of)) {
    if (folder !== id) of[space] = folder;
    else if (f.parent !== null) of[space] = f.parent;
  }
  return { folders: d.folders.filter((x) => x.id !== id).map((x) => (x.parent === id ? { ...x, parent: f.parent } : x)), of };
}

export function nest(d, id, parent) {
  if (!canNest(d, id, parent)) return d;
  // Last among its new siblings.
  const f = { ...byId(d, id), parent };
  return { ...d, folders: [...d.folders.filter((x) => x.id !== id), f] };
}

// Up (-1) or down (+1) among its siblings.
export function shift(d, id, by) {
  const f = byId(d, id);
  if (!f) return d;
  const sibs = d.folders.filter((x) => x.parent === f.parent && x.machine === f.machine);
  const other = sibs[sibs.indexOf(f) + by];
  if (!other) return d;
  const folders = [...d.folders];
  const a = folders.indexOf(f), b = folders.indexOf(other);
  [folders[a], folders[b]] = [folders[b], folders[a]];
  return { ...d, folders };
}

export function putSpace(d, space, folder) {
  const of = { ...d.of };
  if (folder && byId(d, folder)) of[space] = folder;
  else delete of[space];
  return { ...d, of };
}

// Forgets spaces gone from machines whose layout is loaded (`known(id)` says which are still there
// or can't be judged yet): a machine that's away keeps its spaces' folders.
export function prune(d, known) {
  const of = Object.fromEntries(Object.entries(d.of).filter(([space]) => known(space)));
  return Object.keys(of).length === Object.keys(d.of).length ? d : { ...d, of };
}
