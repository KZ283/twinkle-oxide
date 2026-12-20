# Speed comparison: original Twinkle Tray (Electron) against the Rust port.
#
# Caution: the tests write the current brightness back to each DDC/CI monitor (the level does
# not change) and read it many times. Close other monitor tools before a run.
#
# Run from the repository root:
#   powershell -ExecutionPolicy Bypass -File bench\run.ps1 [-Rounds 20] [-Runs 3] [-GapMs 300]
# Needs: the original Twinkle Tray installed for the current user, and the Rust toolchain.
# GapMs: idle time before each timed round (not in the time), as between two uses of the panel.
param([int]$Rounds = 20, [int]$Runs = 3, [int]$GapMs = 300)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$install = Join-Path $env:LOCALAPPDATA "Programs\twinkle-tray"
$origExe = Join-Path $install "Twinkle Tray.exe"
if (-not (Test-Path $origExe)) { throw "The original Twinkle Tray is not installed at $install" }

Write-Host "Building the Rust test harness (release)..."
Push-Location (Join-Path $root "src-tauri")
# cargo writes progress to stderr. Windows PowerShell 5.1 makes that an error under "Stop".
$ErrorActionPreference = "Continue"
cargo build --release --example bench 2>&1 | Out-Null
$ErrorActionPreference = "Stop"
if ($LASTEXITCODE -ne 0) { Pop-Location; throw "cargo build failed" }
$rustVersion = (rustc --version)
Pop-Location
$rustExe = Join-Path $root "src-tauri\target\release\examples\bench.exe"

function Invoke-Original([string]$SkipTest) {
    $env:ELECTRON_RUN_AS_NODE = "1"
    # The exe is a GUI program: PowerShell waits for it and keeps its output only through a pipe.
    try { $t = & $origExe (Join-Path $PSScriptRoot "original\bench-original.js") $install $Rounds $SkipTest $GapMs | Out-String }
    finally { Remove-Item Env:ELECTRON_RUN_AS_NODE }
    ($t -split "`r?`n" | Where-Object { $_ -like "{*" } | Select-Object -Last 1) | ConvertFrom-Json
}

$orig = @(); $rust = @()
for ($r = 1; $r -le $Runs; $r++) {
    Write-Host "Run $r of ${Runs}: original..."
    $orig += Invoke-Original "true"
    Write-Host "Run $r of ${Runs}: Rust..."
    $rust += (& $rustExe $Rounds $GapMs | Select-Object -Last 1) | ConvertFrom-Json
}
Write-Host "Original start with its DDC/CI method test..."
$origWithTest = Invoke-Original "false"

$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim()
$os = (Get-CimInstance Win32_OperatingSystem)
$machine = [ordered]@{
    cpu = $cpu; cores = [Environment]::ProcessorCount
    memoryGB = [math]::Round($os.TotalVisibleMemorySize / 1MB, 1)
    os = "$($os.Caption) $($os.Version)"
    ddcMonitors = $rust[0].ddcMonitors
    rust = $rustVersion; original = $orig[0].runtime
}
$result = [ordered]@{ date = (Get-Date -Format "yyyy-MM-dd"); rounds = $Rounds; runs = $Runs; gapMs = $GapMs; machine = $machine; original = $orig; originalWithStartupTest = $origWithTest; rust = $rust }
$outDir = Join-Path $PSScriptRoot "results"
New-Item -ItemType Directory -Force $outDir | Out-Null
$outFile = Join-Path $outDir ("results-" + (Get-Date -Format "yyyy-MM-dd") + ".json")
$result | ConvertTo-Json -Depth 8 | Set-Content -Encoding utf8 $outFile
Write-Host "Saved $outFile"
& (Join-Path $PSScriptRoot "summary.ps1") $outFile
