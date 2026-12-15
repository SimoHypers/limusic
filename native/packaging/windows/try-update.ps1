# Checks the Windows update path against a draft release, before it is published (D87): the
# installed Limusic Native finds the draft's setup on this machine, downloads it, checks its
# signature with the real key, runs it, and comes back as the new version.
#
# 1. Install an older build (a test build's limusic-native-setup.exe from Actions).
# 2. Download the draft's limusic-native-<version>-windows-x86_64-setup.exe and its .sig into one
#    folder (drafts are visible to the repository's maintainers only).
# 3. Quit Limusic Native and the regular Limusic, then from that folder:
#      powershell -ExecutionPolicy Bypass -File try-update.ps1 <setup.exe> <version>
#    The app opens; Install in the banner (about 10 s after launch) or in Settings, About updates it.
#    Press Enter here once the new version is open, to stop the local server.
param(
    [Parameter(Mandatory = $true)][string]$Setup,
    [Parameter(Mandatory = $true)][string]$Version
)
$ErrorActionPreference = 'Stop'
$setupPath = (Resolve-Path $Setup).Path
$dir = Split-Path -Parent $setupPath
$name = Split-Path -Leaf $setupPath
$sig = (Get-Content -Raw "$setupPath.sig").Trim()
$exe = Join-Path $env:LOCALAPPDATA 'Programs\Limusic Native\limusic-native.exe'
if (-not (Test-Path $exe)) { throw "Limusic Native is not installed at $exe" }

# The channel's manifest, pointing at this machine. Written without a byte order mark, which the
# app's JSON reader refuses.
$manifest = @{
    version   = $Version
    notes     = ''
    platforms = @{ 'windows-x86_64-nsis' = @{ url = "http://localhost:8765/$name"; signature = $sig } }
} | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $dir 'latest.json'), $manifest)

# A static server for that folder on localhost:8765 (no admin needed for localhost).
$server = Start-Job -ArgumentList $dir -ScriptBlock {
    param($dir)
    $listener = [System.Net.HttpListener]::new()
    $listener.Prefixes.Add('http://localhost:8765/')
    $listener.Start()
    while ($listener.IsListening) {
        $ctx = $listener.GetContext()
        $file = Join-Path $dir ([Uri]::UnescapeDataString($ctx.Request.Url.AbsolutePath.TrimStart('/')))
        if (Test-Path -PathType Leaf $file) {
            $bytes = [IO.File]::ReadAllBytes($file)
            $ctx.Response.ContentLength64 = $bytes.Length
            $ctx.Response.OutputStream.Write($bytes, 0, $bytes.Length)
        } else {
            $ctx.Response.StatusCode = 404
        }
        $ctx.Response.Close()
    }
}
Start-Sleep -Seconds 2
if ($server.State -ne 'Running') { Receive-Job $server; throw 'the local server did not start' }

# The app reads the manifest from here instead of GitHub; the setup it starts passes this on to the
# new copy, which then finds nothing newer.
$env:LIMUSIC_UPDATE_MANIFEST = 'http://localhost:8765/latest.json'
Start-Process $exe
Read-Host 'Press Enter once the updated app is open, to stop the local server'
Stop-Job $server
Remove-Job $server
