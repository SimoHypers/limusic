# Build Limusic (release) and run it. Windows, from a Developer PowerShell for VS.
#   .\build.ps1 -MpvDir C:\path\to\mpv-dev      (folder containing libmpv-2.dll)
#   add -NoRun to build only
param([Parameter(Mandatory)][string]$MpvDir, [switch]$NoRun)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

function Check($what) { if ($LASTEXITCODE -ne 0) { throw "$what failed ($LASTEXITCODE)" } }
foreach ($c in 'cargo', 'node', 'pnpm', 'dumpbin', 'lib') {
    if (-not (Get-Command $c -ErrorAction SilentlyContinue)) {
        throw "'$c' not found. Use a Developer PowerShell for VS; see docs\BUILD-PLATFORMS.md"
    }
}
$MpvDir = (Resolve-Path $MpvDir).Path
$dll = Join-Path $MpvDir 'libmpv-2.dll'
if (-not (Test-Path $dll)) { throw "libmpv-2.dll not found in $MpvDir" }

# MSVC needs an import library, which the mpv download does not include.
if (-not (Test-Path (Join-Path $MpvDir 'mpv.lib'))) {
    $names = dumpbin /exports $dll |
        Select-String -Pattern '^\s+\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]+\s+(\w+)' |
        ForEach-Object { $_.Matches[0].Groups[1].Value }
    $def = Join-Path $MpvDir 'mpv.def'
    @('EXPORTS') + ($names | ForEach-Object { "    $_" }) | Set-Content $def -Encoding ascii
    lib "/def:$def" /name:libmpv-2.dll "/out:$(Join-Path $MpvDir 'mpv.lib')" /machine:x64
    Check 'lib'
}
Copy-Item $dll src-tauri\libmpv-2.dll -Force
# LIB rather than RUSTFLAGS, which would replace the repository's own linker flags.
$env:LIB = "$MpvDir;$env:LIB"

cargo tauri --version *> $null
if ($LASTEXITCODE -ne 0) { cargo install tauri-cli --version '^2' --locked; Check 'tauri-cli install' }
Push-Location ui
pnpm install --frozen-lockfile; Check 'pnpm install'
Pop-Location
cargo tauri build --no-bundle; Check 'build'

Copy-Item $dll target\release\libmpv-2.dll -Force
$exe = Join-Path $PSScriptRoot 'target\release\limusic-app.exe'
Write-Host "built: $exe"
if (-not $NoRun) { & $exe }
