# Installs the Herdr app on Windows, and herdr-core if there's none yet:
#
#   powershell -c "irm https://releases.herdr.dev/app/install.ps1 | iex"
#
# The app into %LOCALAPPDATA%\Programs\herdr-app (added to your PATH for
# `herdr-app`), Herdr in the Start menu. The core, with its own installer,
# only if none is there yet; the app keeps it current after that. Running it
# again updates the app (an open one keeps running until it quits). No admin
# needed. HERDR_RELEASES_URL points elsewhere (tests).
#
# The host's architecture is mapped to a release target rather than gated on:
# ARM64 gets windows-aarch64, AMD64 keeps windows-x86_64. HERDR_APP_ARCHIVE
# names a locally built .tar.gz to install instead of downloading one (same
# layout as a release archive: herdr-app/herdr-app.exe), which is how an
# architecture with no published build installs at all. Where the bytes come
# from is decided first; the target only names them.
#
# The functions above the guard are the interface: dot-source this file and
# call them (scripts/install-windows.ps1 and the installer tests do). Fetched
# with `irm | iex` the guard is false and the driver below runs, in its own
# scope so it cannot set the caller's variables.

function Fail($why) { throw "herdr: $why" }

# Host architecture to release target. Unknown is $null rather than a failure:
# a local archive can still install where no release target exists, and only
# the download path needs a name.
function Convert-HerdrHostArch([string] $HostArch) {
    switch ($HostArch) {
        "ARM64" { return "windows-aarch64" }
        "AMD64" { return "windows-x86_64" }
        default { return $null }
    }
}

# Stage a copy of a folder and promote it. Renaming leaves an already running
# app alive; a failed promotion puts the previous build back.
function Install-HerdrAppFolder([string] $Source, [string] $Destination) {
    $ErrorActionPreference = "Stop"
    $Destination = [IO.Path]::GetFullPath($Destination)
    $stage = "$Destination.install-$([guid]::NewGuid().ToString('N'))"
    $backup = "$Destination.old-$([guid]::NewGuid().ToString('N'))"
    $installed = $false
    try {
        New-Item -ItemType Directory -Path $stage -Force | Out-Null
        Copy-Item -Path (Join-Path $Source "*") -Destination $stage -Recurse -Force
        if (Test-Path -LiteralPath $Destination) {
            Rename-Item -LiteralPath $Destination -NewName (Split-Path $backup -Leaf)
        }
        try {
            Rename-Item -LiteralPath $stage -NewName (Split-Path $Destination -Leaf)
        } catch {
            $installError = $_
            if (Test-Path -LiteralPath $backup) {
                try {
                    Rename-Item -LiteralPath $backup -NewName (Split-Path $Destination -Leaf)
                } catch {
                    throw "Installation failed: $installError. Could not restore the previous build at ${backup}: $_"
                }
            }
            throw $installError
        }
        $installed = $true
    } finally {
        if (Test-Path -LiteralPath $stage) {
            Remove-Item -LiteralPath $stage -Recurse -Force
        }
        if ($installed -and (Test-Path -LiteralPath $backup)) {
            try { Remove-Item -LiteralPath $backup -Recurse -Force }
            catch { Write-Warning "Previous build remains at $backup. Remove it after quitting Herdr." }
        }
    }
}

