# Builds this checkout and installs it for the current Windows user.
#
# The install itself lives in distribution/install.ps1, so a release download
# and a local build share one implementation. Dot-sourcing this file exposes
# nothing: the functions come from the shipped installer.

if ($MyInvocation.InvocationName -eq '.') { return }
$ErrorActionPreference = "Stop"

. "$PSScriptRoot\..\distribution\install.ps1"
. "$PSScriptRoot\..\distribution\uninstall.ps1"
if ($env:OS -ne "Windows_NT") { throw "This installer requires Windows." }

Push-Location "$PSScriptRoot\.."
try {
    cargo build --release --locked --target-dir target
    if ($LASTEXITCODE) { throw "Herdr build failed (exit $LASTEXITCODE)." }
    $dir = Join-Path $env:LOCALAPPDATA "Programs\herdr-app"
    # Assemble the same shape a release archive has, then install it the same way.
    $stage = Join-Path ([IO.Path]::GetTempPath()) "herdr-dev-install-$PID"
    New-Item -ItemType Directory -Force $stage | Out-Null
    try {
        Copy-Item "target\release\herdr-app.exe" $stage
        Copy-Item "assets\icons\herdr-ui-icon-clean.svg" "$stage\herdr-app.svg"
        Copy-Item "distribution\uninstall.ps1" $stage
        Install-HerdrAppFolder $stage $dir
    } finally {
        Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
    }
    $version = cargo pkgid --locked -p herdr-app
    if ($LASTEXITCODE) { throw "Could not read Herdr's package version (exit $LASTEXITCODE)." }
} finally {
    Pop-Location
}

$menu = Join-Path ([Environment]::GetFolderPath("Programs")) "Herdr.lnk"
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($menu)
$link.TargetPath = Join-Path $dir "herdr-app.exe"
$link.WorkingDirectory = $env:USERPROFILE
$link.Description = "Terminals and coding agents that keep running"
$link.Save()

# Keep literal %VARIABLES% and the existing registry value type in PATH.
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment", $true)
try {
    $raw = [string]$key.GetValue("Path", "", [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $listed = $raw -split ";" | Where-Object { $_.Trim().TrimEnd("\\") -ieq $dir.TrimEnd("\\") }
    if (-not $listed) {
        $kind = if ($key.GetValueNames() -contains "Path") { $key.GetValueKind("Path") } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }
        $key.SetValue("Path", $(if ($raw) { "$($raw.TrimEnd(';'));$dir" } else { $dir }), $kind)
        [Environment]::SetEnvironmentVariable("HERDR_INSTALLING", "1", "User")
        [Environment]::SetEnvironmentVariable("HERDR_INSTALLING", $null, "User")
    }
} finally {
    $key.Close()
}
if (($env:Path -split ";") -notcontains $dir) { $env:Path += ";$dir" }
Register-HerdrUninstall $dir ($version -replace '^.*#(?:.*@)?', '')
Write-Host "Installed herdr-app. Quit and reopen Herdr to use the new build."
