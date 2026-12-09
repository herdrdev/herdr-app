param([switch]$Quiet, [string]$RegisterVersion)

$herdrUninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\Herdr'

function Register-HerdrUninstall($Destination, $Version, $RegistryPath = $herdrUninstallKey) {
    $shell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $uninstall = '"' + $shell + '" -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + (Join-Path $Destination 'uninstall.ps1') + '"'
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey($RegistryPath)
    try {
        $key.SetValue('DisplayName', 'Herdr')
        $key.SetValue('DisplayVersion', $Version)
        $key.SetValue('Publisher', 'Herdr, Inc.')
        $key.SetValue('InstallLocation', $Destination)
        $key.SetValue('DisplayIcon', '"' + (Join-Path $Destination 'herdr-app.exe') + '",0')
        $key.SetValue('UninstallString', $uninstall)
        $key.SetValue('QuietUninstallString', $uninstall + ' -Quiet')
        $key.SetValue('NoModify', 1)
        $key.SetValue('NoRepair', 1)
    } finally {
        $key.Close()
    }
}

function Get-HerdrInstallArtifacts($Destination) {
    $parent = Split-Path $Destination
    if (-not (Test-Path -LiteralPath $parent)) { return }
    $name = Split-Path $Destination -Leaf
    Get-ChildItem -LiteralPath $parent -Force | Where-Object {
        $_.Name -eq $name -or $_.Name -like "$name.old*" -or
        $_.Name -like "$name.new*" -or $_.Name -like "$name.install-*" -or
        $_.Name -eq "$name.download"
    }
}

function Remove-HerdrUserPath($Destination, $RegistryPath) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey($RegistryPath, $true)
    if (-not $key) { return }
    try {
        $raw = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($raw -isnot [string]) { return }
        $kept = ($raw -split ';' | Where-Object { $_.Trim().TrimEnd('\') -ine $Destination.TrimEnd('\') }) -join ';'
        if ($kept -cne $raw) {
            $key.SetValue('Path', $kept, $key.GetValueKind('Path'))
            # Notify Explorer and other applications without rewriting their PATH.
            [Environment]::SetEnvironmentVariable('HERDR_INSTALLING', '1', 'User')
            [Environment]::SetEnvironmentVariable('HERDR_INSTALLING', $null, 'User')
        }
    } finally {
        $key.Close()
    }
}

function Remove-HerdrApp($Destination, $Menu, $RegistryPath, $EnvironmentPath) {
    $dirs = @($Destination) + @(Get-HerdrInstallArtifacts $Destination | Where-Object PSIsContainer | ForEach-Object FullName)
    foreach ($process in Get-Process -Name 'herdr-app' -ErrorAction SilentlyContinue) {
        $path = $process.Path
        if (-not $path -or (Split-Path $path) -notin $dirs) { continue }
        if ($process.CloseMainWindow() -and $process.WaitForExit(3000)) { continue }
        if (-not $process.HasExited) {
            try { $process.Kill() }
            catch { if (-not $process.HasExited) { throw } }
            if (-not $process.WaitForExit(5000)) { throw "Herdr did not quit (PID $($process.Id))." }
        }
    }

    # Closing the app can apply an update. Enumerate again after it exits.
    # Remove the app binary and staging folders before unregistering so a failed
    # uninstall keeps its Installed Apps entry and uninstall.ps1 for retry.
    foreach ($artifact in Get-HerdrInstallArtifacts $Destination | Where-Object FullName -ne $Destination) {
        Remove-Item -LiteralPath $artifact.FullName -Recurse -Force
    }
    if (Test-Path -LiteralPath $Destination) {
        foreach ($item in Get-ChildItem -LiteralPath $Destination -Force | Where-Object Name -ne 'uninstall.ps1') {
            Remove-Item -LiteralPath $item.FullName -Recurse -Force
        }
    }

    if ($Menu -and (Test-Path -LiteralPath $Menu)) {
        Remove-Item -LiteralPath $Menu -Force
    }
    Remove-HerdrUserPath $Destination $EnvironmentPath
    [Microsoft.Win32.Registry]::CurrentUser.DeleteSubKeyTree($RegistryPath, $false)

    if (Test-Path -LiteralPath $Destination) {
        Remove-Item -LiteralPath $Destination -Recurse -Force
    }
}

# The source installer and tests use these functions without running removal.
if ($MyInvocation.InvocationName -eq '.') { return }
$ErrorActionPreference = 'Stop'
$dir = Join-Path $env:LOCALAPPDATA 'Programs\herdr-app'
if ($RegisterVersion) {
    Register-HerdrUninstall $dir $RegisterVersion
    return
}

# Windows won't remove a directory while it's a process's working directory.
Set-Location -LiteralPath ([IO.Path]::GetTempPath())
[IO.Directory]::SetCurrentDirectory((Get-Location).ProviderPath)
$programs = [Environment]::GetFolderPath('Programs')
$menu = if ($programs) { Join-Path $programs 'Herdr.lnk' }
try {
    Remove-HerdrApp $dir $menu $herdrUninstallKey 'Environment'
    if (-not $Quiet) {
        Write-Host 'Herdr was uninstalled. herdr-core is still installed so your terminals can keep running. To remove it too, close your terminals and delete %LOCALAPPDATA%\Programs\herdr-core.'
    }
} catch {
    if (-not $Quiet) {
        Write-Host "Could not uninstall Herdr: $_"
        if ([Environment]::UserInteractive) {
            try { Read-Host 'Press Enter to close' | Out-Null } catch {}
        }
    }
    throw
}
