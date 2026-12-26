# Installs for the current user. No administrator rights needed.
# Uses the programs beside this script, or else the ones just built.
# The island asks before connecting to a new AI tool. If you agree, it saves
# a copy of the tool's settings file before adding entries to it.
# Opens at sign-in, unless that was turned off in the island or with -NoStartup.
param([switch]$NoStartup, [switch]$NoLaunch)
$ErrorActionPreference = 'Stop'
$from = $PSScriptRoot
if (-not (Test-Path (Join-Path $from 'mira-island.exe'))) { $from = Join-Path $PSScriptRoot '..\..\target\release' }
$to = Join-Path $env:LOCALAPPDATA 'MiraIsland'
$exe = Join-Path $to 'mira-island.exe'
$files = 'mira-island.exe', 'mira-island-hook.exe', 'sky.exe'
foreach ($f in $files) {
    if (-not (Test-Path (Join-Path $from $f))) { throw "$f is missing. Run: cargo build --release --workspace" }
}
Get-Process mira-island -ErrorAction SilentlyContinue | Stop-Process
Start-Sleep -Milliseconds 500
New-Item -ItemType Directory -Force $to | Out-Null
foreach ($f in $files) { Copy-Item (Join-Path $from $f) $to -Force }
& (Join-Path $PSScriptRoot 'old-name.ps1') -Hook (Join-Path $to 'mira-island-hook.exe')
& (Join-Path $PSScriptRoot 'path.ps1') -Add $to
$link = (New-Object -ComObject WScript.Shell).CreateShortcut(
    (Join-Path ([Environment]::GetFolderPath('Programs')) 'Mira Island.lnk'))
$link.TargetPath = $exe
$link.Save()
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$settings = Join-Path $env:APPDATA 'MiraIsland\settings.txt'
if (-not (Test-Path $settings)) { $settings = Join-Path $env:APPDATA 'Dynamic Islet\settings.txt' }
$off = (Test-Path $settings) -and (Select-String -Path $settings -Pattern '^\s*start_with_windows\s*=\s*no' -Quiet)
if ($NoStartup -or $off) {
    Remove-ItemProperty $run 'Mira Island' -ErrorAction SilentlyContinue
} else {
    # The first Mira Island started with Windows under this name.
    Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' MiraIsland -ErrorAction SilentlyContinue
    Set-ItemProperty $run 'Mira Island' "`"$exe`""
}
if (-not $NoLaunch) { Start-Process $exe }
"Mira Island asks before connecting to new AI tools. You can change your choice under AI tools."
"Installed to $to. Open a new terminal to use the sky command."
if (-not ($NoStartup -or $off)) { "It opens when you sign in. Turn that off in its settings, under General." }
