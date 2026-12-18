<#
Samples a running process's CPU and memory (Get-Process), for the "Resource budget" table in
docs/superpowers/specs/2026-12-03-rust-companion-design.md.

  .\scripts\measure-companion.ps1 -Exe companion-rs\target\win\bureau-measure.exe `
      -ConfigDir $env:TEMP\bureau-measure\cfg -Port 18765 -Minutes 10 `
      [-KillPid <mock board pid> -KillAfterSec 60] [-Csv out.csv]

Starts `<Exe> run --host 127.0.0.1 --port <Port>` with BUREAU_CONFIG_DIR and BUREAU_TOKEN set, so
it never touches the real config dir or Credential Manager. Point it at a mock board only. With
-KillPid the given process (the mock board) is stopped after -KillAfterSec, to measure the
reconnect state. Prints a summary; the optional CSV has one row per sample.
#>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$ConfigDir,
    [Parameter(Mandatory)][int]$Port,
    [int]$Minutes = 10,
    [int]$IntervalSec = 5,
    [int]$KillPid = 0,
    [int]$KillAfterSec = 60,
    [string]$Token = 'dev',
    [string]$Csv = ''
)
$ErrorActionPreference = 'Stop'
$env:BUREAU_CONFIG_DIR = $ConfigDir
$env:BUREAU_TOKEN = $Token
$env:RUST_LOG = 'info'
$p = Start-Process -FilePath $Exe -ArgumentList @('run', '--host', '127.0.0.1', '--port', "$Port") `
    -PassThru -WindowStyle Hidden
$rows = @()
try {
    $start = Get-Date
    $prevCpu = 0.0; $prevT = $start; $killed = $false
    Start-Sleep -Seconds 1
    while (((Get-Date) - $start).TotalSeconds -lt $Minutes * 60) {
        $now = Get-Date
        if ($KillPid -and -not $killed -and ($now - $start).TotalSeconds -ge $KillAfterSec) {
            Stop-Process -Id $KillPid -Force; $killed = $true
        }
        $q = Get-Process -Id $p.Id -ErrorAction Stop
        $cpu = $q.TotalProcessorTime.TotalSeconds
        $dt = ($now - $prevT).TotalSeconds
        $rows += [pscustomobject]@{
            T       = [math]::Round(($now - $start).TotalSeconds)
            CpuPct  = [math]::Round(100 * ($cpu - $prevCpu) / $dt, 3)
            WsMB    = [math]::Round($q.WorkingSet64 / 1MB, 2)
            PrivMB  = [math]::Round($q.PrivateMemorySize64 / 1MB, 2)
            Threads = $q.Threads.Count
            Handles = $q.HandleCount
        }
        $prevCpu = $cpu; $prevT = $now
        Start-Sleep -Seconds $IntervalSec
    }
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}
if ($Csv) { $rows | Export-Csv -NoTypeInformation -Path $Csv }
# The first row measures the start-up burst; report it apart from the steady state.
$first = $rows[0]; $rest = $rows | Select-Object -Skip 1
$avg = ($rest | Measure-Object CpuPct -Average).Average
# slope of private memory over time, MB per hour (least squares, skipping the first minute)
$s = $rows | Where-Object { $_.T -ge 60 }
if ($s.Count -gt 2) {
    $n = $s.Count; $sx = ($s | Measure-Object T -Sum).Sum; $sy = ($s | Measure-Object PrivMB -Sum).Sum
    $sxy = 0.0; $sxx = 0.0
    foreach ($r in $s) { $sxy += $r.T * $r.PrivMB; $sxx += $r.T * $r.T }
    $slope = ($n * $sxy - $sx * $sy) / ($n * $sxx - $sx * $sx) * 3600
} else { $slope = [double]::NaN }
[pscustomobject]@{
    Samples        = $rows.Count
    FirstSampleCpu = $first.CpuPct
    AvgCpuPct      = [math]::Round($avg, 3)
    PeakCpuPct     = ($rest | Measure-Object CpuPct -Maximum).Maximum
    PrivStartMB    = $first.PrivMB
    PrivEndMB      = $rows[-1].PrivMB
    PrivPeakMB     = ($rows | Measure-Object PrivMB -Maximum).Maximum
    WsEndMB        = $rows[-1].WsMB
    ThreadsMinMax  = "$(($rows | Measure-Object Threads -Minimum).Minimum)-$(($rows | Measure-Object Threads -Maximum).Maximum)"
    HandlesMinMax  = "$(($rows | Measure-Object Handles -Minimum).Minimum)-$(($rows | Measure-Object Handles -Maximum).Maximum)"
    PrivSlopeMBph  = [math]::Round($slope, 2)
} | Format-List
