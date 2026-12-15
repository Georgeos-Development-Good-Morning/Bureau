# Tauri 2 on windows-gnu from WSL: findings (M1 Task 2, 2026-12-04)

Path chosen: **A**. `cargo build --release --target x86_64-pc-windows-gnu --features custom-protocol`
in WSL (Tauri 2.13.0, tauri-build 2.8.0, wry/webview2-com 0.39, rustc 1.100) built first time,
no apt packages added (mingw-w64 and `windres` were already installed), no `tauri-cli`.
Cold build 1 min 56 s, exe 3.4 MB (release, `opt-level = "s"`, LTO, strip, panic abort).
No STOP condition was hit.

The spike's own code was deleted with the 2026-12-15 audit; it was last in 988a5e3.

## Checks

| Question | Result |
|---|---|
| `WebView2Loader.dll` needed? | **Yes.** On gnu, `webview2-com-sys` links it dynamically (objdump lists `WebView2Loader.dll` as an import) and its build script copies the x64 DLL (160,880 B) beside the exe in `target/<triple>/release/`. The installer must ship it next to `Bureau.exe`. (MSVC links the loader statically; CI-built MSVC installs would not need it.) |
| windres / PE version info | Works. `Bureau` as CompanyName, ProductName and FileDescription, FileVersion 0.0.0, LegalCopyright "MIT License". Manifest and icon resource were embedded by `tauri-build` through mingw `windres`. |
| Window and IPC | Opens, shows "It renders" and "ipc ok" (the `__TAURI__` global was injected, the CSP in `tauri.conf.json` did not break the page). Checked with `PrintWindow` screenshot. |
| Antivirus (Trend Micro) | Not blocked. Exe and DLL ran from `companion-rs\target\win\spike\`, no retry needed, no message. |
| Tray | The tray icon is created without error (`TrayIconBuilder`, menu with Open and Quit). Not looked at in the notification area by eye; the process runs with the icon registered. |

## Corrections to the plan's spike code

- `src/main.rs` needs `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`.
  Without it the exe is a console-subsystem binary and Windows attaches a `conhost.exe` child
  (about 10 MB working set) to it. The spike's first tray-only run showed that child.
- For a tray app, start with `"windows": []` in `tauri.conf.json` and create the settings window on
  demand. A window declared in the config (even `visible: false`) starts WebView2 at launch.
- Closing the last window ends a Tauri process unless `RunEvent::ExitRequested` with
  `code == None` calls `api.prevent_exit()`.

## Resources (release exe, Windows 11, WebView2 158.0.4370.45)

Sampled with `Get-Process` and `Win32_PerfFormattedData_PerfProc_Process` (private working set),
one sample about every 6.5 s (the CIM queries take about 1.5 s; the asked interval was 5 s).
Children are all `msedgewebview2.exe` descendants of the spike. "Priv WS" is private working
set, "Commit" is `PrivateMemorySize64`. Totals include the WebView2 children. Means over the phase.
The spike has a 500 ms file-polling thread for driving the test; the real app will not.

Close mode **destroy** (window destroyed on close, recreated on open), phases 120 s / 60 s / 60 s:

| Phase | Main WS | Main priv WS | Main commit | Main threads | Main CPU | WebView2 procs | Children priv WS | Total WS | Total priv WS |
|---|---|---|---|---|---|---|---|---|---|
| a: tray only, no window (2 min) | 15.0 MB | 1.6 MB | 2.4 MB | 3 (6 for the first 25 s) | 0.03 % | 0 | 0 | 15.0 MB | 1.6 MB |
| b: window open (1 min) | 26.2 MB | 3.6 MB | 5.2 MB | 30 | 0.14 % | 6 | 77.2 MB | 352.8 MB | 80.8 MB |
| c: after closing (1 min) | 26.5 MB | 3.6 MB | 5.1 MB | 28 falling to 26 | 0.12 % | **0** | 0 | 26.5 MB | 3.6 MB |

Close mode **hide** (window hidden on close, shown on open), phases 30 s / 60 s / 60 s:

| Phase | Main WS | Main priv WS | Main commit | WebView2 procs | Children priv WS | Total WS | Total priv WS |
|---|---|---|---|---|---|---|---|
| a: tray only | 15.3 MB | 1.9 MB | 2.5 MB | 0 | 0 | 15.3 MB | 1.9 MB |
| b: window open | 26.3 MB | 3.7 MB | 5.3 MB | 6 | 78.1 MB | 355.4 MB | 81.8 MB |
| c: after closing | 26.2 MB | 3.7 MB | 5.2 MB | **6 (still there)** | 78.4 MB | 366.9 MB | 82.1 MB |

The WebView2 "Total WS" is mostly shared pages counted once per process; private working set
is the figure that matches what the machine really pays.

## Teardown

- **Hiding does not release WebView2**: all 6 processes (browser, GPU, network utility, renderer,
  two more) stay for the whole minute, about 78 MB private.
- **Destroying the window does**: the 6 processes exit within the first sample after the close
  (under 8 s) and stay gone. The window opens again on request (checked: open, close, open,
  page renders and "ipc ok" again). The process stays alive as a tray after the last window is
  destroyed (with `prevent_exit`).
- What destroying leaves behind in the main process: working set +11.5 MB over the pre-window
  baseline (15.0 to 26.5 MB) and 26 to 28 threads against 3 (they decay slowly, 28 to 26 over a
  minute). Private working set is back within 2 MB of baseline (1.6 to 3.6 MB), so the budget row
  "within 10 MB of baseline within 30 s" holds in private working set but not in plain working set.
  Whether those threads and pages are reclaimed by a second close or only at exit was not tested.
  Worth a longer leak run (open and close 50 times) in stage E.

## Against the 40 MB idle target

The Tauri tray with no window uses 15 MB working set (1.6 MB private) and about 0 % CPU, well
under 40 MB. The native `Shell_NotifyIcon` comparison was therefore **not built**: Tauri meets
the target. This spike has no Tokio runtime, TLS or the core feeds; the real idle number will be
higher and must be measured again in stage E with `bureau-core` linked in.

## Recommendation for stage E

- Path A. Build the app in WSL for gnu, ship `WebView2Loader.dll` beside the exe in the NSIS
  package, pack with our own script. Note the MSVC build in CI would not need the DLL: the
  installer script should copy it only if present.
- Tray-first structure: `windows: []` in the config, create the settings window on demand,
  `prevent_exit` on `ExitRequested`, and **destroy** the window on close (the default behaviour;
  do not add a hide-on-close handler). No window is ever declared in the config.
- Add `windows_subsystem = "windows"` to the app's `main.rs`.
- Add a stage E check: open and close the window many times and watch the main process's
  threads and working set.
- Mind the AV risk: this exe ran from `target\win\`, which is excepted. A signed or
  installed `Bureau.exe` under `Program Files` has not been tested here.
