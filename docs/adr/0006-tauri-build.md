# 0006: How the tray app is built

Date: 2026-12-04 (result of the M1 spike, Task 2; details and numbers in
`companion-rs/spikes/archive/tauri-gnu/FINDINGS.md`).

## Result of the spike

- Cross-compile `x86_64-pc-windows-gnu` from WSL: worked first time (Tauri 2.13, no tauri-cli).
- `WebView2Loader.dll` needed beside the exe: yes (gnu links the loader dynamically).
- PE version info from `tauri.conf.json` (`publisher`, `copyright`, `shortDescription`): present.
- Runs from `companion-rs\target\win\` without an antivirus block: yes.
- Idle tray with no window: 15 MB working set, 1.6 MB private, about 0 % CPU. Opening the window
  starts six WebView2 processes (about 77 MB private); destroying the window ends them, hiding
  it does not.

## Decision

Path A: the app is built in WSL for the gnu target and packed by our NSIS script (no
tauri-cli), with `WebView2Loader.dll` shipped beside the exe. The tray starts with no window;
the settings window is created on demand and destroyed on close.
