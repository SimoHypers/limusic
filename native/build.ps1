# Build the native app and run it. Windows, MSVC toolchain.
#   .\build.ps1 -MpvDir C:\path\to\mpv-dev   (needs libmpv-2.dll and mpv.lib; the parent folder's
#   build.ps1 generates mpv.lib, and docs\BUILD-PLATFORMS.md shows how by hand)
param([Parameter(Mandatory)][string]$MpvDir, [switch]$NoRun)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$MpvDir = (Resolve-Path $MpvDir).Path
foreach ($f in 'libmpv-2.dll', 'mpv.lib') {
    if (-not (Test-Path (Join-Path $MpvDir $f))) { throw "$f not found in $MpvDir" }
}
$env:LIB = "$MpvDir;$env:LIB"
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "build failed ($LASTEXITCODE)" }
Copy-Item (Join-Path $MpvDir 'libmpv-2.dll') target\release\ -Force
if (-not $NoRun) { & .\target\release\limusic-native.exe }
