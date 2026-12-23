# Hi-DesktopPet dev launcher -- clean stale dev processes before `tauri dev`.
# ASCII-only on purpose: this runs from a .bat under Windows PowerShell,
# where non-ASCII output can be garbled by the console code page.
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File scripts/dev-launch.ps1 [-NoPetKill] [-Port 24720]
# by 开发小助手

param(
  [switch]$NoPetKill,
  [int]$Port = 24720
)

$ErrorActionPreference = 'Stop'
$killedVite = 0

# 1) Stale Vite dev server on the fixed port from a previous dev session.
#    Only kill the one spawned for THIS project (command line contains
#    both "DesktopPet" (project dir name) and "vite"); never touch unrelated node.exe.
$listeners = @(Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue)
foreach ($c in $listeners) {
  $procId = [int]$c.OwningProcess
  $proc = Get-CimInstance Win32_Process -Filter "ProcessId=$procId" -ErrorAction SilentlyContinue
  if (-not $proc) { continue }
  $cl = [string]$proc.CommandLine
  if ($cl -match 'DesktopPet' -and $cl -match 'vite') {
    Write-Host "[dev-launch] kill stale Vite PID=$procId on port $Port"
    Stop-Process -Id $procId -Force -ErrorAction SilentlyContinue
    $killedVite++
  } else {
    Write-Host "[dev-launch] port $Port held by PID=$procId ($($proc.Name)) - not our Vite, left alone"
  }
}
if ($killedVite -gt 0) { Start-Sleep -Milliseconds 700 }

# 2) Stale debug pet window from a previous `cargo run`.
#    Match only the debug build under this project's src-tauri/target/debug,
#    so a release-installed pet is never closed.
if (-not $NoPetKill) {
  $pets = @(Get-CimInstance Win32_Process -Filter "Name='hi-desktop-pet.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.ExecutablePath -match 'src-tauri.*target.*debug.*hi-desktop-pet\.exe' })
  foreach ($p in $pets) {
    Write-Host "[dev-launch] kill stale debug pet PID=$($p.ProcessId)"
    Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
  }
}

Write-Host "[dev-launch] cleanup done."
exit 0
