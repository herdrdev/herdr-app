// mm's local API (api.json under MEGAMIND_HOME, else ~/.config/megamind) and its hub proxy.
import { exec, home, readTextFile, window as appWindow } from "herdr";
import { join } from "path";

let root;
export const signedOut = "Megamind signed you out.";
export const old = "This company's hub has no chat yet. Update the hub.";
export async function endpoint() {
  if (!root) {
    const win = appWindow()?.platform === "windows";
    const env = await (win ? exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", "[Console]::Write($env:MEGAMIND_HOME)"]) : exec("printenv", ["MEGAMIND_HOME"]));
    if (env.code !== 0 && (win || env.code !== 1)) throw Error("Could not find mm.");
    const dir = env.stdout.trim();
    if (dir && !(win ? /^(?:[a-z]:[\\/]|\\\\)/i : /^\//).test(dir)) throw Error("MEGAMIND_HOME must be an absolute path.");
    root = dir || join(home(), ".config", "megamind");
  }
  const ep = JSON.parse((await readTextFile(join(root, "mm", "api.json"))) || "null");
  if (ep && (!/^http:\/\/127\.0\.0\.1:\d+$/.test(ep.url) || !ep.token)) throw Error("Invalid mm address.");
  return ep;
}

// call(path, method?, data?) as the signed-in account of `email`; 501 = the company hub is too old.
export async function connect(email) {
  const ep = await endpoint();
  if (!ep) throw Error("The local mm is not available.");
  const request = async (path, method = "GET", data, account) => {
    const r = await fetch(ep.url + path, { method, body: data && JSON.stringify(data), headers: { Authorization: "Bearer " + ep.token,
      ...(account && { "Megamind-Account": account }), ...(data && { "Content-Type": "application/json" }) } });
    if (!r.ok) {
      const e = r.status === 409 ? await r.json().catch(() => null) : null, code = e?.error;
      throw Error(r.status === 501 ? old : r.status === 410 ? "Pass expired or revoked." : code === "account_changed" ? "Megamind is reconnecting. Try again in a moment."
        : code === "hub_rejected" ? "The hub refused it" + (e.hub?.message ? ": " + e.hub.message : ".") // an outbox answer stays as a draft
        : r.status === 409 ? "Conflict on the hub. Refresh and try again." : `mm could not finish the request (${r.status}).`);
    }
    return r.json();
  };
  const st = await request("/v1/status");
  if (!st.signed_in) throw Error(signedOut);
  if (!st.account?.id || st.account.email !== email) throw Error("The account changed. Wait for the catalog to refresh.");
  return (path, method, data) => request(path, method, data, st.account.id);
}
