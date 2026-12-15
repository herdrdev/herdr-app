$ErrorActionPreference = "Stop"
# The shipped installer's functions are the interface: this file installs what
# an end user installs, so the test crosses the same seam a release does.
. "$PSScriptRoot\..\distribution\install.ps1"

function Assert($Condition, $Message) {
    if (-not $Condition) { throw $Message }
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) "herdr-install-test-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    # --- The folder install behind a release archive: replacement and rollback.
    $source = Join-Path $tmp "source"
    New-Item -ItemType Directory -Path $source | Out-Null
    $destination = Join-Path $tmp "Programs\herdr-app"
    Set-Content -LiteralPath "$source\herdr-app.exe" -Value "first build"
    Set-Content -LiteralPath "$source\herdr-app.svg" -Value "icon"
    Set-Content -LiteralPath "$source\uninstall.ps1" -Value "uninstaller"
    Install-HerdrAppFolder $source $destination
    Assert (Test-Path "$destination\herdr-app.exe") "First install lost the binary"
    Assert ((Get-Content "$destination\herdr-app.exe") -eq "first build") "First install wrote the wrong binary"
    Assert ((Get-Content "$destination\herdr-app.svg") -eq "icon") "First install lost the icon"
    Assert (Test-Path "$destination\uninstall.ps1") "First install lost the uninstaller"

    Set-Content -LiteralPath "$source\herdr-app.exe" -Value "new build"
    Install-HerdrAppFolder $source $destination
    Assert ((Get-Content "$destination\herdr-app.exe") -eq "new build") "Replacement kept the old binary"
    Assert ((Get-ChildItem (Split-Path $destination) -Directory).Count -eq 1) "Replacement left temporary folders"

    # Fail the promotion, then the rollback too, using real moves otherwise.
    function Rename-Item {
        param($LiteralPath, $NewName)
        $script:moves++
        if ($script:failMoves -contains $script:moves) { throw "injected move failure $script:moves" }
        Microsoft.PowerShell.Management\Rename-Item -LiteralPath $LiteralPath -NewName $NewName
    }
    foreach ($failures in @(@(2), @(2, 3))) {
        $script:moves = 0
        $script:failMoves = $failures
        $errorText = $null
        try { Install-HerdrAppFolder $source $destination }
        catch { $errorText = $_.ToString() }
        Assert ($null -ne $errorText) "Failed installation reported success"
        if ($failures.Count -eq 1) {
            Assert ((Get-Content "$destination\herdr-app.exe") -eq "new build") "Rollback lost the previous build"
        } else {
            $backup = Get-ChildItem (Split-Path $destination) -Directory -Filter "herdr-app.old-*"
            Assert ($backup.Count -eq 1) "Failed rollback lost the backup"
            Assert ($errorText.Contains($backup.FullName)) "Failed rollback did not report the backup path"
            Assert ((Get-Content "$($backup.FullName)\herdr-app.exe") -eq "new build") "Failed rollback damaged the backup"
        }
        Assert (-not (Get-ChildItem (Split-Path $destination) -Directory -Filter "herdr-app.install-*")) "Failed install left staging files"
    }
    Write-Host "Installer file replacement and rollback checks passed."

    # --- The archive install: one path for a download and a local build.
    $packaged = Join-Path $tmp "packaged\herdr-app"
    New-Item -ItemType Directory -Path $packaged -Force | Out-Null
    Set-Content -LiteralPath "$packaged\herdr-app.exe" -Value "from archive"
    Set-Content -LiteralPath "$packaged\herdr-app.svg" -Value "icon"
    Set-Content -LiteralPath "$packaged\uninstall.ps1" -Value "uninstaller"
    $tar = Join-Path $env:SystemRoot "System32\tar.exe"
    $archive = Join-Path $tmp "app.tar.gz"
    Push-Location (Join-Path $tmp "packaged")
    try {
        & $tar -czf $archive "herdr-app"
        Assert ($LASTEXITCODE -eq 0) "Could not build the test archive"
    } finally { Pop-Location }

    $fromArchive = Join-Path $tmp "Programs\from-archive"
    Install-HerdrAppArchive $archive $fromArchive
    Assert ((Get-Content "$fromArchive\herdr-app.exe") -eq "from archive") "Archive install wrote the wrong binary"
    Assert (Test-Path "$fromArchive\uninstall.ps1") "Archive install lost the uninstaller"

    $notAnArchive = Join-Path $tmp "bad.tar.gz"
    Set-Content -LiteralPath $notAnArchive -Value "not a tar"
    $refused = $null
    try { Install-HerdrAppArchive $notAnArchive (Join-Path $tmp "Programs\never") }
    catch { $refused = $_.ToString() }
    Assert ($null -ne $refused) "An unreadable archive was accepted"
    Assert (-not (Test-Path (Join-Path $tmp "Programs\never"))) "An unreadable archive installed something"

    $missing = $null
    try { Install-HerdrAppArchive (Join-Path $tmp "nowhere.tar.gz") (Join-Path $tmp "Programs\never") }
    catch { $missing = $_.ToString() }
    Assert ($missing -like "*no archive at*") "A missing archive was not named"
    Write-Host "Installer archive checks passed."

    # --- Host architecture to release target.
    Assert ((Convert-HerdrHostArch "ARM64") -eq "windows-aarch64") "An Arm host did not get the Arm target"
    Assert ((Convert-HerdrHostArch "AMD64") -eq "windows-x86_64") "An x64 host did not get the x64 target"
    Assert ($null -eq (Convert-HerdrHostArch "ARM7")) "An unknown architecture was given a target"
    Write-Host "Installer architecture mapping checks passed."

    # --- The driver's own refusal, which only runs when the file is not dot-sourced.
    $installer = Get-Content -Raw (Join-Path $PSScriptRoot "..\distribution\install.ps1")
    $releases = Join-Path $tmp "releases"
    New-Item -ItemType Directory -Force (Join-Path $releases "app") | Out-Null
    '{"version":"9.9.9","targets":{}}' | Set-Content (Join-Path $releases "app\latest.json")
    $saved = @{ arch = $env:PROCESSOR_ARCHITECTURE; w6432 = $env:PROCESSOR_ARCHITEW6432; releases = $env:HERDR_RELEASES_URL; archive = $env:HERDR_APP_ARCHIVE }
    try {
        $env:HERDR_RELEASES_URL = "file:///" + ($releases -replace '\\', '/')
        $env:HERDR_APP_ARCHIVE = $null
        $env:PROCESSOR_ARCHITECTURE = "AMD64"
        $env:PROCESSOR_ARCHITEW6432 = $null
        $text = $null
        try { Invoke-Expression $installer | Out-Null } catch { $text = $_.Exception.Message }
        Assert ($null -ne $text -and $text.Contains("no build for windows-x86_64 yet")) "An x64 host did not ask for the x64 build"

        $env:PROCESSOR_ARCHITECTURE = "ARM7"
        $env:PROCESSOR_ARCHITEW6432 = "ARM7"
        $text = $null
        try { Invoke-Expression $installer | Out-Null } catch { $text = $_.Exception.Message }
        Assert ($null -ne $text -and $text.Contains("no build for ARM7 Windows yet")) "An unknown architecture without an archive was accepted"
    } finally {
        $env:PROCESSOR_ARCHITECTURE = $saved.arch
        if ($saved.w6432) { $env:PROCESSOR_ARCHITEW6432 = $saved.w6432 } else { Remove-Item Env:PROCESSOR_ARCHITEW6432 -ErrorAction SilentlyContinue }
        if ($saved.releases) { $env:HERDR_RELEASES_URL = $saved.releases } else { Remove-Item Env:HERDR_RELEASES_URL -ErrorAction SilentlyContinue }
        if ($saved.archive) { $env:HERDR_APP_ARCHIVE = $saved.archive } else { Remove-Item Env:HERDR_APP_ARCHIVE -ErrorAction SilentlyContinue }
    }
    Write-Host "Installer driver checks passed."
} finally {
    Remove-Item Function:Rename-Item -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $tmp -Recurse -Force
}
