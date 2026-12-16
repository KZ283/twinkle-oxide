# Print the summary table (Markdown) of one results file from run.ps1.
# Each value is the median over the runs of the per-run median.
param([Parameter(Mandatory = $true)][string]$File)
$j = Get-Content $File -Raw | ConvertFrom-Json

function Get-Value($set, [string]$name) {
    $v = @(foreach ($run in $set) {
        $x = $run.$name
        if ($null -eq $x) { continue }
        if ($x -is [ValueType]) { [double]$x } elseif ($null -ne $x.median) { [double]$x.median } else { [double]$x.usPerOp }
    }) | Sort-Object
    if ($v.Count -eq 0) { return [double]::NaN }
    $v[[int][math]::Floor(($v.Count - 1) / 2)]
}

$rows = @(
    @("Monitor backend start", "backendStart", "ms"),
    @("First full refresh (cold)", "refreshFirst", "ms"),
    @("Refresh when the panel opens", "refreshPanelOpen", "ms"),
    @("Full refresh", "refreshFull", "ms"),
    @("DDC/CI brightness read", "ddcRead", "ms"),
    @("DDC/CI brightness write + read back", "ddcWriteRead", "ms"),
    @("Parse a capabilities string", "capsParse", "us"),
    @("Parse settings.json", "settingsParse", "us")
)
"| Test | Original (Electron) | Rust port | Rust is |"
"|---|---:|---:|---:|"
foreach ($row in $rows) {
    $o = Get-Value $j.original $row[1]; $n = Get-Value $j.rust $row[1]
    $ratio = $o / $n
    $verdict = if ($ratio -ge 1) { "{0:N1}x faster" -f $ratio } else { "{0:N1}x slower" -f (1 / $ratio) }
    "| {0} | {1:N2} {3} | {2:N2} {3} | {4} |" -f $row[0], $o, $n, $row[2], $verdict
}
if ($j.originalWithStartupTest) {
    ""
    "Original backend start with its start-up DDC/CI method test: {0:N0} ms" -f $j.originalWithStartupTest.backendStart
}
