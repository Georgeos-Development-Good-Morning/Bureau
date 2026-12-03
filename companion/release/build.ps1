# Builds the Windows release of the companion:
#   release\build\dist\Bureau\          Bureau.exe (tray, no console) + bureau-cli.exe
#   release\build\dist\Bureau\licenses\ license texts of every bundled package + CPython
#   release\dist\Bureau-Setup-<ver>.exe per-user installer (needs Inno Setup 6; skipped if missing)
#   release\dist\Bureau-Setup-<ver>.exe.sha256
#
#   powershell -ExecutionPolicy Bypass -File companion\release\build.ps1 [-SkipInstaller | -RequireInstaller]
# Inno Setup 6 or 7. Install it with: winget install JRSoftware.InnoSetup
# Structure follows github.com/zacharyinserra/deskhub (MIT), companion/release/build.ps1.
param([switch]$SkipInstaller, [switch]$RequireInstaller, [version]$InnoSetupVersion)

$ErrorActionPreference = "Stop"
$here = $PSScriptRoot
$companion = Split-Path $here -Parent
$build = Join-Path $here "build"
$dist = Join-Path $here "dist"
$app = Join-Path $build "dist\Bureau"

if ($SkipInstaller -and $RequireInstaller) { throw "Choose either -SkipInstaller or -RequireInstaller." }
$iscc = $null
if (-not $SkipInstaller) {
    $candidates = @(
        (Get-Command iscc.exe -CommandType Application -ErrorAction SilentlyContinue).Source
        foreach ($v in 7, 6) {
            "$env:ProgramFiles\Inno Setup $v\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup $v\ISCC.exe",
            "$env:LOCALAPPDATA\Programs\Inno Setup $v\ISCC.exe"
        }
    )
    $iscc = $candidates | Where-Object {
        if (-not $_ -or -not (Test-Path -LiteralPath $_ -PathType Leaf)) { return $false }
        if (-not $InnoSetupVersion) { return $true }
        $info = (Get-Item -LiteralPath $_).VersionInfo
        [version]::new($info.ProductMajorPart, $info.ProductMinorPart, $info.ProductBuildPart) -eq $InnoSetupVersion
    } | Select-Object -First 1
    if (-not $iscc -and $RequireInstaller) {
        $required = if ($InnoSetupVersion) { " $InnoSetupVersion" } else { "" }
        throw "Inno Setup$required (ISCC.exe) is required for the installer."
    }
}

$version = (Select-String -Path (Join-Path $companion "pyproject.toml") -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
Write-Host "Bureau $version"
New-Item -ItemType Directory -Force $build, $dist | Out-Null

Push-Location $companion
try {
    # Same extras as a full Windows install (key combos use native Win32 SendInput, not pynput),
    # plus tray and the locked packaging tools.
    $py = @("--python", "3.14")
    $extras = @("--extra", "tray", "--extra", "art", "--extra", "windows-media",
                "--extra", "bluetooth", "--extra", "transit")
    $env:BUREAU_ICO = Join-Path $build "bureau.ico"
    uv run @py --locked --no-dev --group release @extras python -c "from bureau.tray import make_icon; import os; make_icon('#2fb344', 256).save(os.environ['BUREAU_ICO'], sizes=[(16,16),(32,32),(48,48),(64,64),(128,128),(256,256)])"
    if ($LASTEXITCODE) { throw "icon failed" }
    uv run @py --locked --no-dev --group release @extras pyinstaller (Join-Path $here "bureau.spec") --noconfirm --clean `
        --distpath (Join-Path $build "dist") --workpath (Join-Path $build "work")
    if ($LASTEXITCODE) { throw "PyInstaller failed" }
    # Next to the exes, so the installer ships it with the rest of the folder.
    uv run @py --locked --no-dev --group release @extras python (Join-Path $here "collect_licenses.py") `
        --out (Join-Path $app "licenses") @extras
    if ($LASTEXITCODE) { throw "license collection failed" }
} finally { Pop-Location }
Write-Host "App folder: $app"

if ($SkipInstaller) { return }
if (-not $iscc) {
    Write-Warning "Inno Setup (6 or 7) not found, so no setup .exe. Install it (winget install JRSoftware.InnoSetup) and run this again."
    return
}
& $iscc /Q "/DAppVersion=$version" "/DSourceDir=$app" "/DOutputDir=$dist" "/DIconFile=$(Join-Path $build 'bureau.ico')" (Join-Path $here "bureau.iss")
if ($LASTEXITCODE) { throw "Inno Setup failed" }
$setup = Join-Path $dist "Bureau-Setup-$version.exe"
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
"$hash  $(Split-Path $setup -Leaf)" | Set-Content -Encoding ascii "$setup.sha256"
Write-Host "Installer: $setup"
Write-Host "sha256:    $hash"
