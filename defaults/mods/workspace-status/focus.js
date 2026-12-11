import { layout, panes, run, setShared, shared } from "herdr";

// Focus mode hides the app chrome so the focused terminal fills the window. What it hid and
// whether it zoomed live in shared state, so leaving restores exactly that, even after a restart.
const MODE = "focus.mode";
const CHROME = ["rail", "sidebar", "tabs", "panel"];

function find(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = find(child, id);
    if (found) return found;
  }
  return null;
}

export function toggleFocus() {
  const mode = shared(MODE);
  if (mode) {
    for (const id of mode.hid) run("layout.show", { id });
    if (mode.zoomed && panes().find((p) => p.pane === mode.zoomed)?.zoomed) run("pane.zoom", { pane: mode.zoomed });
    return setShared(MODE, null);
  }
  const tree = layout();
  const hid = CHROME.filter((id) => find(tree, id) && !find(tree, id).hidden);
  for (const id of hid) run("layout.hide", { id });
  const cur = panes().find((p) => p.focused);
  const zoomed = Boolean(cur && !cur.zoomed && panes().filter((p) => p.tab === cur.tab).length > 1);
  if (zoomed) run("pane.zoom");
  setShared(MODE, { hid, zoomed: zoomed ? cur.pane : null });
}
