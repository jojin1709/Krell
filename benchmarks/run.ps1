param(
    [string]$Krell = ".\target\debug\krell.exe",
    [int]$Runs = 5
)

$ErrorActionPreference = "Stop"
$outDir = Join-Path $PSScriptRoot "_build"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

function Measure-Median([scriptblock]$Action, [string]$Label) {
    # 1 warmup run (avoids OS / Defender cold-scan skew)
    $warm = & $Action
    $times = @()
    for ($r = 1; $r -le $Runs; $r++) {
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $out = & $Action
        $sw.Stop()
        $times += [math]::Round($sw.Elapsed.TotalMilliseconds, 1)
    }
    $sorted = $times | Sort-Object
    $mid = $sorted[[int]($sorted.Count / 2)]
    Write-Host ("{0,-24} median={1,7:N1} ms  runs=[{2}]  out={3}" -f $Label, $mid, ($times -join ", "), ($out -join " "))
    return [pscustomobject]@{ Label = $Label; MedianMs = $mid; Runs = $times; Out = ($out -join " ") }
}

$results = @()
foreach ($b in @("fib", "int_loop", "csv_parse")) {
    Write-Host ""
    Write-Host "=== $b ==="
    $krlExe = Join-Path $outDir "${b}_krl.exe"
    $rsExe  = Join-Path $outDir "${b}_rs.exe"
    & $Krell build (Join-Path $PSScriptRoot "$b.krl") -o $krlExe | Out-Null
    rustc -O (Join-Path $PSScriptRoot "$b.rs") -o $rsExe

    $jsFile = Join-Path $PSScriptRoot "$b.js"
    $results += Measure-Median { & $krlExe } "$b / krell"
    $results += Measure-Median { node $jsFile } "$b / node"
    $results += Measure-Median { & $rsExe } "$b / rust (-O)"
}

Write-Host ""
Write-Host "Done."
