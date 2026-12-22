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
  $p = Start-Process -FilePath $exe -ArgumentList $arguments -PassThru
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

# The update a person starts with `bureau-cli self-update`: the old program waits for the setup.
Copy-Item -Force "$work\updater.exe" "$dir\bureau-cli.exe"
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
Check (-not (Get-ChildItem "$dir\*.old")) 'no copy moved aside is left'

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