# Unpack an archive and install what is inside it. The one install path for
# both a download and a locally built file.
function Install-HerdrAppArchive([string] $Archive, [string] $Destination) {
    if (-not (Test-Path -LiteralPath $Archive)) { Fail "no archive at $Archive" }
    # Windows' own tar: Git Bash's, often first on PATH, takes C:\ for a remote host.
    $tar = Join-Path $env:SystemRoot "System32\tar.exe"
    if (-not (Test-Path $tar)) { Fail "needs tar.exe (Windows 10 1803 or newer)" }
    $work = Join-Path ([IO.Path]::GetTempPath()) "herdr-unpack-$([guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Force $work | Out-Null
    try {
        $unpacked = & $tar -xzf $Archive -C $work 2>&1
        if ($LASTEXITCODE -or -not (Test-Path (Join-Path $work "herdr-app\herdr-app.exe"))) {
            $why = if ($unpacked) { ($unpacked -join " ").Trim() } else { "no herdr-app folder inside it" }
            Fail "the archive holds no complete app: $why"
        }
        Install-HerdrAppFolder (Join-Path $work "herdr-app") $Destination
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Dot-sourcing loads the functions and nothing else.
if ($MyInvocation.InvocationName -eq '.') { return }

# Its own scope: under `irm | iex` it would otherwise set the caller's variables.
& {
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$releases = if ($env:HERDR_RELEASES_URL) { $env:HERDR_RELEASES_URL.TrimEnd("/") } else { "https://releases.herdr.dev" }
$dir = Join-Path $env:LOCALAPPDATA "Programs\herdr-app"
$arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
$target = Convert-HerdrHostArch $arch
$localArchive = $env:HERDR_APP_ARCHIVE
if (-not (Get-Command curl.exe -ErrorAction SilentlyContinue)) {
    Fail "needs curl.exe (Windows 10 1803 or newer)"
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) "herdr-install-$PID"
New-Item -ItemType Directory -Force $tmp | Out-Null
try {
    if ($localArchive) {
        # A file the person built: no manifest, no checksum, no target needed.
        if (-not (Test-Path -LiteralPath $localArchive)) { Fail "no archive at $localArchive" }
        $version = "local build"
        $label = if ($target) { $target } else { "this machine" }
        $archive = $localArchive
        Write-Host "Installing Herdr ($version) for $label from $localArchive..."
    } else {
        if (-not $target) { Fail "no build for $arch Windows yet" }
        curl.exe -fsSL "$releases/app/latest.json" -o "$tmp\latest.json"
        if ($LASTEXITCODE) { Fail "cannot reach $releases" }
        $m = Get-Content -Raw "$tmp\latest.json" | ConvertFrom-Json
        $t = $m.targets.$target
        if (-not $t.url -or -not $t.sha256) { Fail "no build for $target yet" }
        $version = $m.version

        # Tells the release server's download counter a new install from a
        # reinstall; the file is the same either way. Only plain URLs on the
        # release server in use are marked: one with a query or fragment (a
        # mirror's signed URL) is fetched exactly as the manifest gives it.
        $src = if (Test-Path $dir) { "reinstall" } else { "install" }
        $plain = $t.url.StartsWith("$releases/", [StringComparison]::Ordinal) -and $t.url.IndexOfAny([char[]]"?;#") -lt 0
        $download = if ($plain) { "$($t.url)?src=$src" } else { $t.url }

        Write-Host "Installing Herdr $version for $target..."
        curl.exe -fsSL $download -o "$tmp\app.tar.gz"
        if ($LASTEXITCODE) { Fail "download failed: $($t.url)" }
        # .NET, not Get-FileHash: that one fails when PowerShell 7 starts 5.1.
        $stream = [IO.File]::OpenRead("$tmp\app.tar.gz")
        try { $got = -join ([Security.Cryptography.SHA256]::Create().ComputeHash($stream) | ForEach-Object { $_.ToString("x2") }) } finally { $stream.Close() }
        if ($got -ne $t.sha256) { Fail "the download is damaged (checksum mismatch); try again" }
        $archive = "$tmp\app.tar.gz"
    }

    Install-HerdrAppArchive $archive $dir

    $exe = Join-Path $dir "herdr-app.exe"
    $menu = Join-Path ([Environment]::GetFolderPath("Programs")) "Herdr.lnk"
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($menu)
    $link.TargetPath = $exe
    $link.WorkingDirectory = $env:USERPROFILE
    $link.Description = "Terminals and coding agents that keep running"
    $link.Save()

    # Older archives from release mirrors may not include an uninstaller.
    $uninstaller = Join-Path $dir "uninstall.ps1"
    if (Test-Path -LiteralPath $uninstaller) {
        $powershell = Join-Path $env:SystemRoot "System32\WindowsPowerShell\v1.0\powershell.exe"
        & $powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $uninstaller -RegisterVersion $version
        if ($LASTEXITCODE) {
            Write-Warning "Herdr was installed, but its Installed Apps entry could not be registered (exit $LASTEXITCODE)."
        }
    }

    # The raw user PATH, so %VARIABLES% in it stay unexpanded and keep their type.
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
    $raw = [string]$key.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $listed = $raw -split ";" | Where-Object { $_.Trim().TrimEnd("\") -ieq $dir.TrimEnd("\") }
    if (-not $listed) {
        $kind = if ($key.GetValueNames() -contains "Path") { $key.GetValueKind("Path") } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
        $key.SetValue("Path", $(if ($raw) { "$($raw.TrimEnd(';'));$dir" } else { $dir }), $kind)
        # Setting any user variable tells running programs the environment changed.
        [Environment]::SetEnvironmentVariable("HERDR_INSTALLING", "1", "User")
        [Environment]::SetEnvironmentVariable("HERDR_INSTALLING", $null, "User")
    }
    $key.Close()
    if (($env:Path -split ";") -notcontains $dir) { $env:Path += ";$dir" }

    # The core: installed only if there's none yet. One that's already there
    # is left alone; the app updates it.
    $core = Join-Path $env:LOCALAPPDATA "Programs\herdr-core\herdr-core.exe"
    if (-not (Test-Path $core) -and -not (Get-Command herdr-core -ErrorAction SilentlyContinue)) {
        try {
            $env:HERDR_RELEASES_URL = $releases
            Invoke-RestMethod "$releases/core/install.ps1" | Invoke-Expression
        } catch {
            Write-Host "herdr-core didn't install; Herdr will offer it when it opens."
        }
    }

    Write-Host "Herdr is installed. Open it from the Start menu, or run: herdr-app"
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
}
