<#
Measures the tray app (Bureau.exe) against a mock board, for the "Resource budget" table in
docs/superpowers/specs/2026-12-03-rust-companion-design.md: first the tray alone, then the
settings window opened and closed many times, then a settling period.

  .\scripts\measure-app.ps1 -Exe companion-rs\target\win\app\Bureau.exe `
      -ConfigDir $env:TEMP\bureau-app-measure\cfg -Cert <board.crt of the mock board> -Port 18770 `
      [-TrayMinutes 5] [-Cycles 20] [-Csv out.csv]

Starts the app with BUREAU_CONFIG_DIR and BUREAU_TOKEN set and a config.toml that points at
127.0.0.1:<Port>, so it never touches the real config folder or Credential Manager. Point it at a
mock board only (`bureau-mock-board --tls --tls-dir <dir> --port <Port>`, from `companion-rs`; the
pinned certificate is <dir>\board.crt). The window is opened by starting the app a second time
(it tells the running one to open settings) and closed with CloseMainWindow.

"Private WS" is the Win32_PerfFormattedData working set (private); "total" adds every descendant
process (the WebView2 ones). Prints a summary; the CSV has one row per sample.
#>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$ConfigDir,
    [Parameter(Mandatory)][string]$Cert,
    [Parameter(Mandatory)][int]$Port,
    [int]$TrayMinutes = 5,
    [int]$Cycles = 20,
    [int]$OpenSeconds = 4,
    [int]$SettleSeconds = 60,
    [string]$Token = 'dev',
    [string]$Csv = ''
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
Copy-Item $Cert (Join-Path $ConfigDir 'board-cert.pem') -Force
Set-Content -Path (Join-Path $ConfigDir 'config.toml') -Encoding ascii -Value "[board]`nhost = `"127.0.0.1`"`ntls_port = $Port`n"
$env:BUREAU_CONFIG_DIR = $ConfigDir
$env:BUREAU_TOKEN = $Token
$env:RUST_LOG = 'info'

function Get-Descendants([int]$root) {
    $all = Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId
    $found = New-Object System.Collections.Generic.List[int]
    $queue = New-Object System.Collections.Generic.Queue[int]
    $queue.Enqueue($root)
    while ($queue.Count) {
        $p = $queue.Dequeue()
        foreach ($c in ($all | Where-Object { $_.ParentProcessId -eq $p })) {
            $found.Add([int]$c.ProcessId); $queue.Enqueue([int]$c.ProcessId)
        }
    }
    return $found
}

$script:rows = @()
$script:prev = @{ Cpu = 0.0; T = Get-Date }
$script:start = Get-Date
function Sample([string]$phase, $p) {
    $now = Get-Date
    $kids = @(Get-Descendants $p.Id)
    $perf = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process |
        Where-Object { $_.IDProcess -eq $p.Id -or $kids -contains [int]$_.IDProcess }
    $main = $perf | Where-Object { $_.IDProcess -eq $p.Id }
    $kidPriv = ($perf | Where-Object { $_.IDProcess -ne $p.Id } | Measure-Object WorkingSetPrivate -Sum).Sum
    if (-not $kidPriv) { $kidPriv = 0 }
    $q = Get-Process -Id $p.Id -ErrorAction Stop
    $cpu = $q.TotalProcessorTime.TotalSeconds
    $dt = ($now - $script:prev.T).TotalSeconds
    $row = [pscustomobject]@{
        T        = [math]::Round(($now - $script:start).TotalSeconds)
        Phase    = $phase
        MainPriv = [math]::Round($main.WorkingSetPrivate / 1MB, 2)
        MainWs   = [math]::Round($q.WorkingSet64 / 1MB, 2)
        Threads  = $q.Threads.Count
        Handles  = $q.HandleCount
        CpuPct   = [math]::Round(100 * ($cpu - $script:prev.Cpu) / [math]::Max($dt, 0.001), 3)
        Kids     = $kids.Count
        KidsPriv = [math]::Round($kidPriv / 1MB, 2)
        Total    = [math]::Round(($main.WorkingSetPrivate + $kidPriv) / 1MB, 2)
    }
    $script:prev = @{ Cpu = $cpu; T = $now }
    $script:rows += $row
    return $row
}

$p = Start-Process -FilePath $Exe -PassThru -WindowStyle Hidden
try {
    Start-Sleep -Seconds 3
    $null = Sample 'warmup' $p
    # --- 1. the tray alone
    $end = (Get-Date).AddMinutes($TrayMinutes)
    while ((Get-Date) -lt $end) {
        $t0 = Get-Date
        $null = Sample 'tray' $p
        $wait = 5 - ((Get-Date) - $t0).TotalSeconds
        if ($wait -gt 0) { Start-Sleep -Seconds $wait }
    }
    # --- 2. open and close the settings window
    $closeTimes = @()
    for ($i = 1; $i -le $Cycles; $i++) {
        Start-Process -FilePath $Exe -Wait -WindowStyle Hidden   # tells the running one to open settings
        $deadline = (Get-Date).AddSeconds(20)
        do { Start-Sleep -Milliseconds 200; $p.Refresh() } while ($p.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline)
        if ($p.MainWindowHandle -eq 0) { throw "cycle ${i}: the settings window did not open" }
        Start-Sleep -Seconds $OpenSeconds
        $null = Sample 'open' $p
        $null = $p.CloseMainWindow()
        $t0 = Get-Date
        do { Start-Sleep -Milliseconds 250 } while (@(Get-Descendants $p.Id).Count -gt 0 -and ((Get-Date) - $t0).TotalSeconds -lt 30)
        $closeTimes += [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
        Start-Sleep -Seconds 2
        $null = Sample 'closed' $p
    }
    # --- 3. settle
    $end = (Get-Date).AddSeconds($SettleSeconds)
    while ((Get-Date) -lt $end) {
        $t0 = Get-Date
        $null = Sample 'settle' $p
        $wait = 5 - ((Get-Date) - $t0).TotalSeconds
        if ($wait -gt 0) { Start-Sleep -Seconds $wait }
    }
} finally {
    if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force }
}
if ($Csv) { $script:rows | Export-Csv -NoTypeInformation -Path $Csv }

function Stat($rows, $field) {
    $m = $rows | Measure-Object $field -Average -Minimum -Maximum
    '{0:N2} avg ({1:N2}-{2:N2})' -f $m.Average, $m.Minimum, $m.Maximum
}
$tray = $script:rows | Where-Object Phase -eq 'tray'
$open = $script:rows | Where-Object Phase -eq 'open'
$closed = $script:rows | Where-Object Phase -eq 'closed'
$settle = $script:rows | Where-Object Phase -eq 'settle'
"Tray only ($($tray.Count) samples over $TrayMinutes min)"
"  private WS MB        $(Stat $tray MainPriv)"
"  total private MB     $(Stat $tray Total)"
"  working set MB       $(Stat $tray MainWs)"
"  CPU % of one core    $(Stat ($tray | Select-Object -Skip 1) CpuPct)"
"  threads              $(Stat $tray Threads)"
"  handles              $(Stat $tray Handles)"
"Window open ($($open.Count) samples, $OpenSeconds s after it appeared)"
"  main private WS MB   $(Stat $open MainPriv)"
"  total private MB     $(Stat $open Total)"
"  WebView2 processes   $(Stat $open Kids)"
"  threads (main)       $(Stat $open Threads)"
"After close ($($closed.Count) samples, 2 s after the children ended)"
"  main private WS MB   $(Stat $closed MainPriv)"
"  total private MB     $(Stat $closed Total)"
"  threads (main)       $(Stat $closed Threads)"
"  seconds until the WebView2 processes were gone: $($closeTimes -join ' ')"
"Settled ($($settle.Count) samples over $SettleSeconds s)"
"  main private WS MB   $(Stat $settle MainPriv)"
"  total private MB     $(Stat $settle Total)"
"  threads (main)       $(Stat $settle Threads)"
"  handles              $(Stat $settle Handles)"
"  CPU % of one core    $(Stat $settle CpuPct)"
$base = ($tray | Measure-Object MainPriv -Average).Average
$after = ($settle | Measure-Object MainPriv -Average).Average
'Main private WS: baseline {0:N2} MB -> settled {1:N2} MB (change {2:N2} MB)' -f $base, $after, ($after - $base)
$first = $closed | Select-Object -First 1; $last = $closed | Select-Object -Last 1
'Closed after cycle 1: {0} MB main, {1} threads; after cycle {2}: {3} MB main, {4} threads' -f $first.MainPriv, $first.Threads, $Cycles, $last.MainPriv, $last.Threads
