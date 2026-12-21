# Builds dist\Spotlight-Setup-<version>.exe. Needs NSIS 3 (on PATH, installed, or the copy Tauri keeps).
param([string]$TestDir, [string]$Out)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$nsis = @((Get-Command makensis -ErrorAction SilentlyContinue).Source, "${env:ProgramFiles(x86)}\NSIS\makensis.exe") +
  @(Get-Item "$env:LOCALAPPDATA\tauri\NSIS*\makensis.exe" -ErrorAction SilentlyContinue | ForEach-Object FullName) |
  Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $nsis) { throw 'NSIS 3 was not found.' }
if (-not $Out) { $Out = "$root\dist\Spotlight-Setup-$version.exe" }
$opts = @('/V2', "/DVERSION=$version", "/DOUT=$Out")
if ($TestDir) { $opts += "/DTEST=$TestDir" }
& $nsis @opts "$PSScriptRoot\spotlight.nsi"
if ($LASTEXITCODE) { throw "makensis failed ($LASTEXITCODE)" }
Get-Item $Out | Select-Object Name, Length
