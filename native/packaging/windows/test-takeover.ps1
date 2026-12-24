<#
.SYNOPSIS
  Installs the classic app 1.5.0 as a user has it, then this build, and checks that the new app
  retires the old one (native/src/takeover.rs) without losing anything of the user's.

.DESCRIPTION
  For a throwaway machine (native.yml's windows-takeover job): it writes to the current user's
  registry, desktop and Start menu. The classic setup is the real one from the 1.5.0 release.

  Usage: native\packaging\windows\test-takeover.ps1 -Setup limusic-native-setup.exe
#>
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$Setup)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2

$failed = $false
function Check([string]$what, [bool]$ok) {
    if ($ok) { Write-Host "ok    $what" } else { Write-Host "::error::$what"; $script:failed = $true }
}
function Run([string]$exe, [string[]]$arguments) {
    # Waits, which PowerShell does not do by itself for an app with no console.
    $p = Start-Process -FilePath $exe -ArgumentList $arguments -PassThru
    if (-not $p.WaitForExit(180000)) { $p.Kill(); throw "$exe did not finish" }
    return $p.ExitCode
}
$shell = New-Object -ComObject WScript.Shell
function Target([string]$link) { return $shell.CreateShortcut($link).TargetPath }
function AppId([string]$link) {
    $folder = (New-Object -ComObject Shell.Application).Namespace((Split-Path $link))
    return $folder.ParseName((Split-Path $link -Leaf)).ExtendedProperty('System.AppUserModel.ID')
}

# What a limusic:// link starts, a Listen Together invite's.
function LinkCommand { return (Get-ItemProperty 'HKCU:\Software\Classes\limusic\shell\open\command').'(default)' }

$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\limusic'
$old = "$env:LOCALAPPDATA\limusic\limusic-app.exe"
$new = "$env:LOCALAPPDATA\Programs\Limusic Native\limusic-native.exe"
$desktop = Join-Path ([Environment]::GetFolderPath('Desktop')) 'limusic.lnk'
$menu = Join-Path ([Environment]::GetFolderPath('Programs')) 'limusic.lnk'
$pin = "$env:APPDATA\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\My music.lnk"
$profileFile = "$env:APPDATA\com.limusic.desktop\takeover-test.txt"

# The classic app with everything a user may have: launch at login, a profile, a desktop shortcut
# and a pinned button they renamed.
$classic = Join-Path $env:RUNNER_TEMP 'limusic-classic-setup.exe'
Invoke-WebRequest 'https://github.com/SimoHypers/limusic/releases/download/v1.5.0/limusic_1.5.0_x64-setup.exe' -OutFile $classic
if ((Get-FileHash $classic).Hash -ne 'B44B5A1F55FAF8D73D54AA58D16F8C6D229D5FA361DAEFD0C0B0F3EEF0A02ADE') { throw 'not the 1.5.0 setup' }
Check 'the classic setup ran' ((Run $classic @('/S')) -eq 0)
if (-not (Test-Path $old)) { throw "the classic app is not at $old" }
New-Item -ItemType Directory -Force -Path (Split-Path $profileFile), (Split-Path $pin) | Out-Null
Set-Content -Path $profileFile -Value 'mine'
if (-not (Test-Path $runKey)) { New-Item -Path $runKey | Out-Null }
Set-ItemProperty -Path $runKey -Name limusic -Value "`"$old`" --autostart"
if (-not (Test-Path $desktop)) {
    $link = $shell.CreateShortcut($desktop); $link.TargetPath = $old; $link.Save()
}
Copy-Item $desktop $pin
Write-Host "the classic shortcut's app id: '$(AppId $desktop)'"

Check "the classic app opens limusic:// links ($(LinkCommand))" ((LinkCommand) -eq "`"$old`" `"%1`"")
Check 'the native setup ran' ((Run (Resolve-Path $Setup).Path @('/S')) -eq 0)
Check 'the native app starts' ((Run $new @('--self-check')) -eq 0)
Check 'the setup left the classic app alone' (Test-Path $old)
Check 'the Start menu entry opens the new app' ((Target $menu) -eq $new)
Check "the new app opens limusic:// links ($(LinkCommand))" ((LinkCommand) -eq "`"$new`" `"%1`"")

Check 'the takeover ran' ((Run $new @('--take-over')) -eq 0)
Check "the classic app's uninstall entry is gone" (-not (Test-Path $entry))
# Its uninstaller deletes the folder last thing, after the entry.
for ($i = 0; $i -lt 20 -and (Test-Path (Split-Path $old)); $i++) { Start-Sleep -Milliseconds 500 }
Check "the classic app's folder is gone" (-not (Test-Path (Split-Path $old)))
Check 'the profile is untouched' ((Get-Content $profileFile) -eq 'mine')
$login = (Get-ItemProperty -Path $runKey).limusic
Check "launch at login starts the new app ($login)" ($login -like '*limusic-native.exe* --autostart')
foreach ($link in $desktop, $pin) {
    $name = Split-Path $link -Leaf
    Check "$name opens the new app" ((Target $link) -eq $new)
    Check "$name has no app id of the classic app's" (-not (AppId $link))
}
Check 'the Start menu entry is still there' ((Target $menu) -eq $new)
Check 'it still opens limusic:// links' ((LinkCommand) -eq "`"$new`" `"%1`"")
Check 'a second takeover has nothing to do' ((Run $new @('--take-over')) -eq 0)

if ($failed) { exit 1 }
