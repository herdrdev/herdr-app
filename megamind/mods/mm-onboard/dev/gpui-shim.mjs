// gpui-kit and gpui-base without GPUI: every builder records its id, text, tooltip and click handler.
export class View {}
function element(kind) {
  const node = { kind, id: "", children: [], click: null, tooltip: "" };
  const el = new Proxy(node, { get: (_, method) => {
    if (method === "node") return node;
    return (...args) => {
      if (method === "id") node.id = args[0];
      else if (method === "child") node.children.push(args[0]?.node ?? args[0]);
      else if (method === "children") node.children.push(...args[0].map((c) => c?.node ?? c));
      else if (method === "map") args[0](el);
      else if (method === "when" && args[0]) args[1](el);
      else if (method === "on_click") node.click = args[0];
      else if (method === "tooltip") node.tooltip = args[0];
      return el;
    };
  } });
  return el;
}
export const div = () => element("div");
export const svg = (path) => element("svg:" + path);
export const image = (path) => element("image:" + path);
export const v_flex = () => element("v");
export const h_flex = () => element("h");

export function textOf(n) {
  n = n?.node ?? n;
  if (n === null || n === undefined || n === false) return "";
  if (typeof n === "string" || typeof n === "number") return String(n);
  return (n.children ?? []).map(textOf).filter(Boolean).join(" ");
}
export function find(n, id) {
  n = n?.node ?? n;
  if (!n || typeof n !== "object") return null;
  if (n.id === id) return n;
  for (const c of n.children ?? []) { const f = find(c, id); if (f) return f; }
  return null;
}
export function ids(n, out = []) {
  n = n?.node ?? n;
  if (!n || typeof n !== "object") return out;
  if (n.id) out.push(n.id);
  for (const c of n.children ?? []) ids(c, out);
  return out;
}
