// mm's local API (api.json under MEGAMIND_HOME, else ~/.config/megamind) and its hub proxy.
import { exec, home, readTextFile, window as appWindow } from "herdr";
import { join } from "path";

let root;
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
