# Installs or updates Cuelock on Windows, for the current user.
#   irm https://raw.githubusercontent.com/stalingino/cuelock/main/install.ps1 | iex
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$base = 'https://github.com/stalingino/cuelock/releases/latest/download'
$name = 'Cuelock-windows-x64-setup.exe'
$file = Join-Path $env:TEMP $name

Write-Host "Downloading $name"
Invoke-WebRequest "$base/$name" -OutFile $file -UseBasicParsing
$sums = (New-Object Net.WebClient).DownloadString("$base/SHA256SUMS")
$want = ($sums -split "`n" | Where-Object { $_ -match "\s\*?$([regex]::Escape($name))\s*$" }) -split '\s+' | Select-Object -First 1
if (-not $want -or (Get-FileHash $file -Algorithm SHA256).Hash -ne $want) { throw 'The download is damaged. Please try again.' }

Start-Process $file -ArgumentList '/S' -Wait
Remove-Item $file
$exe = Join-Path $env:LOCALAPPDATA 'Cuelock\Cuelock.exe'
Write-Host 'Installed. Opening Cuelock.'
if (Test-Path $exe) { Start-Process $exe }
