$ErrorActionPreference = "Stop"
. "$PSScriptRoot\install-windows.ps1"

function Assert($Condition, $Message) {
    if (-not $Condition) { throw $Message }
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) "herdr-install-test-$([guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $binary = Join-Path $tmp "build.exe"
    $icon = Join-Path $tmp "icon.svg"
    $destination = Join-Path $tmp "Programs\herdr-app"
    Set-Content -LiteralPath $binary -Value "first build"
    Set-Content -LiteralPath $icon -Value "icon"
    Install-HerdrAppFiles $binary $icon $destination
    Assert ((Get-Content "$destination\herdr-app.exe") -eq "first build") "First install lost the binary"
    Assert ((Get-Content "$destination\herdr-app.svg") -eq "icon") "First install lost the icon"
    Assert (Test-Path "$destination\uninstall.ps1") "First install lost the uninstaller"

    Set-Content -LiteralPath $binary -Value "new build"
    Install-HerdrAppFiles $binary $icon $destination
    Assert ((Get-Content "$destination\herdr-app.exe") -eq "new build") "Replacement kept the old binary"
    Assert ((Get-ChildItem (Split-Path $destination)).Count -eq 1) "Replacement left temporary files"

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
        try { Install-HerdrAppFiles $binary $icon $destination }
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

    # The release installer runs as one script; load only the functions tested.
    $installer = (Resolve-Path "$PSScriptRoot\..\distribution\install.ps1").Path
    $ast = [Management.Automation.Language.Parser]::ParseFile($installer, [ref]$null, [ref]$null)
    foreach ($name in "Expand-HerdrArchive", "Set-HerdrShortcut") {
        $function = $ast.Find({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name }, $true)
        Assert $function "The installer has no $name"
        . ([scriptblock]::Create($function.Extent.Text))
    }

    # Code points, not letters: Windows PowerShell reads this file as ANSI too.
    $user = Join-Path $tmp ("Testi" + [char]0x10D + [char]0x65E5)
    $tar = Join-Path $env:SystemRoot "System32\tar.exe"
    New-Item -ItemType Directory -Path "$user\herdr-app", "$user\menu" | Out-Null
    $exe = "$user\herdr-app\herdr-app.exe"
    Set-Content -LiteralPath $exe -Value "release build"
    Push-Location -LiteralPath $user
    try { & $tar -czf app.tar.gz herdr-app } finally { Pop-Location }
    Remove-Item -LiteralPath "$user\herdr-app" -Recurse -Force
    Expand-HerdrArchive $user
    Assert ($LASTEXITCODE -eq 0 -and (Get-Content -LiteralPath $exe) -eq "release build") "The archive didn't unpack"

    # The second pass is a reinstall over the first shortcut.
    foreach ($target in "$user\old.exe", $exe) {
        Set-HerdrShortcut "$user\menu\Herdr.lnk" $target
        $link = (New-Object -ComObject Shell.Application).NameSpace("$user\menu").ParseName("Herdr.lnk").GetLink
        Assert ($link.Path -ceq $target) "The shortcut points to $($link.Path)"
        Assert ($link.WorkingDirectory -ceq $env:USERPROFILE) "The shortcut starts in $($link.WorkingDirectory)"
    }
    Write-Host "Installer checks for a user name outside the ANSI code page passed."
} finally {
    Remove-Item Function:Rename-Item -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $tmp -Recurse -Force
}
