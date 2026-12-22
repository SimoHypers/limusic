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
    platforms = @{ 'windows-x86_64-nsis' = @{ url = "http://127.0.0.1:8765/$name"; signature = $sig } }
} | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText((Join-Path $dir 'latest.json'), $manifest)

# A static server for that folder on 127.0.0.1:8765. A bare TCP listener: HttpListener goes through
# HTTP.sys, which can ask for admin rights even on localhost.
$server = Start-Job -ArgumentList $dir -ScriptBlock {
    param($dir)
    $listener = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Loopback, 8765)
    $listener.Start()
    while ($true) {
        $client = $listener.AcceptTcpClient()
        $stream = $client.GetStream()
        $reader = [IO.StreamReader]::new($stream)
        $path = ($reader.ReadLine() -split ' ')[1]
        # The rest of the request, so closing never cuts it off mid-read.
        while ($reader.ReadLine()) { }
        $file = Join-Path $dir ([Uri]::UnescapeDataString(($path -split '\?')[0].TrimStart('/')))
        if ($path -and (Test-Path -PathType Leaf $file)) {
            $body = [IO.File]::ReadAllBytes($file)
            $head = "HTTP/1.1 200 OK`r`nContent-Length: $($body.Length)`r`nConnection: close`r`n`r`n"
        } else {
            $body = [byte[]]@()
            $head = "HTTP/1.1 404 Not Found`r`nContent-Length: 0`r`nConnection: close`r`n`r`n"
        }
        $bytes = [Text.Encoding]::ASCII.GetBytes($head)
        $stream.Write($bytes, 0, $bytes.Length)
        $stream.Write($body, 0, $body.Length)
        $client.Close()
    }
}
Start-Sleep -Seconds 2
if ($server.State -ne 'Running') { Receive-Job $server; throw 'the local server did not start' }

# The app reads the manifest from here instead of GitHub; the setup it starts passes this on to the
# new copy, which then finds nothing newer.
$env:LIMUSIC_UPDATE_MANIFEST = 'http://127.0.0.1:8765/latest.json'
Start-Process $exe
Read-Host 'Press Enter once the updated app is open, to stop the local server'
Stop-Job $server
Remove-Job $server
