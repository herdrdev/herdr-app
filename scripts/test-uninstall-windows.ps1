$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\..\distribution\uninstall.ps1"

function Assert($Condition, $Message) {
    if (-not $Condition) { throw $Message }
}

$id = [guid]::NewGuid().ToString('N')
$tmp = Join-Path ([IO.Path]::GetTempPath()) "herdr uninstall test-$id"
$registry = "Software\HerdrTest-$id"
$envKey = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("$registry\Environment")
try {
    $destination = Join-Path $tmp 'Programs\herdr-app'
    foreach ($kind in 'ExpandString', 'String') {
        $menu = if ($kind -eq 'ExpandString') { Join-Path $tmp 'Herdr.lnk' }
        $kept = '%USERPROFILE%\bin;;C:\other;'
        $envKey.SetValue('Path', "$kept;$destination\;C:\other\herdr-app;$destination", $kind)
        foreach ($suffix in '', '.old', '.old-backup', '.new', '.install-stage', '-other') {
            New-Item -ItemType Directory -Path "$destination$suffix" -Force | Out-Null
        }
        if ($menu) { New-Item -ItemType File -Path $menu -Force | Out-Null }
        New-Item -ItemType File -Path "$destination.new.json" -Force | Out-Null
        New-Item -ItemType File -Path "$destination.download" -Force | Out-Null
        Register-HerdrUninstall $destination '1.2.3' "$registry\Uninstall"
        $entry = Get-ItemProperty "HKCU:\$registry\Uninstall"
        Assert ($entry.DisplayName -eq 'Herdr') 'Display name missing'
        Assert ($entry.DisplayVersion -eq '1.2.3') 'Display version missing'
        Assert ($entry.InstallLocation -eq $destination) 'Install location missing'
        Assert ($entry.DisplayIcon.Contains("$destination\herdr-app.exe")) 'Display icon missing'
        Assert ($entry.UninstallString.EndsWith('"' + "$destination\uninstall.ps1" + '"')) 'Bad uninstall command'
        Assert ($entry.QuietUninstallString -eq ($entry.UninstallString + ' -Quiet')) 'Quiet command missing'
        Assert ($entry.NoModify -eq 1 -and $entry.NoRepair -eq 1) 'Uninstall flags missing'

        Remove-HerdrApp $destination $menu "$registry\Uninstall" "$registry\Environment"
        $raw = $envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        Assert ($raw -ceq "$kept;C:\other\herdr-app") "Unrelated PATH entries changed: $raw"
        Assert ($envKey.GetValueKind('Path') -eq $kind) 'PATH registry type changed'
        Assert (-not (Test-Path "HKCU:\$registry\Uninstall")) 'Installed Apps entry remains'
        if ($menu) { Assert (-not (Test-Path $menu)) 'Start menu shortcut remains' }
        $left = @(Get-ChildItem (Split-Path $destination) -Name)
        Assert ($left.Count -eq 1 -and $left[0] -eq 'herdr-app-other') 'Cleanup removed a neighbor or left an install artifact'
    }
    Remove-Item -LiteralPath (Split-Path $destination) -Recurse -Force
    $envKey.SetValue('Path', "$kept;$destination", 'ExpandString')
    Register-HerdrUninstall $destination '1.2.3' "$registry\Uninstall"
    Remove-HerdrApp $destination $null "$registry\Uninstall" "$registry\Environment"
    Assert (-not (Test-Path "HKCU:\$registry\Uninstall")) 'Orphaned Installed Apps entry remains'
    $raw = $envKey.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    Assert ($raw -ceq $kept) 'Orphaned PATH entry remains'
    Write-Host 'Uninstall registration, folder cleanup, missing install parent, and raw PATH checks passed.'
} finally {
    $envKey.Close()
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($registry, $false)
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force }
}
