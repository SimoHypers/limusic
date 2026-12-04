# Fetches the libmpv build the Windows releases ship and makes the MSVC import library the link
# needs, in .libmpv at the repo root. Run it from the repo root; native.yml runs it the same way.
#
# The dev package has the DLL and a MinGW import library (libmpv.dll.a) that the MSVC linker cannot
# read, and no .def file, so the .def is made from the DLL's own export table. Same steps as
# checks.yml and windows-release.yml: keep the URL and hash in sync with them.
$ErrorActionPreference = "Stop"
$url = "https://github.com/SimoHypers/limusic/releases/download/deps/libmpv-2-x86_64-20260610-git-304426c.7z"
$sha = "af708edcdf6ed12ac7b2bb31b4cbeba0bf7d4eef345a715ef5de782c0ddd6671"
$dir = Join-Path (Get-Location) ".libmpv"

New-Item -ItemType Directory -Force -Path $dir | Out-Null
curl.exe -fsSL -o "$dir\mpv-dev.7z" $url
if ((Get-FileHash "$dir\mpv-dev.7z" -Algorithm SHA256).Hash -ne $sha) { throw "mpv-dev.7z does not match the pinned hash" }

# 7-Zip: on GitHub's runners already, elsewhere from 7-zip.org or `winget install 7zip.7zip`.
$7z = (Get-Command 7z -ErrorAction SilentlyContinue).Source
if (-not $7z) { $7z = "$env:ProgramFiles\7-Zip\7z.exe" }
if (-not (Test-Path $7z)) { throw "7-Zip not found: install it (winget install 7zip.7zip)" }
& $7z x "$dir\mpv-dev.7z" -o"$dir" -y | Out-Null
if (-not (Test-Path "$dir\libmpv-2.dll")) { throw "libmpv-2.dll not found in the dev package" }

# dumpbin and lib come with the C++ build tools.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -products * -property installationPath
Import-Module "$vs\Common7\Tools\Microsoft.VisualStudio.DevShell.dll"
Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64'

Push-Location $dir
try {
  $names = & dumpbin /exports libmpv-2.dll |
    Select-String -Pattern '^\s+\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]+\s+(\w+)' |
    ForEach-Object { $_.Matches[0].Groups[1].Value }
  if ($names.Count -lt 50) { throw "parsed only $($names.Count) exports from libmpv-2.dll" }
  @("EXPORTS") + ($names | ForEach-Object { "    $_" }) | Set-Content -Path mpv.def -Encoding ascii
  & lib /def:mpv.def /name:libmpv-2.dll /out:mpv.lib /machine:x64
  if (-not (Test-Path mpv.lib)) { throw "lib.exe did not produce mpv.lib" }
} finally {
  Pop-Location
}
Write-Host "libmpv ready in $dir"
