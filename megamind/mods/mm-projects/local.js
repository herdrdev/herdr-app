// The local mm program and its background service, where mm's own installer puts them:
// ~/.local/bin/mm and the LaunchAgent br.com.ogtecnologia.megamind.mm on macOS;
// %LOCALAPPDATA%\Programs\Megamind\mm.exe and the task "Megamind mm" (or daemon.vbs) on Windows.
// mm-onboard and mm-projects keep byte-identical copies of this file.
import { exec, home, readTextFile, window } from "herdr";
import { join } from "path";

const LABEL = "br.com.ogtecnologia.megamind.mm";
const TASK = "Megamind mm";
const powershell = (script) => exec("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { timeout: 20000 });

// true / false, or null when this computer could not tell. Never runs mm itself.
export async function mmInstalled() {
  try {
    if (window()?.platform === "windows") {
      const r = await powershell("if (Test-Path -LiteralPath (Join-Path $env:LOCALAPPDATA 'Programs\\Megamind\\mm.exe') -PathType Leaf) { exit 0 }; exit 3");
      return r.code === 0 ? true : r.code === 3 ? false : null;
    }
    const r = await exec("/bin/sh", ["-c", 'test -x "$1"', "mm-installed", join(home(), ".local", "bin", "mm")], { timeout: 10000 });
    return r.code === 0 ? true : r.code === 1 ? false : null;
  } catch {
    return null;
  }
}

// Starts the installed background service again, the way its installer registered it. A running
// service is left alone (kickstart without -k). { ok } or { ok: false, reason: "no_service" | "unsupported" | "failed" }.
export async function mmResume() {
  const platform = window()?.platform;
  try {
    if (platform === "macos") {
      const plist = join(home(), "Library", "LaunchAgents", LABEL + ".plist");
      if (!(await readTextFile(plist).catch(() => null))) return { ok: false, reason: "no_service" };
      const uid = (await exec("/usr/bin/id", ["-u"], { timeout: 5000 })).stdout.trim();
      if (!/^\d+$/.test(uid)) return { ok: false, reason: "failed" };
      const domain = "gui/" + uid;
      if ((await exec("/bin/launchctl", ["kickstart", domain + "/" + LABEL], { timeout: 15000 })).code === 0) return { ok: true };
      // Not loaded (after a log-out or launchctl bootout): load the installer's definition once.
      return (await exec("/bin/launchctl", ["bootstrap", domain, plist], { timeout: 15000 })).code === 0 ? { ok: true } : { ok: false, reason: "failed" };
    }
    if (platform === "windows") {
      const r = await powershell(`$ErrorActionPreference = 'Stop'
if (Get-ScheduledTask -TaskName '${TASK}' -ErrorAction SilentlyContinue) { Start-ScheduledTask -TaskName '${TASK}'; exit 0 }
$vbs = Join-Path $env:LOCALAPPDATA 'Programs\\Megamind\\daemon.vbs'
if (-not (Test-Path -LiteralPath $vbs -PathType Leaf)) { exit 3 }
Start-Process -FilePath (Join-Path $env:WINDIR 'System32\\wscript.exe') -ArgumentList @('//B', ('"' + $vbs + '"'))
exit 0`);
      return r.code === 0 ? { ok: true } : { ok: false, reason: r.code === 3 ? "no_service" : "failed" };
    }
    return { ok: false, reason: "unsupported" };
  } catch {
    return { ok: false, reason: "failed" };
  }
}
