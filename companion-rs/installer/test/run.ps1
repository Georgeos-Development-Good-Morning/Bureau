# Installs, updates and uninstalls with the real bureau.nsi, on a CI runner only: it writes this
# user's registry, Start menu and a folder under the profile, as any install does.
# Run from companion-rs/ after `cargo build -p bureau-cli` (or `cargo test`).
$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'only for CI: this would replace the Bureau installed for this user' }

function Check($ok, $what) {
  if (-not $ok) { throw "FAILED: $what" }
  Write-Host "ok: $what"
}
function Same($a, $b) { (Get-FileHash $a).Hash -eq (Get-FileHash $b).Hash }
function Run($exe, [string[]]$arguments) {
  $p = Start-Process -FilePath $exe -ArgumentList $arguments -PassThru -WindowStyle Hidden
  if (-not $p.WaitForExit(120000)) { $p.Kill(); throw "$exe did not end" }
  $p.ExitCode
}

$makensis = @("${env:ProgramFiles(x86)}\NSIS\makensis.exe", "$env:ProgramFiles\NSIS\makensis.exe") |
  Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $makensis) {
  choco install nsis -y --no-progress | Out-Host
  $makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
}

$work = Join-Path $env:USERPROFILE 'bureau-installer-test'
$dir = Join-Path $work 'Bureau'
$stage = Join-Path $work 'stage'
New-Item -ItemType Directory -Force $stage | Out-Null
rustc --edition 2024 -o "$work\updater.exe" installer/test/updater.rs
Check ($LASTEXITCODE -eq 0) 'the stand-in compiles'
Copy-Item target\debug\bureau.exe "$stage\bureau-cli.exe"
Copy-Item "$work\updater.exe" "$stage\Bureau.exe"
& $makensis -V2 "-DTEST_AS_ADMIN" "-DVERSION=0.0.1" "-DSTAGE=$stage" "-DOUTDIR=$work" installer\bureau.nsi
Check ($LASTEXITCODE -eq 0) 'the setup builds'
$setup = Join-Path $work 'Bureau-Setup-0.0.1.exe'

$code = Run $setup @('/S', "/DIR=`"$dir`"")
Check ($code -eq 0) "a first install (exit $code)"
Check (Same "$dir\bureau-cli.exe" "$stage\bureau-cli.exe") 'bureau-cli.exe is installed'

# A later file stays locked after the old CLI was moved aside. Restore it byte for byte.
Copy-Item -Force "$work\updater.exe" "$dir\bureau-cli.exe"
$locked = [IO.File]::Open("$dir\Bureau.exe", 'Open', 'Read', 'Read')
try {
  $code = Run $setup @('/S', "/DIR=`"$dir`"")
  Check ($code -eq 6) "a locked app stops the update (exit $code)"
} finally { $locked.Dispose() }
Check (Same "$dir\bureau-cli.exe" "$work\updater.exe") 'a late failure restored the previous CLI'
Check (Same "$dir\Bureau.exe" "$stage\Bureau.exe") 'the previous app stayed intact'

# A staged program disappears (an antivirus) after the CLI was already replaced: both come back.
$loses = Join-Path $work 'loses'
New-Item -ItemType Directory -Force $loses | Out-Null
& $makensis -V2 "-DTEST_AS_ADMIN" "-DTEST_LOSE_STAGED" "-DVERSION=0.0.1" "-DSTAGE=$stage" "-DOUTDIR=$loses" installer\bureau.nsi
Check ($LASTEXITCODE -eq 0) 'the setup that loses a file builds'
$code = Run (Join-Path $loses 'Bureau-Setup-0.0.1.exe') @('/S', "/DIR=`"$dir`"")
Check ($code -eq 6) "a lost program stops the update (exit $code)"
Check (Same "$dir\bureau-cli.exe" "$work\updater.exe") 'the replaced CLI was restored'
Check (Same "$dir\Bureau.exe" "$stage\Bureau.exe") 'the app was restored'
Check (Test-Path "$dir\installed.marker") 'the marker was restored'
Check (-not (Get-ChildItem "$dir\*" -Include '*.old', '*.tmp')) 'no backup or staging folder is left'

# What a setup that was killed leaves behind goes with the next one.
New-Item -ItemType Directory -Force "$dir\setup.1.tmp" | Out-Null
Copy-Item "$stage\Bureau.exe" "$dir\setup.1.tmp\Bureau.exe"

# The update a person starts with `bureau-cli self-update`: the old program waits for the setup.
$code = Run "$dir\bureau-cli.exe" @("`"$setup`"", "`"$dir`"")
Check ($code -eq 0) "an update started from the installed bureau-cli.exe (exit $code)"
Check (Same "$dir\bureau-cli.exe" "$stage\bureau-cli.exe") 'it replaced the program that was waiting'

# Claude Code runs the installed program; uninstalling takes that out of its settings.
$env:CLAUDE_CONFIG_DIR = Join-Path $work 'claude'
New-Item -ItemType Directory -Force $env:CLAUDE_CONFIG_DIR | Out-Null
$settings = Join-Path $env:CLAUDE_CONFIG_DIR 'settings.json'
Set-Content $settings '{"model": "kept"}'
& "$dir\bureau-cli.exe" claude-setup --write | Out-Host
Check ((Get-Content -Raw $settings) -match 'claude-hook') 'the hooks are in settings.json'

$code = Run $setup @('/S', "/DIR=`"$dir`"")
Check ($code -eq 0) "an install over it (exit $code)"
Check (-not (Get-ChildItem "$dir\*" -Include '*.old', '*.tmp')) 'no copy moved aside or staged is left'

# A config.toml that can't be read must not keep the hooks in.
$env:BUREAU_CONFIG_DIR = Join-Path $work 'config'
New-Item -ItemType Directory -Force $env:BUREAU_CONFIG_DIR | Out-Null
Set-Content (Join-Path $env:BUREAU_CONFIG_DIR 'config.toml') '[board'

# _?= keeps the uninstaller in its folder, so it can be waited for (it can't delete itself then).
$code = Run "$dir\uninstall.exe" @('/S', "_?=$dir")
Check ($code -eq 0) "uninstalled (exit $code)"
Check (-not (Test-Path "$dir\bureau-cli.exe") -and -not (Test-Path "$dir\Bureau.exe")) 'the programs are gone'
$left = Get-Content -Raw $settings
Check ($left -notmatch 'bureau' -and $left -match 'kept') 'settings.json is as it was before Bureau'
Write-Host 'all passed'
