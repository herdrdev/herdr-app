// Desktop releases use the native updater. These adapters only run on this
// computer; never use a project's cwd, remote machine or inherited shell input.
const site = "https://megamind.ogtecnologia.com.br";
const agentRepo = "GabrielMendonca1/agent";
const versionPattern = /^v?\d{1,9}\.\d{1,9}\.\d{1,9}(?:-[a-zA-Z0-9][a-zA-Z0-9.-]{0,31})?$/;

function version(value) {
  if (typeof value !== "string" || !versionPattern.test(value)) throw new Error("Invalid version");
  return value;
}

// Pin the bootstrap itself, not just the artifacts it verifies. Review both
// installers before changing these hashes. The signed release can vary.
// megamind/mods/mm-projects/mm-bootstrap.js keeps the same two hashes.
const installMac = `set -eu
file=$(mktemp)
trap 'rm -f "$file"' EXIT
/usr/bin/curl -q -fsS --proto '=https' --max-time 30 -o "$file" ${site}/install.sh
hash=$(/usr/bin/shasum -a 256 "$file")
[ "\${hash%% *}" = f36b19d172af4cf459aeb087e03e700cdff96cb560d1793ae6198711b08a8343 ] || exit 42
unset MM_BASE_URL MM_TEST_PUBLIC_KEY MM_NO_AUTOSTART
MM_VERSION="$1" /bin/sh "$file"`;

const installWindows = `$ErrorActionPreference = 'Stop'
$file = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString() + '.ps1')
try {
  Invoke-WebRequest -UseBasicParsing -MaximumRedirection 0 -TimeoutSec 30 -Uri '${site}/install.ps1' -OutFile $file
  if ((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash -ne 'f5a31f521162d085809c1e530753facf78b99f8a8384bed4aab6d00ee9fe1546') { exit 42 }
  $env:MM_BASE_URL = $env:MM_TEST_PUBLIC_KEY = $env:MM_NO_AUTOSTART = $null
  & $file
} finally { Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue }`;

export function componentUpdates(platform, { exec, readTextFile, home }) {
  const win = platform === "windows";
  const powershell = (script, timeout) => command("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], timeout);
  async function command(program, args, timeout = 15000) {
    const result = await exec(program, args, { timeout });
    if (result.code !== 0) throw new Error("Command failed");
    return result.stdout.trim();
  }
  const get = (url) => command(win ? "curl.exe" : "/usr/bin/curl", [
    "-q", "-fsSL", "--proto", "=https", "--max-time", "12", "--max-filesize", "65536", url,
  ]);

  async function installed(id) {
    if (id === "mm") {
      const text = win
        ? await powershell(`& (Join-Path $env:LOCALAPPDATA 'Programs\\Megamind\\mm.exe') version; exit $LASTEXITCODE`)
        : await command(`${home()}/.local/bin/mm`, ["version"]);
      return { version: version(text) };
    }
    // `agent --version` reports Pi, not the Agent distribution. A local
    // overlay has no release tag; changing channels must be explicit.
    const active = JSON.parse(await readTextFile(`${home()}/.local/share/agent/active.json`));
    if (active?.release) {
      const { tag, repo, baseUrl } = active.release;
      return { version: version(tag), custom: repo !== agentRepo || Boolean(baseUrl) };
    }
    if (!active?.wrapper || !active.officialVersion) throw new Error("Missing Agent");
    return { local: true, version: `Local · Pi ${version(active.officialVersion)}` };
  }

  async function latest(id) {
    if (id === "mm") return version(await get(`${site}/mm/latest`));
    if (id === "desktop") {
      const data = JSON.parse(await get(`${site}/app-releases/app/latest.json`));
      const target = win ? "windows-x86_64" : "macos-aarch64";
      const tag = version(data.version);
      if (data.targets?.[target]?.url !== archive(tag)) throw new Error("No desktop release");
      return tag;
    }
    const data = JSON.parse(await get(`https://github.com/${agentRepo}/releases/latest/download/latest.json`));
    if (data.schema !== 1 || data.repo !== agentRepo || !data.assets?.[win ? "win32-x64" : "darwin-arm64"]?.assetId) {
      throw new Error("No Agent release");
    }
    return version(data.tag);
  }

  // Only used for a source build. Never replace a developer's app in place.
  function archive(tag) {
    const target = win ? "windows-x86_64" : "macos-aarch64";
    return `${site}/app-releases/app/${version(tag)}/herdr-app-${target}.tar.gz`;
  }

  async function apply(id, offer) {
    const tag = version(offer.latest);
    if (id === "desktop") {
      if (win) await powershell(`Start-Process '${archive(tag)}'`);
      else await command("/usr/bin/open", [archive(tag)]);
      return;
    }
    // Don't replace a newer install or another channel after a stale check.
    const current = await installed(id);
    if (current.custom || current.version !== offer.version) throw new Error("Installation changed");
    if (id === "mm") {
      // mm 0.5.0+ updates itself; "Update" asks it to do so now instead of reinstalling it.
      const clean = current.version.replace(/^v/, "").split(/[.-]/).map(Number);
      const selfUpdating = clean[0] > 0 || clean[1] >= 4;
      if (selfUpdating) {
        if (win) await powershell(`& (Join-Path $env:LOCALAPPDATA 'Programs\\Megamind\\mm.exe') update; exit $LASTEXITCODE`, 600000);
        else await command(`${home()}/.local/bin/mm`, ["update"], 600000);
      } else if (win) await powershell(`$env:MM_VERSION = '${tag}'\n${installWindows}`, 600000);
      else await command("/bin/sh", ["-c", installMac, "mm-install", tag], 600000);
    } else {
      // The Agent wrapper downloads and verifies its own signed artifacts.
      if (win) await powershell(`$env:AGENT_VERSION = '${tag}'; & (Join-Path $HOME '.local\\bin\\agent.cmd') update; exit $LASTEXITCODE`, 600000);
      else await command("/usr/bin/env", [`AGENT_VERSION=${tag}`, `${home()}/.local/bin/agent`, "update"], 600000);
    }
    const after = await installed(id);
    if (after.version.replace(/^v/, "") !== tag.replace(/^v/, "")) throw new Error("Version not confirmed");
    return after;
  }
  return { installed, latest, apply };
}
