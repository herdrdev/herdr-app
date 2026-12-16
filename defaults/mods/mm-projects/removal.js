// Deleting a shared space from its company hub. The close dialog (confirm mod) and the
// Spaces list only queue the request in shared "mm.spaceRemovals"; this copy of the catalog,
// which always runs, sends it through the local mm as the account that asked. Only the
// owner can delete: the hub refuses anyone else. A local space that is still open stays
// on this computer as Only me; a closed one forgets its link.
import { notify, setShared, shared, spaces } from "herdr";
import { mmCall } from "./mm.js";

export const QUEUE = "mm.spaceRemovals";
const STALE = 10 * 60 * 1000; // a request nobody could send in this long is dropped, never sent later
const esc = encodeURIComponent;
const same = (a, b) => a.account === b.account && a.slug === b.slug && a.id === b.id;

// Records that point at the deleted hub space: kept without the hub when their space is open here.
export function unlink(account, slug, id) {
  const records = shared("mm.spaces") ?? {}, open = new Set(spaces().filter(s => !s.machine).map(s => s.id));
  const next = {};
  let changed = false;
  for (const [key, r] of Object.entries(records)) {
    if (r?.hub?.id !== id || r.hub.account !== account || r.company !== slug) { next[key] = r; continue; }
    changed = true;
    let local = null;
    try { const k = JSON.parse(key); if (Array.isArray(k) && k[0] === account) local = k[1]; } catch {}
    if (local && open.has(local) && !r.noCheckout) {
      const { hub: _hub, ...rest } = r;
      next[key] = { ...rest, shared: false };
    }
  }
  if (changed) setShared("mm.spaces", next);
}

export function queueRemoval(req) {
  const queue = (shared(QUEUE) ?? []).filter(r => !same(r, req));
  setShared(QUEUE, [...queue, { ...req, at: Date.now() }]);
}

// Sends what this account asked for. Returns how many requests were handled.
export async function removeQueued(api, account) {
  const now = Date.now(), queue = shared(QUEUE) ?? [];
  if (!queue.length) return 0;
  const fresh = queue.filter(r => now - (r.at ?? 0) < STALE);
  if (fresh.length !== queue.length) setShared(QUEUE, fresh);
  let done = 0;
  for (const r of fresh.filter(r => r.account === account && r.slug && r.id)) {
    let failed = null;
    try { await mmCall(api, "DELETE", `/v1/companies/${esc(r.slug)}/spaces/${esc(r.id)}`, undefined, account); }
    catch (e) { if (e.status !== 404) failed = e; } // already gone counts as done
    setShared(QUEUE, (shared(QUEUE) ?? []).filter(x => !same(x, r)));
    done++;
    if (!failed) { unlink(account, r.slug, r.id); continue; }
    notify({ title: "Could not delete the shared space", level: "error",
      body: (r.name || "The space") + ": " + (failed.status === 403 ? "only its owner can delete it." : failed.message) });
  }
  return done;
}
