# Rust companion M1 (Windows daily use) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

> **How much of this plan is detailed.** M1 is too large for one plan (about 8,000 lines in full). **Stages S (spikes), A (stats, media, covers) and B (actions, shortcuts) are written in full detail below.** **Stages C (pair, update, self-update), D (integrations), E (Tauri tray and settings window) and F (NSIS installer, migration, rollback) are written as task lists with files, interfaces and tests, and are marked "to be expanded into its own plan before work starts".** Each of those four gets its own plan file (`...-m1c.md` to `...-m1f.md`) once the stage before it is done, because the spike results (Task 2) and the real-board checkpoints change what they need. Do not start a stage C-F task from the outline alone.

**Goal:** The Rust companion replaces the Python `Bureau.exe` on this PC: every stat, media with covers, shortcuts and actions, pairing, updates, the four integrations (Govee, Claude, Transit app, GitHub), a Tauri tray and settings window, and an installer that migrates the old install.

**Architecture:** Same workspace as M0 (`companion-rs/`, design in `docs/superpowers/specs/2026-12-03-rust-companion-design.md`; read "Decisions", "Platform APIs → Windows", "Data flow", "Error handling", "Testing", "M1", "Risks"). The feed runner grows the Python `FeedRunner`'s features (change detection, backoff, steady heartbeat, binary frames, restart of a stalled feed); the session carries `config`, binary frames and a handler for what the board sends; providers read Windows through its own APIs; every message the Rust feeds produce is compared with what the Python feeds produce for the same inputs (golden files recorded once, committed).

**Tech Stack:** As M0 (Rust 1.100, Tokio, rustls/ring, tokio-tungstenite, `windows` crate) plus `image` (decode only; resampling is ported from Pillow so covers match byte for byte), `reqwest` (rustls, no proxy) from stage C, `toml_edit` (stage E), Tauri 2 (stage E, see Task 2), NSIS (stage F).

**Milestone order (changed 2026-12-03):** M0 → M1 → **M4** → M2 → M3. Python is deleted in M4, right after M1. So: whatever M1 does not port for Windows (STM transit, lyrics, files, countdowns, `screenshot`, `perf`, doctor warnings, the Rust mock board) goes to **M4**, not to M2/M3. macOS-only light kinds (`apple`) and Linux/Pi pieces stay in M3/M2. Until M4 the Python companion, its mock board and `mock_board.CHECKS` remain the reference, and the golden recorder in this plan lives next to them and is deleted with them.

---

## Ground rules for every task

(Copied from the M0 plan and updated.)

- Work on branch `feat/rust-companion-m1`, created from `dev` (Task 1 step 1). Never push without asking. Do not commit anything under `companion/` except where a task says so (Python is frozen: bug fixes only).
- **Never run cargo on Windows itself:** Trend Micro blocks cargo's build-script exes. Edit files and run git on Windows; run cargo in WSL on the same tree, with the target dir on the Linux side:
  `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo ...'`
- To run something on Windows (Windows-only tests, `bureau probe`, `run`, `doctor`, the app): cross-compile with `--target x86_64-pc-windows-gnu` and copy to `companion-rs\target\win\` (excepted from Trend Micro). Task 1 adds `scripts/win-build.sh` and `scripts/win-test.sh` for this; use them instead of hand-copying. If an exe is blocked anyway, stop and report; never work around the antivirus. CI builds the MSVC target.
- After every task, in WSL: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings`. All must be clean before the commit. (The Tauri app is outside this workspace, Task 2; it has its own commands, listed in stage E.)
- Windows-only tests (`#[cfg(windows)]`) are built in WSL with `scripts/win-test.sh <package>` and run from `target\win\`. A task that adds one says so.
- Never log or print a token, a key or a calendar URL. Tokens live in the `Token` type; `Debug` prints `Token(<redacted>)`. A webhook, API key or calendar URL in an error text is scrubbed before it is logged (stage C adds `redact`).
- The Python companion (installed `Bureau.exe`) must be **quit** before running `bureau run` on this PC: both use `%APPDATA%\bureau\companion.lock`. `probe`, `doctor` and `board-info` do not take the lock.
- Nothing the board sends is executed. `action` only names an id; the companion looks it up in its own config (AGENTS.md). No `shell=True` equivalent: no `cmd /c`, no PowerShell, no string handed to a shell. Process start is `CreateProcessW` on the configured line or `ShellExecuteW` on a configured target, never on anything from the board.
- The `windows` crate changes signatures between versions. The code below is written for windows 0.101 (the version M0's `Cargo.lock` has). If the compiler disagrees (for example `Option<u32>` against `u32`, a handle newtype, `WIN32_ERROR` against `Result`), adapt the call; do not change the behaviour. OS calls are kept in small functions so the adaptation is local, and the logic around them is pure and tested on Linux.
- Python parity: tests marked **golden** compare Rust output with files recorded from the Python companion (Task 6 sets up the recorder). The Rust tests never run Python. Re-record only when the Python behaviour is deliberately changed (it is frozen, so: almost never).
- Commit messages end with the attribution line the session gives; `git add` only the files the task names.

## M1 decisions that the plan encodes

| Question | Decision |
|---|---|
| Where does cargo run? | WSL only. Windows exes are `x86_64-pc-windows-gnu`, copied to `target\win\`. |
| Tauri 2 on that toolchain? | **Unknown until Task 2 (spike, STOP condition).** Expected path: cross-compile the app crate with `--target x86_64-pc-windows-gnu --features custom-protocol` in WSL (no `tauri-cli`, no bundler: our own NSIS script packs it). Fallback B: the app is built only in CI (`windows-2025`, MSVC) and downloaded as an artifact to `target\win\`. Fallback C: build on a cleaner Windows machine. Stages A-D and F do not depend on the answer. |
| Where does the app crate live? | In its own Cargo workspace, `companion-rs/app/`, depending on `../crates/bureau-core` by path, so `cargo test --workspace` in WSL never needs `webkit2gtk`. Pure logic the window needs (status, settings view, secret-state, CSP check) lives in `bureau-core` and is tested on Linux. |
| Cover pixels | Resampling is ported from Pillow (`ImagingResample`, fixed point), so PNG covers match Python **byte for byte**. JPEG decoders differ by ±1-2 levels and Pillow's DCT `draft` has no Rust equivalent, so JPEG covers are compared with a tolerance (mean abs error ≤ 3). The RGB565 packing and the accent colour are byte-exact from the same pixels. |
| GPU | Load and VRAM from PDH + DXGI. Temperature from `D3DKMT` perf data, hidden when the driver gives none. Python used NVML; some NVIDIA users may lose the temperature (open question). |
| Network stat | Hardware interfaces that are up (Ethernet, Wi-Fi, WWAN). Loopback and tunnels are left out, as the spec says (Python's psutil counted them: a deliberate small change). |
| Heartbeat | `StatsFeed` never blocks the others: each source runs on its own thread (`Poller`) with a 0.8 s limit and its last good numbers for 10 s, then unknown. The runner also restarts any feed that stalls (new instance, `begin` again) instead of stopping it. |
| Plaintext pairing | Dropped. The Rust companion speaks only `wss://`; `bureau pair --plaintext` does not exist. A computer paired before TLS pairs again (already in ADR 0005). |
| Uptime feed | The user's M1 list names `uptime`; the spec put it with M2. Planned in stage D (small, optional last task). Countdowns stay in M4. |
| Secrets and the webview | The user types a key into a field, the window sends it once to a fixed `set_secret` command, the core stores it, and it is never sent back: the window learns only "set" or "not set". |

## File map

```
companion-rs/
  scripts/win-build.sh, win-test.sh           cross-compile in WSL, copy to target\win\ (Task 1)
  tools/golden/record.py                      records Python outputs once (deleted with Python, M4)
  crates/bureau-core/src/
    poller.rs        NEW  a blocking read on its own thread, one at a time, with a limit
    feed.rs          REWRITE  Feed v2: Policy, Outgoing, FeedSet, Refresher, restart
    session.rs       EDIT config after welcome, binary frames, BoardHandler, welcome to feeds
    diag.rs          NEW  the board's `diag`, cleaned (clean_diag)
    art.rs           NEW  RGB565 frame, accent colour, Pillow-exact resample, process()
    cover.rs         NEW  which cover the board has, retries, size for the signal
    actions.rs       NEW  parse_action, MediaCommand, results, LaunchLimiter
    shortcut.rs      NEW  [[shortcuts]] config and the `config` message
    testing.rs       NEW  (feature "testing") JSON compare with numbers normalised
    config.rs        EDIT typed shortcuts
    tests/art_golden.rs NEW  covers against Pillow
  tests/golden/      NEW  (workspace level, shared) art/ (covers + expected), stats.json, media.json,
                          config.json, actions.json; read by tests in several crates
  crates/bureau-providers/src/
    lib.rs           EDIT re-exports, system_providers()
    stats.rs         NEW  Stats model, shaping, StatsFeed
    gpu_counters.rs  NEW  pure: PDH instance names -> per-adapter load
    media.rs         NEW  NowPlaying, MediaProvider, MediaFeed
    keys.rs          NEW  pure: "ctrl+shift+m" -> virtual keys
    handler.rs       NEW  CompanionHandler: diag + actions
    dispatcher.rs    NEW  ActionDispatcher: media/shortcut/light/agent
    windows/mod.rs   MOVED from windows.rs: WindowsStats (PDH CPU, RAM, disk, net)
    windows/pdh.rs, disk.rs, net.rs, gpu.rs      NEW
    windows/media.rs NEW  WinRT GlobalSystemMediaTransportControls
    windows/actions.rs NEW  SendInput, ShellExecuteW, CreateProcessW, LockWorkStation
  crates/bureau-cli/src/
    main.rs          EDIT  (stage C adds the subcommands)
    build.rs (module) NEW  assembles feeds + handler from config and providers
    run.rs, doctor.rs EDIT
  spikes/tauri-gnu/  NEW  Task 2 (own workspace, deleted or promoted in stage E)
  app/               stage E (own workspace)
  installer/         stage F
  crates/bureau-integrations/                  stage D (new crate)
docs/adr/0006-tauri-build.md                  Task 2 result
```

## Stages and the task list

| Stage | Tasks | Ends with something you can use | Detail |
|---|---|---|---|
| S spikes | 1 build scripts + WinRT/PDH link; 2 Tauri 2 on gnu | the build path is known | full |
| A | 3 Poller; 4 Feed v2; 5 session; 6 stats model + goldens; 7 PDH CPU, disk, net; 8 GPU; 9 art; 10 cover; 11 media feed; 12 WinRT media; 13 compose + doctor + checkpoint | `bureau run` sends every stat, media and covers to the real board | full |
| B | 14 shortcut config; 15 action parsing; 16 dispatcher + keys; 17 Windows runner; 18 wire + checkpoint | taps on the board start shortcuts, control media, lock | full |
| C | C1 mDNS; C2 pair; C3 releases; C4 board OTA; C5 board-info; C6 self-update; C7 CLI commands | `pair`, `update`, `check-update`, `board-info`, `self-update` | outline |
| D | D1 http; D2 Govee LAN + lights; D3 Govee BLE; D4 Govee cloud; D5 Claude hook + tracker; D6 Claude tokens, setup, omp, show, toasts; D7 Transit app; D8 GitHub; D9 uptime | the four integrations on the board | outline |
| E | E1 status + settings view (core); E2 app shell + tray + hidden window; E3 settings window; E4 autostart, single instance, update timer | tray app on this PC | outline |
| F | F1 NSIS script; F2 migration; F3 rollback + release flow; F4 install checks and the 24 h soak | `Bureau-Setup-0.3.0.exe` replaces the Python app | outline |

---

### Task 1: Build scripts and a WinRT/PDH link spike

**Why first:** M0 only linked Win32 calls from the gnu target. M1 needs WinRT (media, later Bluetooth and toasts), PDH and DXGI. If these do not link from `x86_64-pc-windows-gnu`, stage A needs another route. Find out in an hour, not after eight tasks.

**Files:**
- Create: `companion-rs/scripts/win-build.sh`, `companion-rs/scripts/win-test.sh`
- Create: `companion-rs/crates/bureau-providers/examples/probe_winapi.rs`
- Modify: `companion-rs/crates/bureau-providers/Cargo.toml`

- [ ] **Step 1: Branch**

```bash
git switch dev
git switch -c feat/rust-companion-m1
```

- [ ] **Step 2: The two scripts**

`companion-rs/scripts/win-build.sh`:

```bash
#!/usr/bin/env bash
# Cross-compile a Windows exe in WSL and copy it to companion-rs/target/win/ (a Trend Micro
# exception). Usage: scripts/win-build.sh [bin|example <name>]
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/bureau-target}"
T=x86_64-pc-windows-gnu
OUT="$(pwd)/target/win"
mkdir -p "$OUT"
case "${1:-bin}" in
  bin)     cargo build --release --target "$T" -p bureau-cli
           cp "$CARGO_TARGET_DIR/$T/release/bureau.exe" "$OUT/" ;;
  example) name="${2:?example name}"
           cargo build --release --target "$T" -p bureau-providers --example "$name"
           cp "$CARGO_TARGET_DIR/$T/release/examples/$name.exe" "$OUT/" ;;
  *) echo "usage: $0 [bin|example <name>]" >&2; exit 2 ;;
esac
echo "copied to $OUT (run it from Windows: companion-rs\\target\\win\\)"
```

`companion-rs/scripts/win-test.sh`:

```bash
#!/usr/bin/env bash
# Build a package's test binaries for Windows and copy them to target/win/tests/.
# Usage: scripts/win-test.sh bureau-providers   then, on Windows:
#   companion-rs\target\win\tests\<name>.exe --test-threads=1
set -euo pipefail
cd "$(dirname "$0")/.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/bureau-target}"
pkg="${1:?package}"
OUT="$(pwd)/target/win/tests"
mkdir -p "$OUT"
cargo test --target x86_64-pc-windows-gnu -p "$pkg" --no-run --message-format=json \
  | grep -o '"executable":"[^"]*\.exe"' | cut -d'"' -f4 \
  | while read -r exe; do cp "$exe" "$OUT/"; echo "  $(basename "$exe")"; done
echo "run them from Windows in companion-rs\\target\\win\\tests\\"
```

```bash
chmod +x companion-rs/scripts/*.sh
```

(If WSL says `bad interpreter: ^M`, the files were saved with CRLF: `sed -i 's/\r$//' companion-rs/scripts/*.sh`.)

- [ ] **Step 3: The probe example** (a throwaway; it is deleted at the end of the task)

Add to `companion-rs/crates/bureau-providers/Cargo.toml`, replacing the `windows` dependency line:

```toml
windows = { version = "0.101.0", features = [
  "Win32_Foundation", "Win32_System_SystemInformation", "Win32_System_Threading",
  "Win32_System_Performance", "Win32_System_WinRT", "Win32_Graphics_Dxgi",
  "Win32_System_LibraryLoader", "Win32_NetworkManagement_IpHelper", "Win32_NetworkManagement_Ndis",
  "Win32_Storage_FileSystem", "Win32_UI_Input_KeyboardAndMouse", "Win32_UI_WindowsAndMessaging",
  "Win32_UI_Shell", "Win32_System_Registry",
  "Media_Control", "Foundation", "Storage_Streams",
] }
```

`companion-rs/crates/bureau-providers/examples/probe_winapi.rs`:

```rust
//! Spike: do WinRT media, PDH and DXGI link and work from the gnu target?
#[cfg(windows)]
fn main() {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    use windows::Win32::System::Performance::{
        PdhAddEnglishCounterW, PdhCollectQueryData, PdhOpenQueryW,
    };
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    use windows::core::PCWSTR;

    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.expect("RoInitialize");
    let manager = Manager::RequestAsync().expect("RequestAsync").get().expect("manager");
    match manager.GetCurrentSession() {
        Ok(s) => {
            let p = s.TryGetMediaPropertiesAsync().unwrap().get().unwrap();
            println!("media: {:?} by {:?}", p.Title().unwrap().to_string(), p.Artist().unwrap().to_string());
        }
        Err(_) => println!("media: no session (play something and run again)"),
    }

    let mut query = 0isize;
    let mut counter = 0isize;
    let path: Vec<u16> = "\\Processor Information(_Total)\\% Processor Utility\0".encode_utf16().collect();
    // SAFETY: valid out-pointers and a NUL-terminated wide string.
    unsafe {
        assert_eq!(PdhOpenQueryW(PCWSTR::null(), 0, &mut query), 0);
        assert_eq!(PdhAddEnglishCounterW(query, PCWSTR(path.as_ptr()), 0, &mut counter), 0);
        assert_eq!(PdhCollectQueryData(query), 0);
    }
    println!("pdh: counter added");

    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.expect("DXGI factory");
    let mut i = 0;
    while let Ok(a) = unsafe { factory.EnumAdapters1(i) } {
        let d = unsafe { a.GetDesc1() }.unwrap();
        println!("gpu {i}: {:?} dedicated {} MB", String::from_utf16_lossy(&d.Description).trim_end_matches('\0'), d.DedicatedVideoMemory / 1048576);
        i += 1;
    }
}
#[cfg(not(windows))]
fn main() {}
```

- [ ] **Step 4: Build in WSL, run on Windows**

```bash
cd companion-rs && scripts/win-build.sh example probe_winapi
```

Expected: builds (first build pulls and compiles the `windows` crate with the new features: minutes); prints the copy path. Then on Windows (PowerShell, with Spotify or a browser playing):

```powershell
companion-rs\target\win\probe_winapi.exe
```

Expected: `media: "<title>" by "<artist>"` (or `no session`), `pdh: counter added`, one `gpu N:` line per adapter.

- [ ] **Step 5: STOP conditions**

- Link errors about `dlltool` or missing import libraries: `sudo apt install -y binutils-mingw-w64-x86-64` (the `windows` crate's raw-dylib imports need `x86_64-w64-mingw32-dlltool`), rebuild once.
- Still failing, or `probe_winapi.exe` is blocked by Trend Micro, or WinRT calls return `E_NOINTERFACE`/crash: **STOP and report.** Do not start stage A. The decision is the user's: (1) build the whole Windows providers crate in CI only, (2) use another COM/WinRT route, (3) move to a cleaner machine.
- If only a PDH or DXGI call fails, note which; the stat it feeds (CPU via `GetSystemTimes`, GPU hidden) has a fallback, continue.

- [ ] **Step 6: Delete the example, keep the features, commit**

```bash
git rm --cached companion-rs/crates/bureau-providers/examples/probe_winapi.rs 2>/dev/null; rm -f companion-rs/crates/bureau-providers/examples/probe_winapi.rs
git add companion-rs/scripts companion-rs/crates/bureau-providers/Cargo.toml companion-rs/Cargo.lock
git commit -m "companion-rs: WSL cross-build scripts; windows crate features for M1 (WinRT, PDH, DXGI linked from gnu)"
```

---

### Task 2: Spike: Tauri 2 from WSL to windows-gnu (STOP condition)

**What we know and don't.** Tauri 2's documented Windows targets are MSVC; its Linux-to-Windows cross-compile guide uses `cargo-xwin` (MSVC) and is marked experimental. The `x86_64-pc-windows-gnu` target is expected to compile (wry and `webview2-com` have gnu paths) but I am **not sure** of: (1) `webview2-com-sys` on gnu needs `WebView2Loader.dll` next to the exe at run time instead of a static lib (the installer would then ship it); (2) `tauri-build`'s resource step (manifest and PE version info) under mingw `windres`; (3) whether Trend Micro lets the result run. This task finds out. It uses no `tauri-cli`: the build is plain `cargo build`, with the frontend embedded because the `custom-protocol` feature is on.

**Files:**
- Create: `companion-rs/spikes/tauri-gnu/{Cargo.toml,build.rs,tauri.conf.json,src/main.rs,dist/index.html,capabilities/main.json,icons/icon.ico}`
- Create: `docs/adr/0006-tauri-build.md`

- [ ] **Step 1: The spike crate** (its own workspace, so `cargo test --workspace` never sees it)

`companion-rs/spikes/tauri-gnu/Cargo.toml`:

```toml
[workspace]

[package]
name = "tauri-gnu-spike"
version = "0.0.0"
edition = "2024"

[build-dependencies]
tauri-build = { version = "2", features = [] }

[dependencies]
tauri = { version = "2", features = ["tray-icon"] }

[features]
custom-protocol = ["tauri/custom-protocol"]
```

`build.rs`:

```rust
fn main() {
    tauri_build::build()
}
```

`tauri.conf.json`:

```json
{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "Bureau",
  "version": "0.0.0",
  "identifier": "dev.bureau.companion",
  "build": { "frontendDist": "./dist" },
  "app": {
    "withGlobalTauri": true,
    "windows": [{ "label": "main", "title": "Bureau", "width": 640, "height": 480, "visible": true }],
    "security": {
      "csp": "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src ipc: http://ipc.localhost",
      "freezePrototype": true
    }
  },
  "bundle": { "active": false, "publisher": "Bureau", "copyright": "MIT License", "shortDescription": "Bureau companion", "icon": ["icons/icon.ico"] }
}
```

`capabilities/main.json`:

```json
{ "identifier": "main", "windows": ["main"], "permissions": [] }
```

`dist/index.html`:

```html
<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Bureau spike</title></head>
<body><h1>It renders</h1><p id="out">waiting</p><script src="app.js"></script></body></html>
```

`dist/app.js`:

```js
document.getElementById("out").textContent = window.__TAURI__ ? "ipc ok" : "no ipc global";
```

`src/main.rs`:

```rust
fn main() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("run the spike");
}
```

Any 256x256 `.ico` works for `icons/icon.ico` (the spike's colour does not matter): create one with ImageMagick (`convert -size 256x256 xc:#2fb344 icons/icon.ico`) or copy one from a Tauri template.

- [ ] **Step 2: Build in WSL for gnu**

```bash
cd companion-rs/spikes/tauri-gnu
export CARGO_TARGET_DIR=$HOME/bureau-target-spike
cargo build --release --target x86_64-pc-windows-gnu --features custom-protocol 2>&1 | tail -30
ls -la $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/ | grep -i -E "tauri-gnu-spike|WebView2Loader"
```

Expected (if it works): `tauri-gnu-spike.exe`, and possibly a `WebView2Loader.dll` beside it. Record which.

- [ ] **Step 3: Run it on Windows**

```bash
mkdir -p ../../target/win/spike && cp $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/tauri-gnu-spike.exe ../../target/win/spike/ && cp $CARGO_TARGET_DIR/x86_64-pc-windows-gnu/release/WebView2Loader.dll ../../target/win/spike/ 2>/dev/null; true
```

```powershell
companion-rs\target\win\spike\tauri-gnu-spike.exe
(Get-Item companion-rs\target\win\spike\tauri-gnu-spike.exe).VersionInfo | Format-List CompanyName,ProductName,FileDescription,FileVersion,LegalCopyright
```

Check and write down: a window opens and shows "It renders" (WebView2 present: Windows 11 has it); the text says `ipc ok` (global injected, CSP did not break the page); the version info shows `Bureau` as company and product; no antivirus block; closing the window ends the process.

- [ ] **Step 4: Decide and record (ADR 0006)**

`docs/adr/0006-tauri-build.md`:

```markdown
# 0006: How the tray app is built

Date: 2026-12-03 (result of the M1 spike, Task 2).

## Result of the spike

- Cross-compile `x86_64-pc-windows-gnu` from WSL: <worked / failed: why>
- `WebView2Loader.dll` needed beside the exe: <yes / no>
- PE version info from `tauri.conf.json` (`publisher`, `copyright`, `shortDescription`): <present / absent>
- Runs from `companion-rs\target\win\` without an antivirus block: <yes / no>

## Decision

<Path A: the app is built in WSL for the gnu target and packed by our NSIS script (no tauri-cli).
 or Path B: the app is built only by CI on windows-2025 (MSVC) and fetched as an artifact.
 or Path C: ...>
```

Fill in the angle-bracket parts from steps 2-3 (this is the record of an observation, not a placeholder to leave).

**STOP conditions:**
- Build fails with an error not fixed by `sudo apt install -y binutils-mingw-w64-x86-64 gcc-mingw-w64-x86-64-posix` and one retry: choose **Path B** (CI builds the app). Stage E then uses `gh run download` into `target\win\` and every app task adds a CI step; tell the user, because the edit-run loop for the app becomes slow.
- Builds but the window is blank, crashes, or the CSP blocks the page: **STOP and report** with the exact message (Path B is still available).
- Builds, runs, but Trend Micro blocks it: stop and report; do not add exceptions or rename files to get around it.
- If it works, stage E is Path A.

- [ ] **Step 5: Commit (spike kept for stage E to copy from)**

```bash
git add companion-rs/spikes docs/adr/0006-tauri-build.md
git commit -m "companion-rs: Tauri 2 build spike and ADR 0006 (how the tray app is built)"
```

---

# Stage A: all Windows stats, media and covers in the CLI

**Ends with:** `bureau run` on this PC sends CPU, RAM, disk, network, GPU, now-playing and album covers to the real board, with the Python `Bureau.exe` quit.

### Task 3: `Poller` (a blocking read on its own thread, with a limit)

Port of feeds.py `Poller`: one read at a time; a read that overruns its limit is left running and its late answer is picked up by the next poll, so a wedged driver is never asked twice at once and never blocks the heartbeat.

**Files:**
- Create: `companion-rs/crates/bureau-core/src/poller.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs` (add `pub mod poller;`)

- [ ] **Step 1: Write the tests** (bottom of `poller.rs`; the module body in step 3)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn gives_the_reading() {
        let mut p = Poller::new("t", || 42);
        assert_eq!(p.poll(Duration::from_secs(2)), Ok(42));
    }

    #[test]
    fn a_slow_read_times_out_and_is_not_started_twice() {
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        let mut p = Poller::new("slow", move || {
            seen.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(400));
            7
        });
        assert!(p.poll(Duration::from_millis(50)).unwrap_err().contains("took longer"));
        assert!(p.poll(Duration::from_millis(50)).is_err()); // still the same read
        assert_eq!(p.poll(Duration::from_secs(3)), Ok(7)); // its late answer
        assert_eq!(calls.load(Ordering::SeqCst), 1, "one read, however many polls");
        assert_eq!(p.poll(Duration::from_secs(3)), Ok(7)); // now a second read starts
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_panic_is_an_error_and_the_thread_carries_on() {
        let n = Arc::new(AtomicU32::new(0));
        let seen = n.clone();
        let mut p = Poller::new("flaky", move || {
            assert!(seen.fetch_add(1, Ordering::SeqCst) != 0, "first read panics");
            1
        });
        assert_eq!(p.poll(Duration::from_secs(2)), Err("panicked".to_string()));
        assert_eq!(p.poll(Duration::from_secs(2)), Ok(1));
    }

    #[test]
    fn starting_all_then_finishing_all_runs_them_side_by_side() {
        let slow = || {
            std::thread::sleep(Duration::from_millis(300));
            1
        };
        let (mut a, mut b) = (Poller::new("a", slow), Poller::new("b", slow));
        let t0 = Instant::now();
        a.start();
        b.start();
        let deadline = Instant::now() + Duration::from_secs(3);
        assert_eq!((a.finish(deadline), b.finish(deadline)), (Ok(1), Ok(1)));
        assert!(t0.elapsed() < Duration::from_millis(550), "{:?}", t0.elapsed());
    }
}
```

- [ ] **Step 2: Run to see it fail**

Run (WSL): `cargo test -p bureau-core poller`
Expected: FAIL to compile (`Poller` not found).

- [ ] **Step 3: Write the module** (top of `poller.rs`)

```rust
//! A blocking read on a worker thread of its own: one at a time, with a time limit
//! (feeds.py `Poller`). A read that overruns is not cancelled (a thread can't be); its late
//! answer is what the next `finish` returns, and no second read is started meanwhile.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub struct Poller<T: Send + 'static> {
    name: String,
    request: Sender<()>,
    result: Receiver<Result<T, String>>,
    pending: bool,
}

impl<T: Send + 'static> Poller<T> {
    pub fn new(name: impl Into<String>, mut read: impl FnMut() -> T + Send + 'static) -> Self {
        let (request, wanted) = mpsc::channel::<()>();
        let (answer, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("bureau-poller".into())
            .spawn(move || {
                while wanted.recv().is_ok() {
                    let r = catch_unwind(AssertUnwindSafe(&mut read)).map_err(|_| "panicked".to_string());
                    if answer.send(r).is_err() {
                        break;
                    }
                }
            })
            .expect("start a poller thread");
        Self { name: name.into(), request, result, pending: false }
    }

    /// Asks for a reading unless one is already on its way. Never blocks.
    pub fn start(&mut self) {
        if !self.pending && self.request.send(()).is_ok() {
            self.pending = true;
        }
    }

    /// Waits until `deadline` for the reading `start` asked for.
    pub fn finish(&mut self, deadline: Instant) -> Result<T, String> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.result.recv_timeout(left) {
            Ok(r) => {
                self.pending = false;
                r
            }
            Err(RecvTimeoutError::Timeout) => Err(format!("{} took longer than allowed", self.name)),
            Err(RecvTimeoutError::Disconnected) => {
                self.pending = false;
                Err(format!("{}'s thread ended", self.name))
            }
        }
    }

    pub fn poll(&mut self, limit: Duration) -> Result<T, String> {
        self.start();
        self.finish(Instant::now() + limit)
    }
}
```

- [ ] **Step 4: Run the tests**

Run: `cargo test -p bureau-core poller`
Expected: 4 passed.

- [ ] **Step 5: Commit**

```bash
git add companion-rs/crates/bureau-core/src/poller.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: Poller, a blocking read on its own thread with a limit"
```

---

### Task 4: Feed v2 (change detection, backoff, steady heartbeat, binary frames, refresh, restart)

Replaces M0's `feed.rs`. What the Python `FeedRunner` does that M0's runner did not: send only a changed payload (unless `always`), back off after failures (network integrations), run the period from the round's start (the heartbeat), send binary frames after a message, resend at once after an action (`Refresher`), and let each feed set its own time limit. New: a feed that stalls is **restarted** (a fresh instance, `begin` again) instead of stopped, which is the "stalled stats feed" fix from the spec.

**Files:**
- Rewrite: `companion-rs/crates/bureau-core/src/feed.rs`
- Modify: `companion-rs/crates/bureau-providers/src/lib.rs`, `companion-rs/crates/bureau-cli/src/run.rs`, `companion-rs/crates/bureau-core/src/session.rs` (compile fixes only, finished in Task 5)

- [ ] **Step 1: Write the new `feed.rs`** (tests included; they are the spec)

```rust
//! One Feed per outbound message type, each on its own period (feeds.py `Feed` + `FeedRunner`).

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::protocol::{Message, Welcome};
use crate::reconnect::Level;

/// A failing network feed waits longer each time, up to this (feeds.py MAX_BACKOFF_S).
pub const MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);
/// A feed that stalled is made again after this pause.
pub const RESTART_PAUSE: Duration = Duration::from_secs(5);

pub type Payload = Map<String, Value>;

/// What goes to the board: a JSON message or a binary frame (album art).
pub enum Outgoing {
    Json(Message),
    Binary(Vec<u8>),
}

impl std::fmt::Debug for Outgoing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Outgoing::Json(m) => write!(f, "Json({m:?})"),
            Outgoing::Binary(b) => write!(f, "Binary({} bytes)", b.len()),
        }
    }
}

/// When a feed runs and what the runner does with what it reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// Seconds between rounds.
    pub period: Duration,
    /// One `read` (and `after`) may take this long; a feed that takes longer is restarted.
    pub timeout: Duration,
    /// Send every reading (the board ages it); false: only one that changed.
    pub always: bool,
    /// A failed read waits longer each time (network integrations).
    pub backoff: bool,
    /// The period runs from a round's start, not its end (the heartbeat).
    pub steady: bool,
}

impl Policy {
    pub const fn new(period: Duration) -> Self {
        Self { period, timeout: Duration::from_secs(5), always: false, backoff: false, steady: false }
    }
}

pub trait Feed: Send + 'static {
    /// The message type this feed sends.
    fn name(&self) -> &'static str;
    fn policy(&self) -> Policy;
    /// What this feed adds to `hello` (empty if it can't provide anything here).
    fn capabilities(&self) -> Vec<&'static str>;
    /// A session began: the board (maybe just restarted) has nothing yet. Must not block.
    fn begin(&mut self, _welcome: &Welcome) {}
    /// This round's payload; `None` when there is nothing to send. Runs on a worker thread, so
    /// it may block, up to `policy().timeout`.
    fn read(&mut self) -> Result<Option<Payload>, String>;
    /// After each round, whatever `read` said: more to send (a cover frame after `media`).
    fn after(&mut self) -> Vec<Outgoing> {
        Vec::new()
    }
}

/// How to make a feed (again, after a stall). Anything that must outlive one instance (a
/// shared handle) is captured by the closure.
pub type FeedSpec = Arc<dyn Fn() -> Box<dyn Feed> + Send + Sync>;

pub fn spec<F>(make: F) -> FeedSpec
where
    F: Fn() -> Box<dyn Feed> + Send + Sync + 'static,
{
    Arc::new(make)
}

/// Makes one feed send its next reading now, even if it equals the last (after an action).
#[derive(Clone)]
pub struct Refresher(Arc<Notify>);

impl Refresher {
    pub fn refresh(&self) {
        self.0.notify_one();
    }
}

struct Entry {
    name: &'static str,
    caps: Vec<&'static str>,
    make: FeedSpec,
    first: Option<Box<dyn Feed>>,
    refresh: Arc<Notify>,
}

/// The feeds of one session.
pub struct FeedSet {
    entries: Vec<Entry>,
}

impl FeedSet {
    pub fn new(specs: Vec<FeedSpec>) -> Self {
        let entries = specs
            .into_iter()
            .map(|make| {
                let feed = make();
                Entry {
                    name: feed.name(),
                    caps: feed.capabilities(),
                    make,
                    first: Some(feed),
                    refresh: Arc::new(Notify::new()),
                }
            })
            .collect();
        Self { entries }
    }

    /// Everything the feeds add to `hello`.
    pub fn capabilities(&self) -> Vec<&'static str> {
        self.entries.iter().flat_map(|e| e.caps.iter().copied()).collect()
    }

    pub fn refresher(&self, name: &str) -> Option<Refresher> {
        self.entries.iter().find(|e| e.name == name).map(|e| Refresher(e.refresh.clone()))
    }

    /// Runs every feed until the receiving side (the session) is gone. `on_error` hears
    /// `Some(error)` for each failure and `None` after each good read.
    pub async fn run<F>(self, welcome: Welcome, tx: mpsc::Sender<Outgoing>, on_error: F)
    where
        F: Fn(&'static str, Option<&str>) + Send + Sync + Clone + 'static,
    {
        let mut tasks = JoinSet::new();
        for entry in self.entries {
            tasks.spawn(run_one(entry, welcome.clone(), tx.clone(), on_error.clone()));
        }
        drop(tx);
        while let Some(joined) = tasks.join_next().await {
            if let Err(e) = joined {
                on_error("feeds", Some(&format!("a feed's task failed: {e}")));
            }
        }
    }
}

/// The wait after `failures` failures in a row: doubling, never above `max(period, MAX_BACKOFF)`.
pub fn backoff_delay(period: Duration, failures: u32) -> Duration {
    let factor = 2u32.saturating_pow(failures.min(30));
    period.checked_mul(factor).unwrap_or(MAX_BACKOFF).min(MAX_BACKOFF.max(period))
}

async fn run_one<F>(entry: Entry, welcome: Welcome, tx: mpsc::Sender<Outgoing>, on_error: F)
where
    F: Fn(&'static str, Option<&str>) + Send + Sync + Clone + 'static,
{
    let Entry { name, make, mut first, refresh, .. } = entry;
    loop {
        // One pass of this loop is one life of the feed object.
        let mut feed = first.take().unwrap_or_else(|| make());
        feed.begin(&welcome);
        let policy = feed.policy();
        let mut last: Option<Payload> = None;
        let mut failures: u32 = 0;
        loop {
            let started = Instant::now();
            // The feed goes to a worker thread and comes back with its result, so a panic is
            // caught and a hang costs only this feed (which is then made again).
            let work = tokio::task::spawn_blocking(move || {
                let read = catch_unwind(AssertUnwindSafe(|| feed.read()));
                let extra = if read.is_ok() {
                    catch_unwind(AssertUnwindSafe(|| feed.after())).unwrap_or_default()
                } else {
                    Vec::new()
                };
                (feed, read, extra)
            });
            let (back, read, extra) = match tokio::time::timeout(policy.timeout, work).await {
                Ok(Ok(done)) => done,
                Ok(Err(e)) => {
                    on_error(name, Some(&format!("its worker failed: {e}; restarting")));
                    break;
                }
                Err(_) => {
                    on_error(
                        name,
                        Some(&format!("didn't answer within {} s; restarting", policy.timeout.as_secs())),
                    );
                    break;
                }
            };
            feed = back;
            let mut delay = policy.period;
            match read {
                Ok(Ok(payload)) => {
                    failures = 0;
                    on_error(name, None);
                    if let Some(map) = payload
                        && (policy.always || last.as_ref() != Some(&map))
                    {
                        last = Some(map.clone());
                        if tx.send(Outgoing::Json(Message::new(name, map))).await.is_err() {
                            return;
                        }
                    }
                }
                Ok(Err(e)) => {
                    if policy.backoff {
                        failures += 1;
                        delay = backoff_delay(policy.period, failures);
                        on_error(name, Some(&format!("{e} (next try in {} s)", delay.as_secs())));
                    } else {
                        on_error(name, Some(&e));
                    }
                }
                Err(_) => on_error(name, Some("panicked")),
            }
            for out in extra {
                if tx.send(out).await.is_err() {
                    return;
                }
            }
            if policy.steady {
                delay = delay.saturating_sub(started.elapsed());
            }
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                () = refresh.notified() => last = None,
                () = tx.closed() => return,
            }
        }
        tokio::select! {
            () = tokio::time::sleep(RESTART_PAUSE) => {}
            () = tx.closed() => return,
        }
    }
}

/// Logs a part going wrong (or recovering) once, not every second (feeds.py `Troubles`).
#[derive(Debug, Default)]
pub struct Troubles {
    failing: HashMap<&'static str, String>,
}

impl Troubles {
    /// `Some(error)` after a failure, `None` after a good read. Returns what to log, only when
    /// the state changed: the first failure, a different error text, or recovery.
    pub fn report(&mut self, name: &'static str, error: Option<&str>) -> Option<(Level, String)> {
        match error {
            None => self
                .failing
                .remove(name)
                .map(|_| (Level::Info, format!("{name} is working again"))),
            Some(text) => {
                if self.failing.get(name).is_some_and(|last| last == text) {
                    return None;
                }
                self.failing.insert(name, text.to_string());
                Some((Level::Warn, format!("{name} failed: {text}")))
            }
        }
    }
}

/// The usual `on_error` for `FeedSet::run`: `Troubles` writing to the log.
pub fn log_troubles() -> impl Fn(&'static str, Option<&str>) + Clone + Send + Sync + 'static {
    let troubles = Arc::new(Mutex::new(Troubles::default()));
    move |name, error| {
        let line = troubles.lock().map(|mut t| t.report(name, error)).unwrap_or(None);
        match line {
            Some((Level::Info, text)) => tracing::info!("{text}"),
            Some((_, text)) => tracing::warn!("{text}"),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    type Log = Arc<Mutex<Vec<String>>>;
    type Step = Arc<dyn Fn(u32) -> Result<Option<Payload>, String> + Send + Sync>;

    fn recorder() -> (Log, impl Fn(&'static str, Option<&str>) + Clone + Send + Sync + 'static) {
        let log: Log = Arc::default();
        let seen = log.clone();
        (log, move |name, e| {
            seen.lock().unwrap().push(format!("{name}: {}", e.unwrap_or("ok")));
        })
    }

    fn map(v: Value) -> Payload {
        v.as_object().unwrap().clone()
    }

    fn always(period_s: u64) -> Policy {
        Policy { always: true, ..Policy::new(Duration::from_secs(period_s)) }
    }

    /// What `read` does on its n-th call (1-based), counted per instance.
    struct Script {
        name: &'static str,
        policy: Policy,
        calls: u32,
        step: Step,
        frames: Vec<Vec<u8>>,
        begins: Option<Arc<AtomicU32>>,
    }
    impl Feed for Script {
        fn name(&self) -> &'static str {
            self.name
        }
        fn policy(&self) -> Policy {
            self.policy
        }
        fn capabilities(&self) -> Vec<&'static str> {
            vec![]
        }
        fn begin(&mut self, _w: &Welcome) {
            if let Some(b) = &self.begins {
                b.fetch_add(1, SeqCst);
            }
        }
        fn read(&mut self) -> Result<Option<Payload>, String> {
            self.calls += 1;
            (self.step)(self.calls)
        }
        fn after(&mut self) -> Vec<Outgoing> {
            self.frames.iter().cloned().map(Outgoing::Binary).collect()
        }
    }

    fn script(
        name: &'static str,
        policy: Policy,
        step: impl Fn(u32) -> Result<Option<Payload>, String> + Send + Sync + 'static,
    ) -> FeedSpec {
        let step: Step = Arc::new(step);
        spec(move || {
            Box::new(Script { name, policy, calls: 0, step: step.clone(), frames: vec![], begins: None })
        })
    }

    fn welcome() -> Welcome {
        Welcome { firmware: None, art_max: None }
    }

    fn kind(o: &Outgoing) -> String {
        match o {
            Outgoing::Json(m) => m.kind.clone(),
            Outgoing::Binary(b) => format!("bin{}", b.len()),
        }
    }

    async fn until(mut done: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the condition never came true");
    }

    #[test]
    fn backoff_doubles_and_is_capped() {
        let s = Duration::from_secs;
        assert_eq!(backoff_delay(s(1), 1), s(2));
        assert_eq!(backoff_delay(s(1), 2), s(4));
        assert_eq!(backoff_delay(s(1), 10), s(900)); // 1024 capped
        assert_eq!(backoff_delay(s(1), 99), s(900));
        assert_eq!(backoff_delay(s(60), 1), s(120));
        assert_eq!(backoff_delay(s(1000), 1), s(1000)); // never below the period
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_feed_doesnt_stop_another_and_ends_with_the_session() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let set = FeedSet::new(vec![
            script("bad", always(1), |_| Err("boom".into())),
            script("good", always(1), |_| Ok(Some(map(json!({}))))),
        ]);
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        for _ in 0..3 {
            assert_eq!(kind(&rx.recv().await.unwrap()), "good");
        }
        drop(rx);
        tokio::time::timeout(Duration::from_secs(10), task).await.unwrap().unwrap();
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l == "bad: boom"), "{log:?}");
        assert!(log.iter().any(|l| l == "good: ok"), "{log:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_panicking_feed_is_reported_and_carries_on() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let set = FeedSet::new(vec![script("flaky", always(1), |n| {
            assert!(n != 2, "deliberate panic in a test feed");
            Ok(Some(map(json!({}))))
        })]);
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        for _ in 0..3 {
            assert_eq!(kind(&rx.recv().await.unwrap()), "flaky");
        }
        drop(rx);
        task.await.unwrap();
        let log = log.lock().unwrap();
        assert!(log.iter().any(|l| l == "flaky: panicked"), "{log:?}");
        assert!(log.last().unwrap() != "flaky: panicked", "recovered: {log:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_changed_payload_is_sent_unless_the_feed_says_always() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let calls = Arc::new(AtomicU32::new(0));
        let seen = calls.clone();
        let set = FeedSet::new(vec![script("lights", Policy::new(Duration::from_secs(1)), move |n| {
            seen.store(n, SeqCst);
            Ok(Some(map(json!({"v": if n < 4 { 1 } else { 2 }}))))
        })]);
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        let first = rx.recv().await.unwrap();
        let second = rx.recv().await.unwrap();
        let (Outgoing::Json(a), Outgoing::Json(b)) = (first, second) else { panic!() };
        assert_eq!((a.data["v"].clone(), b.data["v"].clone()), (json!(1), json!(2)));
        assert!(calls.load(SeqCst) >= 4, "calls 2 and 3 were read but not sent");
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_network_feed_backs_off() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let policy = Policy { backoff: true, ..always(1) };
        let set = FeedSet::new(vec![script("github", policy, |n| {
            if n < 3 { Err("503".into()) } else { Ok(Some(map(json!({})))) }
        })]);
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        assert_eq!(kind(&rx.recv().await.unwrap()), "github");
        let took = t0.elapsed();
        assert!(took >= Duration::from_secs(6) && took < Duration::from_secs(7), "{took:?}");
        let log = log.lock().unwrap().clone();
        assert!(log.contains(&"github: 503 (next try in 2 s)".to_string()), "{log:?}");
        assert!(log.contains(&"github: 503 (next try in 4 s)".to_string()), "{log:?}");
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_steady_feed_keeps_its_rhythm_whatever_a_read_costs() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let policy = Policy { steady: true, ..always(10) };
        let set = FeedSet::new(vec![script("stats", policy, |_| {
            std::thread::sleep(Duration::from_millis(30)); // real time, not virtual
            Ok(Some(map(json!({}))))
        })]);
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        rx.recv().await.unwrap();
        rx.recv().await.unwrap();
        // virtual time only moves while the runner sleeps: two rounds, one 10 s period between
        assert_eq!(t0.elapsed(), Duration::from_secs(10));
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn refresh_sends_the_next_reading_at_once_even_if_unchanged() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let set = FeedSet::new(vec![script("media", Policy::new(Duration::from_secs(1000)), |_| {
            Ok(Some(map(json!({"playing": false}))))
        })]);
        let refresher = set.refresher("media").unwrap();
        assert!(set.refresher("nope").is_none());
        let t0 = Instant::now();
        let task = tokio::spawn(set.run(welcome(), tx, on_error));
        rx.recv().await.unwrap();
        refresher.refresh();
        rx.recv().await.unwrap();
        assert!(t0.elapsed() < Duration::from_secs(1000));
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn binary_frames_follow_their_message() {
        let (tx, mut rx) = mpsc::channel(8);
        let (_, on_error) = recorder();
        let step: Step = Arc::new(|_| Ok(Some(map(json!({"playing": true})))));
        let make = spec(move || {
            Box::new(Script {
                name: "media",
                policy: always(1),
                calls: 0,
                step: step.clone(),
                frames: vec![vec![1, 2, 3]],
                begins: None,
            })
        });
        let task = tokio::spawn(FeedSet::new(vec![make]).run(welcome(), tx, on_error));
        assert_eq!(kind(&rx.recv().await.unwrap()), "media");
        assert_eq!(kind(&rx.recv().await.unwrap()), "bin3");
        drop(rx);
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_feed_is_made_again_and_told_a_session_began() {
        let (tx, mut rx) = mpsc::channel(8);
        let (log, on_error) = recorder();
        let instances = Arc::new(AtomicU32::new(0));
        let begins = Arc::new(AtomicU32::new(0));
        let (release, stuck) = std::sync::mpsc::channel::<()>();
        let stuck = Arc::new(Mutex::new(stuck));
        let (count, began) = (instances.clone(), begins.clone());
        let make = spec(move || {
            let id = count.fetch_add(1, SeqCst);
            let stuck = stuck.clone();
            let step: Step = Arc::new(move |_| {
                if id == 0 {
                    let _ = stuck.lock().unwrap().recv(); // the first instance never answers
                    Ok(None)
                } else {
                    Ok(Some(map(json!({"instance": id}))))
                }
            });
            Box::new(Script { name: "stats", policy: always(1), calls: 0, step, frames: vec![], begins: Some(began.clone()) })
        });
        let task = tokio::spawn(FeedSet::new(vec![make]).run(welcome(), tx, on_error));
        // A blocked worker thread keeps the paused clock from running by itself.
        tokio::time::advance(Duration::from_secs(6)).await;
        until(|| log.lock().unwrap().iter().any(|l| l.starts_with("stats: didn't answer"))).await;
        tokio::time::advance(RESTART_PAUSE + Duration::from_secs(1)).await;
        let Outgoing::Json(m) = rx.recv().await.unwrap() else { panic!() };
        assert_eq!(m.data["instance"], json!(1));
        assert_eq!((instances.load(SeqCst), begins.load(SeqCst)), (2, 2));
        drop(release);
        drop(rx);
        tokio::time::timeout(Duration::from_secs(30), task).await.unwrap().unwrap();
    }

    #[test]
    fn capabilities_come_from_every_feed() {
        struct Caps(&'static str, &'static [&'static str]);
        impl Feed for Caps {
            fn name(&self) -> &'static str {
                self.0
            }
            fn policy(&self) -> Policy {
                Policy::new(Duration::from_secs(1))
            }
            fn capabilities(&self) -> Vec<&'static str> {
                self.1.to_vec()
            }
            fn read(&mut self) -> Result<Option<Payload>, String> {
                Ok(None)
            }
        }
        let set = FeedSet::new(vec![
            spec(|| Box::new(Caps("stats", &["stats.cpu", "stats.ram"]))),
            spec(|| Box::new(Caps("media", &["media"]))),
        ]);
        assert_eq!(set.capabilities(), vec!["stats.cpu", "stats.ram", "media"]);
    }

    #[test]
    fn troubles_log_once_per_state_change() {
        let mut t = Troubles::default();
        assert_eq!(t.report("stats", None), None, "good reads say nothing");
        let first = t.report("stats", Some("no sensor")).unwrap();
        assert_eq!(first, (Level::Warn, "stats failed: no sensor".to_string()));
        assert_eq!(t.report("stats", Some("no sensor")), None, "same text: silent");
        assert_eq!(t.report("stats", Some("other")).unwrap().1, "stats failed: other");
        assert_eq!(t.report("media", Some("x")).unwrap().0, Level::Warn, "per feed");
        assert_eq!(t.report("stats", None), Some((Level::Info, "stats is working again".to_string())));
        assert_eq!(t.report("stats", None), None, "recovery is reported once");
    }
}
```

- [ ] **Step 2: Make the other crates compile against it**

M0's `StatsFeed` (in `bureau-providers/src/lib.rs`) implements the old trait. Replace its `impl Feed for StatsFeed` block with this stopgap (Task 6 moves and extends it), and `Policy`/`Payload` imports:

```rust
impl Feed for StatsFeed {
    fn name(&self) -> &'static str {
        "stats"
    }
    fn policy(&self) -> bureau_core::feed::Policy {
        // The heartbeat: always sent, every second, on a steady rhythm.
        bureau_core::feed::Policy {
            always: true,
            steady: true,
            ..bureau_core::feed::Policy::new(Duration::from_secs(1))
        }
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.provider.capabilities()
    }
    fn read(&mut self) -> Result<Option<bureau_core::feed::Payload>, String> {
        Ok(Some(self.provider.read().to_data()))
    }
}
```

and its test `stats_feed_always_sends` becomes `let m = f.read().unwrap().unwrap(); assert_eq!(m.len(), 0);`.

In `bureau-cli/src/run.rs` change `make_feeds` to return `FeedSet`:

```rust
use bureau_core::feed::{FeedSet, spec};

fn make_feeds() -> FeedSet {
    FeedSet::new(vec![spec(|| Box::new(StatsFeed::new(system_stats())))])
}
```

and in `attempt`: `let caps = feeds.capabilities();` (replacing the `flat_map`). The `session::run(ws, h, &token, feeds)` call is adapted in Task 5; until then `session.rs` does not compile, so do steps 2-3 of Task 5 before running the workspace tests. For this task run only core's feed tests:

- [ ] **Step 3: Run the feed tests**

In `session.rs` temporarily add `#![allow(unused)]`-free minimal edits? No: do not. Instead run Task 5 steps 1-3 now, then:

Run: `cargo test -p bureau-core feed`
Expected: all tests in `feed::tests` pass (12 tests: backoff, failing, panicking, changed-only, backoff run, steady, refresh, binary, stalled, capabilities, troubles).

- [ ] **Step 4: Commit** (together with Task 5, since neither compiles alone)

See Task 5 step 7.

---

### Task 5: The session carries `config`, binary frames, the feeds' welcome, and a handler for the board's messages

**Files:**
- Modify: `companion-rs/crates/bureau-core/src/session.rs`
- Create: `companion-rs/crates/bureau-core/src/diag.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs` (`pub mod diag;`), `companion-rs/crates/bureau-cli/src/run.rs`

- [ ] **Step 1: `diag.rs` tests first** (`companion-rs/crates/bureau-core/src/diag.rs`, bottom)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn data(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn keeps_the_known_fields_checked() {
        let raw = data(json!({
            "firmware": "0.1.0\u{1b}[31m", "uptime_s": 3600, "rssi": -58, "lv_objects": 1075,
            "httpd_stack_free": 2100, "reset_reason": "poweron",
            "heap": {"internal_free": 61234, "psram_free": 6815744, "bogus": 1},
            "evil": "dropped"
        }));
        let clean = clean_diag(&raw);
        assert_eq!(
            Value::Object(clean.clone()),
            json!({
                "firmware": "0.1.0[31m", "reset_reason": "poweron", "uptime_s": 3600, "lv_objects": 1075,
                "rssi": -58, "httpd_stack_free": 2100,
                "heap": {"internal_free": 61234, "psram_free": 6815744}
            })
        );
        assert_eq!(rssi(&clean), Some(-58));
    }

    #[test]
    fn rejects_junk_numbers() {
        let clean = clean_diag(&data(json!({"rssi": 5, "uptime_s": -1, "lv_objects": true, "httpd_stack_free": "9", "heap": {"psram_free": 1e12}})));
        assert!(clean.is_empty(), "{clean:?}");
        assert_eq!(rssi(&clean), None);
    }
}
```

- [ ] **Step 2: `diag.rs` module** (top)

```rust
//! The board's `diag` (PROTOCOL.md): the known fields, checked (app.py `clean_diag`).

use serde_json::{Map, Value};

use crate::text::printable;

fn number(v: Option<&Value>, low: f64, high: f64) -> Option<i64> {
    let n = v?.as_f64()?; // bools and strings are not numbers here
    (n.is_finite() && (low..=high).contains(&n)).then_some(n as i64)
}

/// Known fields only, in the order the Python companion writes `board-diag.json`.
pub fn clean_diag(data: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for key in ["firmware", "reset_reason"] {
        if let Some(Value::String(s)) = data.get(key) {
            out.insert(key.into(), printable(s, 32).into());
        }
    }
    for (key, low, high) in [
        ("uptime_s", 0.0, 4_294_967_296.0),
        ("lv_objects", 0.0, 1e6),
        ("rssi", -127.0, 0.0),
        ("httpd_stack_free", 0.0, 1e6),
    ] {
        if let Some(n) = number(data.get(key), low, high) {
            out.insert(key.into(), n.into());
        }
    }
    if let Some(Value::Object(heap)) = data.get("heap") {
        let mut clean = Map::new();
        for key in ["internal_free", "internal_min_free", "internal_largest", "psram_free", "psram_min_free"] {
            if let Some(n) = number(heap.get(key), 0.0, 4_294_967_296.0) {
                clean.insert(key.into(), n.into());
            }
        }
        if !clean.is_empty() {
            out.insert("heap".into(), Value::Object(clean));
        }
    }
    out
}

/// The Wi-Fi signal in a cleaned `diag`.
pub fn rssi(clean: &Map<String, Value>) -> Option<i64> {
    clean.get("rssi").and_then(Value::as_i64)
}
```

Add `pub mod diag;` to `lib.rs`.

- [ ] **Step 3: Edit `session.rs`**

Replace the imports and everything from `pub async fn run<S>` down to the end of `run_with` (the tests module stays, edited in step 4) with:

```rust
// --- imports (replace M0's use lines) ---
use std::sync::Arc;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::feed::{FeedSet, Outgoing, log_troubles};
use crate::protocol::{Message, Reply, Welcome, classify_reply};

/// What the companion does with the messages the board sends after `welcome` (everything
/// except the `busy`/`replaced` errors, which end the session): `diag`, `action`.
/// `handle` must not block: do the work on another task and put any answer into `out`.
pub trait BoardHandler: Send + Sync + 'static {
    fn handle(&self, msg: Message, out: mpsc::Sender<Outgoing>);
}

/// A handler that ignores everything (the probe, tests).
pub struct IgnoreBoard;
impl BoardHandler for IgnoreBoard {
    fn handle(&self, _msg: Message, _out: mpsc::Sender<Outgoing>) {}
}

/// What a session needs besides the feeds.
pub struct Extras {
    /// Sent right after `welcome` (PROTOCOL.md `config`).
    pub config: Option<Message>,
    pub handler: Arc<dyn BoardHandler>,
}

pub async fn run<S>(ws: S, hello: Message, token: &str, feeds: FeedSet, extras: Extras) -> SessionResult
where
    S: Stream<Item = Result<Ws, WsError>> + Sink<Ws, Error = WsError> + Unpin,
{
    run_with(ws, hello, token, extras, move |welcome, tx| {
        tokio::spawn(feeds.run(welcome, tx, log_troubles()))
    })
    .await
}

/// `run`, with whatever produces the outgoing messages (`start`, given the welcome and the
/// channel's sender) left to the caller, so tests can drive the connection without feeds.
async fn run_with<S>(
    mut ws: S,
    hello: Message,
    token: &str,
    extras: Extras,
    start: impl FnOnce(Welcome, mpsc::Sender<Outgoing>) -> JoinHandle<()>,
) -> SessionResult
where
    S: Stream<Item = Result<Ws, WsError>> + Sink<Ws, Error = WsError> + Unpin,
{
    let not_signed_in = |end| SessionResult { end, signed_in_for: None, welcome: None };
    if let Err(e) = send(&mut ws, Ws::text(hello.encode())).await {
        return not_signed_in(End::Lost(e));
    }
    let deadline = tokio::time::Instant::now() + HELLO_TIMEOUT;
    let first = loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(Some(Ok(Ws::Ping(_) | Ws::Pong(_)))) => {}
            Ok(Some(Ok(Ws::Text(t)))) => break t.to_string(),
            Ok(Some(Ok(Ws::Binary(_)))) => {
                return not_signed_in(End::Lost("expected welcome, got a binary frame".into()));
            }
            Ok(Some(Ok(_))) | Ok(None) => {
                return not_signed_in(End::Lost("the board closed the connection".into()));
            }
            Ok(Some(Err(e))) => return not_signed_in(End::Lost(e.to_string())),
            Err(_) => return not_signed_in(End::Lost("no answer to hello within 5 s".into())),
        }
    };
    let welcome = match Message::decode(&first).map(|m| classify_reply(&m, &[token])) {
        Ok(Reply::Welcome(w)) => w,
        Ok(Reply::Busy { code, by }) => return not_signed_in(End::Busy(describe_busy(&code, &by))),
        Ok(Reply::Refused { code }) => return not_signed_in(End::Refused(code)),
        Ok(Reply::Unexpected(t)) => return not_signed_in(End::Lost(format!("expected welcome, got {t}"))),
        Err(e) => return not_signed_in(End::Lost(e.to_string())),
    };
    tracing::info!("connected to board (firmware {})", welcome.firmware.as_deref().unwrap_or("?"));
    let started = Instant::now();
    if let Some(config) = &extras.config
        && let Err(e) = send(&mut ws, Ws::text(config.encode())).await
    {
        return SessionResult { end: End::Lost(e), signed_in_for: Some(started.elapsed()), welcome: Some(welcome) };
    }
    let (tx, mut rx) = mpsc::channel::<Outgoing>(32);
    let feeds_task = start(welcome.clone(), tx.clone());
    let mut ping = tokio::time::interval_at(started + PING_EVERY, PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_heard = started;
    let end = loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(out) = out else { break End::Closed };
                let frame = match out {
                    Outgoing::Json(m) => Ws::text(m.encode()),
                    Outgoing::Binary(b) => Ws::binary(b),
                };
                if let Err(e) = send(&mut ws, frame).await {
                    break End::Lost(e);
                }
            }
            _ = ping.tick() => {
                if let Err(e) = send(&mut ws, Ws::Ping(Default::default())).await {
                    break End::Lost(e);
                }
            }
            () = tokio::time::sleep_until(last_heard + SILENCE_LIMIT) => {
                break End::Lost(format!("no answer from the board for {} s", SILENCE_LIMIT.as_secs()));
            }
            incoming = ws.next() => {
                if matches!(incoming, Some(Ok(_))) {
                    last_heard = Instant::now();
                }
                match incoming {
                    None => break End::Closed,
                    Some(Err(e)) => break End::Lost(e.to_string()),
                    Some(Ok(Ws::Close(_))) => break End::Closed,
                    Some(Ok(Ws::Text(text))) => match Message::decode(&text) {
                        Ok(m) => match classify_reply(&m, &[token]) {
                            Reply::Busy { code, by } => break End::Busy(describe_busy(&code, &by)),
                            _ => extras.handler.handle(m, tx.clone()),
                        },
                        Err(e) => tracing::warn!("bad message from board: {e}"),
                    },
                    Some(Ok(_)) => {} // ping/pong are answered by tungstenite; binary isn't expected
                }
            }
        }
    };
    drop(rx);
    drop(tx);
    feeds_task.abort();
    let _ = tokio::time::timeout(Duration::from_secs(2), SinkExt::close(&mut ws)).await;
    SessionResult { end, signed_in_for: Some(started.elapsed()), welcome: Some(welcome) }
}
```

Remove the now-unused `use crate::text::printable;` and `use crate::feed::{Feed, ...}` lines from M0's header.

In `bureau-cli/src/run.rs`, `attempt` builds the extras (Task 13 finishes the real ones; for now an empty config and the ignoring handler):

```rust
use bureau_core::session::{self, End, Extras, IgnoreBoard};
...
            let extras = Extras { config: None, handler: std::sync::Arc::new(IgnoreBoard) };
            let joined = tokio::spawn(async move { session::run(ws, h, &token, feeds, extras).await }).await;
```

- [ ] **Step 4: Update the session tests and add three**

In the tests module: `hello_msg()` etc. stay. `idle_session` and the other two M0 tests call `run_with(ws, hello_msg(), "tok-en-value", |tx| ...)`; change them to the new shape:

```rust
fn extras() -> Extras {
    Extras { config: None, handler: Arc::new(IgnoreBoard) }
}

async fn idle_session(ws: Mem) -> SessionResult {
    run_with(ws, hello_msg(), "tok-en-value", extras(), |_welcome, tx| {
        tokio::spawn(async move {
            let _tx = tx;
            std::future::pending::<()>().await;
        })
    })
    .await
}
```

and in `a_send_that_never_completes_is_lost_after_10_s` use `run_with(client, hello_msg(), "tok-en-value", extras(), move |_w, tx| {...})`, with `tx.send(Outgoing::Json(big))` and `tx_out: mpsc::Sender<mpsc::Sender<Outgoing>>`. Add `use crate::feed::Outgoing;` and `use std::sync::Arc;` to the test imports. Then add:

```rust
    #[tokio::test(start_paused = true)]
    async fn config_follows_welcome_and_binary_frames_go_out_as_binary() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            let config = server.next().await.unwrap().unwrap();
            let frame = server.next().await.unwrap().unwrap();
            let _ = server.close(None).await;
            (config, frame)
        });
        let cfg = Message::new("config", json!({"shortcuts": []}).as_object().unwrap().clone());
        let extras = Extras { config: Some(cfg), handler: Arc::new(IgnoreBoard) };
        let result = run_with(client, hello_msg(), "tok-en-value", extras, |_w, tx| {
            tokio::spawn(async move {
                tx.send(Outgoing::Binary(vec![1, 2, 3])).await.unwrap();
                std::future::pending::<()>().await;
            })
        })
        .await;
        assert_eq!(result.end, End::Closed);
        let (config, frame) = board.await.unwrap();
        assert!(matches!(&config, Ws::Text(t) if t.contains("\"type\":\"config\"")), "{config:?}");
        assert_eq!(frame, Ws::binary(vec![1u8, 2, 3]));
    }

    #[tokio::test(start_paused = true)]
    async fn the_welcome_reaches_the_feeds() {
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            let w = Message::new("welcome", json!({"firmware": "9.9.9", "art_max": 352}).as_object().unwrap().clone());
            server.send(Ws::text(w.encode())).await.unwrap();
            let _ = server.close(None).await;
        });
        let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
        let result = run_with(client, hello_msg(), "tok-en-value", extras(), move |w, tx| {
            let _ = seen_tx.send(w);
            tokio::spawn(async move {
                let _tx = tx;
                std::future::pending::<()>().await;
            })
        })
        .await;
        board.await.unwrap();
        let w = seen_rx.await.unwrap();
        assert_eq!((w.firmware.as_deref(), w.art_max), (Some("9.9.9"), Some(352)));
        assert_eq!(result.end, End::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_from_the_board_reaches_the_handler_and_its_answer_goes_back() {
        struct Echo;
        impl BoardHandler for Echo {
            fn handle(&self, msg: Message, out: mpsc::Sender<Outgoing>) {
                if msg.kind == "action" {
                    let reply = Message::new("action_result", json!({"ok": true}).as_object().unwrap().clone());
                    let _ = out.try_send(Outgoing::Json(reply));
                }
            }
        }
        let (client, mut server) = pair(64 * 1024).await;
        let board = tokio::spawn(async move {
            let _hello = server.next().await;
            server.send(welcome_frame()).await.unwrap();
            let action = Message::new("action", json!({"kind": "media", "id": "next"}).as_object().unwrap().clone());
            server.send(Ws::text(action.encode())).await.unwrap();
            let reply = server.next().await.unwrap().unwrap();
            let _ = server.close(None).await;
            reply
        });
        let extras = Extras { config: None, handler: Arc::new(Echo) };
        let result = run_with(client, hello_msg(), "tok-en-value", extras, |_w, tx| {
            tokio::spawn(async move {
                let _tx = tx;
                std::future::pending::<()>().await;
            })
        })
        .await;
        assert_eq!(result.end, End::Closed);
        let reply = board.await.unwrap();
        assert!(matches!(&reply, Ws::Text(t) if t.contains("action_result")), "{reply:?}");
    }
```

- [ ] **Step 5: Run the core tests**

Run: `cargo test -p bureau-core`
Expected: all pass (the M0 session tests, the three new ones, diag, feed, poller).

- [ ] **Step 6: Workspace checks**

Run: `cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: clean. (`bureau-cli`'s `run.rs` tests are unchanged.)

- [ ] **Step 7: Commit Tasks 4 and 5 together**

```bash
git add companion-rs/crates
git commit -m "bureau-core: Feed v2 (change detection, backoff, restart, binary frames) and a session with config, handler and diag"
```

---

### Task 6: The stats model, shaped like Python's, and the first golden file

Moves `Stats` out of `lib.rs` and widens it to the sections the board shows (cpu, ram, disk, net, gpu), with Python's rounding and its "unknown is null, never 0" rules. Sets up the golden recorder.

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/stats.rs`, `companion-rs/crates/bureau-core/src/testing.rs`
- Create: `companion-rs/tools/golden/record.py`, `companion-rs/tests/golden/stats.json`
- Create: `companion-rs/crates/bureau-providers/tests/golden_stats.rs`
- Modify: `companion-rs/crates/bureau-providers/src/lib.rs` (replace), `.../src/windows.rs` → `.../src/windows/mod.rs`, both `Cargo.toml`s, `bureau-core/src/lib.rs`

- [ ] **Step 1: The test helper in core** (`bureau-core/src/testing.rs`, behind a feature)

```rust
//! Helpers for tests in several crates (feature `testing`).

use serde_json::{Number, Value};

/// JSON with every number as f64, so `61` and `61.0` compare equal (Python writes
/// `61.0` for a float that is whole; the Rust side may write either). Object order never
/// matters to `Value`'s equality.
pub fn normalise(v: &Value) -> Value {
    match v {
        Value::Number(n) => Number::from_f64(n.as_f64().unwrap_or(f64::NAN)).map_or(Value::Null, Value::Number),
        Value::Array(a) => Value::Array(a.iter().map(normalise).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), normalise(v))).collect()),
        other => other.clone(),
    }
}

#[track_caller]
pub fn assert_json_eq(got: &Value, want: &Value) {
    assert_eq!(normalise(got), normalise(want), "\n got: {got}\nwant: {want}");
}

/// `protocol/fixtures`'s sibling for recorded Python outputs: `companion-rs/tests/golden`.
pub fn golden_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden")
}
```

`bureau-core/Cargo.toml`: add

```toml
[features]
testing = []
```

`bureau-core/src/lib.rs`: add `#[cfg(feature = "testing")] pub mod testing;`. `bureau-providers/Cargo.toml` `[dev-dependencies]`: `bureau-core = { path = "../bureau-core", features = ["testing"] }`, `serde_json` already present.

- [ ] **Step 2: The recorder, stats group** (`companion-rs/tools/golden/record.py`; later tasks add groups)

```python
"""Records what the Python companion produces, for the Rust parity tests (companion-rs/tests/golden).

Run from companion/:   uv run --extra art python ../companion-rs/tools/golden/record.py [group ...]
Python is frozen, so this runs once per ported feed; the Rust tests never run it. Deleted with
companion/ in M4.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

OUT = Path(__file__).resolve().parents[2] / "tests" / "golden"


def write(name: str, data) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / name).write_text(json.dumps(data, indent=1, sort_keys=True) + "\n", encoding="utf-8")
    print("wrote", name)


def record_stats() -> None:
    from bureau.providers.common import stats as S

    # cpu %, memory [total, available], disk [used, total], net [[sent, recv] before, [sent, recv] after, seconds]
    inputs = [
        {"cpu": 23.449, "mem": [34359738368, 19327352832], "disk": [442700000000, 1024209543168],
         "net": [[1000000, 5000000], [1150000, 5290000], 1.0]},
        {"cpu": 0.25, "mem": [8589934592, 8589934591], "disk": [0, 500000000000],
         "net": [[10, 10], [5, 5], 1.0]},                                   # counters went back: unknown
        {"cpu": 100.0, "mem": [17179869184, 0], "disk": [999999999999, 1000000000000],
         "net": [[0, 0], [125000, 250000], 2.0]},
        {"cpu": 0.35, "mem": [4294967296, 1048576], "disk": [536870912, 1073741824],
         "net": [[0, 0], [1, 1], 0.0]},                                     # no time passed: the 1 ms floor
        {"cpu": 12.05, "mem": [1073741824, 1073741823], "disk": [1610612736, 3221225472],
         "net": [[7, 9], [7, 9], 5.0]},
    ]
    cases = []
    for c in inputs:
        before, after, dt = c["net"]
        nets = [SimpleNamespace(bytes_sent=before[0], bytes_recv=before[1]),
                SimpleNamespace(bytes_sent=after[0], bytes_recv=after[1])]
        fake = SimpleNamespace(
            cpu_percent=mock.Mock(side_effect=[0.0, c["cpu"]]),
            virtual_memory=lambda c=c: SimpleNamespace(total=c["mem"][0], available=c["mem"][1]),
            disk_usage=lambda _p, c=c: SimpleNamespace(used=c["disk"][0], total=c["disk"][1], free=c["disk"][1] - c["disk"][0]),
            net_io_counters=mock.Mock(side_effect=nets),
        )
        with mock.patch.object(S, "psutil", fake), mock.patch.object(S.time, "monotonic", side_effect=[0.0, dt]):
            provider = S.PsutilStats()
            cases.append({"input": c, "expected": provider.read()})
    write("stats.json", cases)


GROUPS = {"stats": record_stats}

if __name__ == "__main__":
    for g in (sys.argv[1:] or GROUPS):
        GROUPS[g]()
```

Run (from `companion/`): `uv run --extra art python ../companion-rs/tools/golden/record.py stats`
Expected: `wrote stats.json`; open it: five cases, each `expected` has `cpu`, `ram`, `disk`, `net` (case 2's `net` is `{"down_kbps": null, "up_kbps": null}`).

- [ ] **Step 3: Write the tests** (`bureau-providers/src/stats.rs`, bottom, and the golden test)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    #[test]
    fn rounding_is_pythons_round_half_to_even() {
        assert_eq!(round1(0.25), 0.2);
        assert_eq!(round1(0.35), 0.3); // 0.35 is a hair under in binary
        assert_eq!(round1(23.449), 23.4);
        assert_eq!(round1(2.675), 2.7);
    }

    #[test]
    fn temperatures_that_are_placeholders_are_unknown() {
        for bad in [0.0, -273.0, 255.0, 0.5, 151.0, f64::NAN] {
            assert_eq!(plausible_temp(bad), None, "{bad}");
        }
        assert_eq!(plausible_temp(54.04), Some(54.0));
    }

    #[test]
    fn cpu_load_from_time_deltas() {
        assert_eq!(cpu_load((100, 200, 100), (175, 300, 200)), Some(62.5));
        assert_eq!(cpu_load((100, 200, 100), (100, 200, 100)), None);
        assert_eq!(cpu_load((100, 200, 100), (300, 300, 100)), Some(0.0));
    }

    #[test]
    fn traffic_counts_real_hardware_that_is_up() {
        assert!(counts_for_traffic(6, true, true)); // Ethernet
        assert!(counts_for_traffic(71, true, true)); // Wi-Fi
        assert!(!counts_for_traffic(24, true, true)); // loopback
        assert!(!counts_for_traffic(131, true, true)); // tunnel
        assert!(!counts_for_traffic(6, false, true)); // down
        assert!(!counts_for_traffic(6, true, false)); // virtual (Hyper-V, VPN)
    }

    #[test]
    fn net_rates_in_kilobits_a_second() {
        let n = net_rates((1_000_000, 5_000_000), (1_150_000, 5_290_000), 1.0).unwrap();
        assert_eq!((n.up_kbps, n.down_kbps), (Some(1200.0), Some(2320.0)));
        assert_eq!(net_rates((10, 10), (5, 5), 1.0), None, "counters went back");
    }

    #[test]
    fn unknown_values_are_null_and_missing_sections_are_left_out() {
        let s = Stats { cpu: Some(Cpu { load: None, temp: None }), ..Stats::default() };
        assert_eq!(Value::Object(s.to_data()), json!({"cpu": {"load": null, "temp": null}}));
    }

    #[test]
    fn nulled_keeps_the_sections_and_forgets_the_numbers() {
        let s = Stats {
            cpu: Some(Cpu { load: Some(5.0), temp: Some(40.0) }),
            gpu: Some(Gpu { load: Some(9.0), ..Gpu::default() }),
            ..Stats::default()
        };
        assert_eq!(
            Value::Object(s.nulled().to_data()),
            json!({"cpu": {"load": null, "temp": null},
                   "gpu": {"load": null, "vram_used_mb": null, "vram_total_mb": null, "temp": null}})
        );
    }

    // ---- StatsFeed: the heartbeat never waits for a bad source ----------------------------

    struct Fake {
        read: Box<dyn FnMut() -> Stats + Send>,
    }
    impl StatsProvider for Fake {
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["stats.cpu"]
        }
        fn read(&mut self) -> Stats {
            (self.read)()
        }
    }
    fn source(read: impl FnMut() -> Stats + Send + 'static) -> StatsSource {
        StatsSource { name: "fake", provider: Box::new(Fake { read: Box::new(read) }) }
    }
    fn cpu(load: f64) -> Stats {
        Stats { cpu: Some(Cpu { load: Some(load), temp: None }), ..Stats::default() }
    }

    #[test]
    fn a_slow_source_costs_the_heartbeat_nothing() {
        let n = Arc::new(Mutex::new(0u32));
        let seen = n.clone();
        let mut feed = StatsFeed::new(vec![source(move || {
            let mut n = seen.lock().unwrap();
            *n += 1;
            if *n == 2 {
                std::thread::sleep(Duration::from_millis(1500)); // a wedged driver
                return cpu(6.0);
            }
            cpu(5.0)
        })]);
        let first = feed.read().unwrap().unwrap();
        assert_eq!(Value::Object(first)["cpu"]["load"], json!(5.0));
        let t0 = std::time::Instant::now();
        let second = feed.read().unwrap().unwrap(); // the slow read: the last good numbers
        assert!(t0.elapsed() < Duration::from_millis(1300), "{:?}", t0.elapsed());
        assert_eq!(Value::Object(second)["cpu"]["load"], json!(5.0));
    }

    #[test]
    fn a_dead_source_goes_unknown_after_10_s() {
        let n = Arc::new(Mutex::new(0u32));
        let seen = n.clone();
        let mut feed = StatsFeed::new(vec![source(move || {
            let mut n = seen.lock().unwrap();
            *n += 1;
            assert!(*n == 1, "broken after the first read");
            cpu(5.0)
        })]);
        let clock = Arc::new(Mutex::new(std::time::Instant::now()));
        let c = clock.clone();
        feed.set_clock(Box::new(move || *c.lock().unwrap()));
        assert_eq!(Value::Object(feed.read().unwrap().unwrap())["cpu"]["load"], json!(5.0));
        // the source fails now, but its last numbers still count for 10 s
        assert_eq!(Value::Object(feed.read().unwrap().unwrap())["cpu"]["load"], json!(5.0));
        *clock.lock().unwrap() += Duration::from_secs(11);
        assert_eq!(
            Value::Object(feed.read().unwrap().unwrap()),
            json!({"cpu": {"load": null, "temp": null}})
        );
    }

    #[test]
    fn sources_are_merged_and_advertised() {
        let gpu = Stats { gpu: Some(Gpu { load: Some(61.0), ..Gpu::default() }), ..Stats::default() };
        let mut feed = StatsFeed::new(vec![source(|| cpu(1.0)), source(move || gpu)]);
        assert_eq!(feed.capabilities(), vec!["stats.cpu", "stats.cpu"]);
        let data = Value::Object(feed.read().unwrap().unwrap());
        assert_eq!(data["cpu"]["load"], json!(1.0));
        assert_eq!(data["gpu"]["load"], json!(61.0));
        assert!(feed.policy().always && feed.policy().steady);
    }

    #[test]
    fn nothing_to_read_is_an_empty_heartbeat() {
        let mut feed = StatsFeed::new(vec![]);
        assert!(feed.read().unwrap().unwrap().is_empty());
    }
}
```

`bureau-providers/tests/golden_stats.rs`:

```rust
//! **golden**: the Rust shaping of raw readings equals what the Python PsutilStats produces.

use bureau_core::testing::{assert_json_eq, golden_dir};
use bureau_providers::stats::*;
use serde_json::Value;

#[test]
fn raw_readings_shape_like_python() {
    let text = std::fs::read_to_string(golden_dir().join("stats.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(cases.len() >= 5);
    for case in cases {
        let i = &case["input"];
        let u = |v: &Value| v.as_u64().unwrap();
        let (mem, disk) = (&i["mem"], &i["disk"]);
        let (before, after, dt) = (&i["net"][0], &i["net"][1], i["net"][2].as_f64().unwrap());
        let got = Stats {
            cpu: Some(Cpu { load: Some(shape_cpu(i["cpu"].as_f64().unwrap())), temp: None }),
            ram: Some(shape_ram(u(&mem[0]), u(&mem[1]))),
            disk: Some(shape_disk(u(&disk[0]), u(&disk[1]))),
            net: Some(net_rates((u(&before[0]), u(&before[1])), (u(&after[0]), u(&after[1])), dt).unwrap_or_default()),
            gpu: None,
        };
        assert_json_eq(&Value::Object(got.to_data()), &case["expected"]);
    }
}
```

- [ ] **Step 4: Run to see them fail**

Run: `cargo test -p bureau-providers`
Expected: FAIL to compile (`stats` module missing).

- [ ] **Step 5: Write `stats.rs` and the new `lib.rs`**

`companion-rs/crates/bureau-providers/src/stats.rs` (above the tests):

```rust
//! What the board shows about this computer: the model, Python's rounding, and the heartbeat feed.

use std::time::{Duration, Instant};

use bureau_core::feed::{Feed, Payload, Policy, log_troubles};
use bureau_core::poller::Poller;
use serde_json::{Value, json};

/// A source that takes longer than this gives its last numbers instead (feeds.py).
pub const STATS_READ_TIMEOUT: Duration = Duration::from_millis(800);
/// A source silent this long is sent as unknown (null), not as its last numbers.
pub const STATS_STALE: Duration = Duration::from_secs(10);

/// Python's `round(x, 1)`: correctly rounded, ties to even (Rust's `{:.1}` does the same).
pub fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

/// A sensor reading in °C, or None for the 0 / -273 / 255 some drivers report when they have none.
pub fn plausible_temp(v: f64) -> Option<f64> {
    (v.is_finite() && (1.0..=150.0).contains(&v)).then(|| round1(v))
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Cpu {
    pub load: Option<f64>,
    pub temp: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ram {
    pub used_mb: Option<u64>,
    pub total_mb: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Disk {
    pub used_gb: Option<f64>,
    pub total_gb: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Net {
    pub up_kbps: Option<f64>,
    pub down_kbps: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Gpu {
    pub load: Option<f64>,
    pub vram_used_mb: Option<u64>,
    pub vram_total_mb: Option<u64>,
    pub temp: Option<f64>,
}

/// `Some(section)` = this computer has the section (its capability is advertised); a field
/// inside is `None` when it could not be read just now (sent as null, never 0).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    pub cpu: Option<Cpu>,
    pub ram: Option<Ram>,
    pub disk: Option<Disk>,
    pub net: Option<Net>,
    pub gpu: Option<Gpu>,
}

impl Stats {
    /// The other's sections replace ours where it has them.
    pub fn merge(&mut self, other: Stats) {
        self.cpu = other.cpu.or(self.cpu);
        self.ram = other.ram.or(self.ram);
        self.disk = other.disk.or(self.disk);
        self.net = other.net.or(self.net);
        self.gpu = other.gpu.or(self.gpu);
    }

    /// The same sections, every value unknown (feeds.py `_null_like`).
    pub fn nulled(&self) -> Stats {
        Stats {
            cpu: self.cpu.map(|_| Cpu::default()),
            ram: self.ram.map(|_| Ram::default()),
            disk: self.disk.map(|_| Disk::default()),
            net: self.net.map(|_| Net::default()),
            gpu: self.gpu.map(|_| Gpu::default()),
        }
    }

    /// The `stats` payload: only the sections this computer has, in the Python order.
    pub fn to_data(&self) -> Payload {
        let mut data = Payload::new();
        let mut put = |key: &str, v: Value| {
            data.insert(key.into(), v);
        };
        if let Some(c) = self.cpu {
            put("cpu", json!({"load": c.load, "temp": c.temp}));
        }
        if let Some(r) = self.ram {
            put("ram", json!({"used_mb": r.used_mb, "total_mb": r.total_mb}));
        }
        if let Some(d) = self.disk {
            put("disk", json!({"used_gb": d.used_gb, "total_gb": d.total_gb}));
        }
        if let Some(n) = self.net {
            put("net", json!({"up_kbps": n.up_kbps, "down_kbps": n.down_kbps}));
        }
        if let Some(g) = self.gpu {
            put(
                "gpu",
                json!({"load": g.load, "vram_used_mb": g.vram_used_mb, "vram_total_mb": g.vram_total_mb, "temp": g.temp}),
            );
        }
        data
    }
}

pub fn shape_cpu(load: f64) -> f64 {
    round1(load)
}

/// Percent busy between two (idle, kernel, user) samples; kernel time includes idle time.
pub fn cpu_load(prev: (u64, u64, u64), now: (u64, u64, u64)) -> Option<f64> {
    let idle = now.0.saturating_sub(prev.0);
    let total = now.1.saturating_sub(prev.1) + now.2.saturating_sub(prev.2);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle) as f64 / total as f64 * 100.0;
    Some(round1(busy.clamp(0.0, 100.0)))
}

pub fn ram_mb(total_bytes: u64, available_bytes: u64) -> Ram {
    const MB: u64 = 1024 * 1024;
    Ram { used_mb: Some(total_bytes.saturating_sub(available_bytes) / MB), total_mb: Some(total_bytes / MB) }
}
pub use ram_mb as shape_ram;

pub fn shape_disk(used_bytes: u64, total_bytes: u64) -> Disk {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    Disk { used_gb: Some(round1(used_bytes as f64 / GB)), total_gb: Some(round1(total_bytes as f64 / GB)) }
}

/// Which network interfaces count as this computer's traffic: real hardware that is up and
/// is Ethernet (6), Wi-Fi (71) or mobile broadband (243, 244): not loopback, tunnels or the
/// virtual adapters of Hyper-V and VPNs.
pub fn counts_for_traffic(if_type: u32, up: bool, hardware: bool) -> bool {
    up && hardware && matches!(if_type, 6 | 71 | 243 | 244)
}

/// Kilobits a second between two (sent, received) byte counts; None if a counter went back.
pub fn net_rates(prev: (u64, u64), now: (u64, u64), dt_s: f64) -> Option<Net> {
    if now.0 < prev.0 || now.1 < prev.1 {
        return None;
    }
    let dt = dt_s.max(1e-3);
    let kbps = |a: u64, b: u64| round1((b - a) as f64 * 8.0 / 1000.0 / dt);
    Some(Net { up_kbps: Some(kbps(prev.0, now.0)), down_kbps: Some(kbps(prev.1, now.1)) })
}

pub trait StatsProvider: Send {
    fn capabilities(&self) -> Vec<&'static str>;
    fn read(&mut self) -> Stats;
}

pub struct StatsSource {
    pub name: &'static str,
    pub provider: Box<dyn StatsProvider>,
}

struct Part {
    name: &'static str,
    caps: Vec<&'static str>,
    poller: Poller<Stats>,
    last: Stats,
    ok_at: Option<Instant>,
}

/// The heartbeat: every source once a second, never late (feeds.py `StatsFeed`).
pub struct StatsFeed {
    parts: Vec<Part>,
    now: Box<dyn Fn() -> Instant + Send>,
    trouble: Box<dyn Fn(&'static str, Option<&str>) + Send>,
}

impl StatsFeed {
    pub fn new(sources: Vec<StatsSource>) -> Self {
        let parts = sources
            .into_iter()
            .filter_map(|s| {
                let caps = s.provider.capabilities();
                if caps.is_empty() {
                    return None;
                }
                let mut provider = s.provider;
                Some(Part {
                    name: s.name,
                    caps,
                    poller: Poller::new(format!("stats ({})", s.name), move || provider.read()),
                    last: Stats::default(),
                    ok_at: None,
                })
            })
            .collect();
        Self { parts, now: Box::new(Instant::now), trouble: Box::new(log_troubles()) }
    }

    #[cfg(test)]
    fn set_clock(&mut self, now: Box<dyn Fn() -> Instant + Send>) {
        self.now = now;
    }
}

impl Feed for StatsFeed {
    fn name(&self) -> &'static str {
        "stats"
    }
    fn policy(&self) -> Policy {
        Policy { always: true, steady: true, ..Policy::new(Duration::from_secs(1)) }
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.parts.iter().flat_map(|p| p.caps.iter().copied()).collect()
    }
    /// Every source at once, each on its own thread with the same 0.8 s limit. A source that is
    /// slow or broken contributes its last good numbers for 10 s, then unknown; the others are
    /// unaffected. Never fails and returns within the limit.
    fn read(&mut self) -> Result<Option<Payload>, String> {
        for p in &mut self.parts {
            p.poller.start();
        }
        let deadline = Instant::now() + STATS_READ_TIMEOUT;
        let now = (self.now)();
        let mut merged = Stats::default();
        for p in &mut self.parts {
            match p.poller.finish(deadline) {
                Ok(s) => {
                    p.last = s;
                    p.ok_at = Some(now);
                    (self.trouble)(p.name, None);
                }
                Err(e) => (self.trouble)(p.name, Some(&e)),
            }
            let stale = p.ok_at.is_none_or(|t| now.saturating_duration_since(t) > STATS_STALE);
            merged.merge(if stale { p.last.nulled() } else { p.last });
        }
        Ok(Some(merged.to_data()))
    }
}
```

`companion-rs/crates/bureau-providers/src/lib.rs` (replace the whole file):

```rust
//! What the companion reads from this computer, through the OS's own API.

pub mod stats;

pub use stats::*;

#[cfg(windows)]
pub mod windows;

/// This OS's stats sources (M1: Windows; elsewhere none yet, so nothing is advertised).
pub fn system_stats_sources() -> Vec<StatsSource> {
    #[cfg(windows)]
    {
        vec![StatsSource { name: "windows", provider: Box::new(windows::WindowsStats::new()) }]
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}
```

Move the Windows file and fix it for the new model:

```bash
mkdir -p companion-rs/crates/bureau-providers/src/windows
git mv companion-rs/crates/bureau-providers/src/windows.rs companion-rs/crates/bureau-providers/src/windows/mod.rs
```

In `windows/mod.rs`: change the imports to `use crate::{Cpu, Ram, Stats, StatsProvider, cpu_load, ram_mb};`, add `impl Default`-free constructor `pub fn new() -> Self { Self::default() }`, set `Cpu { load, temp: None }` in `read`, and in the test change `ram.used_mb <= ram.total_mb` to compare the unwrapped values (`ram.used_mb.unwrap() <= ram.total_mb.unwrap()`, `ram.total_mb.unwrap() > 512`). Task 7 fills in disk and net there.

`bureau-cli`: replace `system_stats()` uses: in `run.rs` `make_feeds` → `spec(|| Box::new(StatsFeed::new(system_stats_sources())))`, in `doctor.rs` build `let mut stats = StatsFeed::new(system_stats_sources());` and read through `stats.capabilities()` / `stats.read()` (Task 13 rewrites the doctor; for now print the capability list and the JSON of one read). Fix imports: `use bureau_providers::{StatsFeed, system_stats_sources};` and `use bureau_core::feed::Feed;`.

- [ ] **Step 6: Run the tests**

Run: `cargo test -p bureau-providers && cargo test --workspace`
Expected: passes, including `raw_readings_shape_like_python` (5 cases) and the four `StatsFeed` tests (the slow-source one takes ~1 s).

- [ ] **Step 7: Commit**

```bash
git add companion-rs/crates companion-rs/tools companion-rs/tests companion-rs/Cargo.lock
git commit -m "bureau-providers: stats model with Python's rounding, StatsFeed with per-source limits, golden recorder"
```

---

### Task 7: Windows CPU (PDH), disk and network

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/windows/{pdh.rs,disk.rs,net.rs}`
- Modify: `companion-rs/crates/bureau-providers/src/windows/mod.rs`

The pure rules (`counts_for_traffic`, `net_rates`, `shape_disk`) are already tested (Task 6). This task is the OS calls.

- [ ] **Step 1: Write the Windows test first** (replace the test in `windows/mod.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    /// Windows only: build with scripts/win-test.sh bureau-providers, run on Windows.
    #[test]
    fn reads_this_computer() {
        let mut s = WindowsStats::new();
        let first = s.read();
        assert_eq!(first.cpu.unwrap().load, None, "one sample has nothing to compare with: unknown, not 0");
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let second = s.read();
        let load = second.cpu.unwrap().load.expect("a load after two samples");
        assert!((0.0..=100.0).contains(&load), "{load}");
        let ram = second.ram.unwrap();
        assert!(ram.total_mb.unwrap() > 512 && ram.used_mb.unwrap() <= ram.total_mb.unwrap());
        let disk = second.disk.unwrap();
        assert!(disk.total_gb.unwrap() > 1.0 && disk.used_gb.unwrap() <= disk.total_gb.unwrap(), "{disk:?}");
        let net = second.net.unwrap();
        // a computer with no real network interface up would have None: this PC has one
        assert!(net.up_kbps.is_some() && net.down_kbps.is_some(), "{net:?}");
    }

    #[test]
    fn pdh_cpu_utility_gives_a_load() {
        let mut c = pdh::CpuUtility::open().expect("the Processor Information counter");
        assert_eq!(c.load(), None, "the first sample is unknown");
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let load = c.load().expect("a load");
        assert!((0.0..=100.0).contains(&load), "{load}");
    }
}
```

- [ ] **Step 2: Run to see it fail**

Run (WSL): `scripts/win-test.sh bureau-providers` → FAIL to compile (`pdh`, `new`'s new fields, `disk` missing). On Linux `cargo test -p bureau-providers` still passes (the module is `cfg(windows)`).

- [ ] **Step 3: `pdh.rs`** (the Performance Data Helper: counters with locale-independent names)

```rust
//! PDH: performance counters read by their English names (`PdhAddEnglishCounterW`).

use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhGetFormattedCounterValue,
    PdhOpenQueryW,
};
use windows::core::PCWSTR;

use crate::stats::round1;

const PDH_MORE_DATA: u32 = 0x800007D2;
/// `PDH_CSTATUS_VALID_DATA` and `PDH_CSTATUS_NEW_DATA`: the value can be used.
fn usable(status: u32) -> bool {
    status == 0 || status == 1
}

fn check(status: u32, what: &str) -> Result<(), String> {
    if status == 0 { Ok(()) } else { Err(format!("{what} failed: 0x{status:08X}")) }
}

pub struct Query {
    handle: isize,
}
#[derive(Clone, Copy)]
pub struct Counter(isize);

impl Query {
    pub fn open() -> Result<Self, String> {
        let mut handle = 0isize;
        // SAFETY: a valid out-pointer; no data source (the live counters).
        check(unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) }, "PdhOpenQueryW")?;
        Ok(Self { handle })
    }

    pub fn add(&self, path: &str) -> Result<Counter, String> {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let mut counter = 0isize;
        // SAFETY: `wide` is NUL-terminated and outlives the call; a valid out-pointer.
        check(
            unsafe { PdhAddEnglishCounterW(self.handle, PCWSTR(wide.as_ptr()), 0, &mut counter) },
            "PdhAddEnglishCounterW",
        )?;
        Ok(Counter(counter))
    }

    pub fn collect(&self) -> Result<(), String> {
        // SAFETY: a query handle from `open`.
        check(unsafe { PdhCollectQueryData(self.handle) }, "PdhCollectQueryData")
    }

    /// One value of a single-instance counter (None until two samples exist).
    pub fn value(&self, counter: Counter) -> Option<f64> {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: a counter of this query and a valid out-struct.
        let st = unsafe { PdhGetFormattedCounterValue(counter.0, PDH_FMT_DOUBLE, None, &mut v) };
        // SAFETY: the double member is the one PDH_FMT_DOUBLE fills.
        (st == 0 && usable(v.CStatus)).then(|| unsafe { v.Anonymous.doubleValue })
    }

    /// Every instance of a wildcard counter, as (instance name, value).
    pub fn array(&self, counter: Counter) -> Vec<(String, f64)> {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: the first call only asks how big the buffer must be.
        let st = unsafe { PdhGetFormattedCounterArrayW(counter.0, PDH_FMT_DOUBLE, &mut size, &mut count, None) };
        if st != PDH_MORE_DATA || size == 0 {
            return Vec::new();
        }
        let mut buf = vec![0u64; (size as usize).div_ceil(8)]; // 8-byte aligned
        let items = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: `buf` is at least `size` bytes, aligned for the item struct.
        let st = unsafe { PdhGetFormattedCounterArrayW(counter.0, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) };
        if st != 0 {
            return Vec::new();
        }
        (0..count as usize)
            .filter_map(|i| {
                // SAFETY: PDH filled `count` items inside `buf`; the names point into `buf` too.
                let item = unsafe { &*items.add(i) };
                if !usable(item.FmtValue.CStatus) {
                    return None;
                }
                let name = unsafe { item.szName.to_string().ok()? };
                Some((name, unsafe { item.FmtValue.Anonymous.doubleValue }))
            })
            .collect()
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: closed once, here.
        unsafe { PdhCloseQuery(self.handle) };
    }
}

/// Task Manager's CPU figure: `% Processor Utility` counts frequency boost, which a plain
/// idle-time ratio does not.
pub struct CpuUtility {
    query: Query,
    counter: Counter,
}

impl CpuUtility {
    pub fn open() -> Result<Self, String> {
        let query = Query::open()?;
        let counter = query.add("\\Processor Information(_Total)\\% Processor Utility")?;
        query.collect()?;
        Ok(Self { query, counter })
    }

    pub fn load(&mut self) -> Option<f64> {
        self.query.collect().ok()?;
        self.query.value(self.counter).map(|v| round1(v.clamp(0.0, 100.0)))
    }
}
```

- [ ] **Step 4: `disk.rs` and `net.rs`**

```rust
//! The system drive's space.

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::PCWSTR;

/// (used bytes, total bytes) of the system drive.
pub fn usage() -> Option<(u64, u64)> {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let root: Vec<u16> = format!("{drive}\\").encode_utf16().chain(Some(0)).collect();
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: a NUL-terminated root path and two valid out-pointers.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), None, Some(&mut total), Some(&mut free)) }.ok()?;
    Some((total.saturating_sub(free), total))
}
```

```rust
//! Network byte counters of the real interfaces (`GetIfTable2`).

use windows::Win32::NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_TABLE2};

use crate::stats::counts_for_traffic;

/// (bytes sent, bytes received) summed over hardware interfaces that are up.
pub fn counters() -> Option<(u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: a valid out-pointer; the table is freed below with FreeMibTable.
    if unsafe { GetIfTable2(&mut table) }.is_err() || table.is_null() {
        return None;
    }
    // SAFETY: GetIfTable2 returned `NumEntries` rows right after the header.
    let (sent, received, any) = unsafe {
        let t = &*table;
        let rows = std::slice::from_raw_parts(t.Table.as_ptr(), t.NumEntries as usize);
        rows.iter()
            .filter(|r| {
                // bit 0 of the flags byte is HardwareInterface; OperStatus 1 is "up"
                let hardware = r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
                counts_for_traffic(r.Type, r.OperStatus.0 == 1, hardware)
            })
            .fold((0u64, 0u64, false), |(s, r, _), row| (s + row.OutOctets, r + row.InOctets, true))
    };
    // SAFETY: the table from GetIfTable2, freed once.
    unsafe { FreeMibTable(table.cast()) };
    any.then_some((sent, received))
}
```

- [ ] **Step 5: `windows/mod.rs`** (top part; keep `ticks` and `times()` from M0)

```rust
//! Stats through the Windows API.

pub mod disk;
pub mod net;
pub mod pdh;

use std::time::Instant;

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::{Cpu, Disk, Net, Stats, StatsProvider, cpu_load, net_rates, ram_mb, shape_disk};

fn ticks(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

pub struct WindowsStats {
    prev_times: Option<(u64, u64, u64)>,
    cpu_utility: Option<pdh::CpuUtility>,
    last_net: Option<((u64, u64), Instant)>,
}

impl Default for WindowsStats {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsStats {
    pub fn new() -> Self {
        let cpu_utility = match pdh::CpuUtility::open() {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::debug!("PDH CPU utility unavailable ({e}); using GetSystemTimes");
                None
            }
        };
        // Primed here, so the first reading already has a rate (Python does the same).
        let last_net = net::counters().map(|c| (c, Instant::now()));
        Self { prev_times: None, cpu_utility, last_net }
    }

    fn times() -> Option<(u64, u64, u64)> {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: three valid out-pointers to FILETIMEs on our stack.
        unsafe { GetSystemTimes(Some(&mut idle as *mut _), Some(&mut kernel as *mut _), Some(&mut user as *mut _)) }
            .ok()?;
        Some((ticks(idle), ticks(kernel), ticks(user)))
    }
}

impl StatsProvider for WindowsStats {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu", "stats.ram", "stats.disk", "stats.net"]
    }

    fn read(&mut self) -> Stats {
        let now = Self::times();
        let by_times = match (self.prev_times, now) {
            (Some(p), Some(n)) => cpu_load(p, n),
            _ => None,
        };
        self.prev_times = now;
        // Unknown, not 0, when neither source has two samples yet.
        let load = self.cpu_utility.as_mut().and_then(pdh::CpuUtility::load).or(by_times);

        let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: `mem` is a valid MEMORYSTATUSEX with dwLength set, as the API requires.
        let ram = unsafe { GlobalMemoryStatusEx(&mut mem) }
            .ok()
            .map(|_| ram_mb(mem.ullTotalPhys, mem.ullAvailPhys))
            .unwrap_or_default();

        let disk = disk::usage().map(|(used, total)| shape_disk(used, total)).unwrap_or(Disk::default());

        let at = Instant::now();
        let current = net::counters();
        let net = match (self.last_net, current) {
            (Some((prev, t)), Some(c)) => {
                net_rates(prev, c, at.duration_since(t).as_secs_f64()).unwrap_or_default()
            }
            _ => Net::default(),
        };
        self.last_net = current.map(|c| (c, at));

        Stats {
            cpu: Some(Cpu { load, temp: None }), // no reliable user-mode CPU temperature (spec)
            ram: Some(ram),
            disk: Some(disk),
            net: Some(net),
            gpu: None,
        }
    }
}
```

Add `tracing = "0.1.44"` to `bureau-providers/Cargo.toml` `[dependencies]` if not there.

- [ ] **Step 6: Compile for both targets, run on Windows**

```bash
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo test --workspace
scripts/win-test.sh bureau-providers
```

Then on Windows: `companion-rs\target\win\tests\<the bureau_providers-*.exe> --test-threads=1`
Expected: `reads_this_computer` and `pdh_cpu_utility_gives_a_load` pass. If the compiler rejects a PDH/IpHelper field name (the `_bitfield` of `InterfaceAndOperStatusFlags`, the `PDH_FMT_*` types), adapt per the ground rules; if `_bitfield` does not exist in this `windows` version, read the hardware flag from `r.InterfaceAndOperStatusFlags` by its named accessor (`HardwareInterface()`), same meaning.

- [ ] **Step 7: Commit**

```bash
git add companion-rs/crates/bureau-providers
git commit -m "bureau-providers: Windows CPU through PDH, disk space and network counters of real interfaces"
```

---

### Task 8: Windows GPU (load and VRAM from PDH + DXGI, temperature from D3DKMT)

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/gpu_counters.rs` (pure), `.../src/windows/gpu.rs`
- Modify: `companion-rs/crates/bureau-providers/src/lib.rs`, `.../src/windows/mod.rs` (`pub mod gpu;`)

- [ ] **Step 1: Pure tests first** (`gpu_counters.rs`, bottom)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, v: f64) -> (String, f64) {
        (name.to_string(), v)
    }

    #[test]
    fn engine_instances_are_split_into_adapter_and_engine() {
        assert_eq!(
            parse_engine_instance("pid_1234_luid_0x00000000_0x0000d3f5_phys_0_eng_0_engtype_3D"),
            Some(("0x00000000_0x0000D3F5".to_string(), "phys_0_eng_0_engtype_3D".to_string()))
        );
        assert_eq!(parse_engine_instance("garbage"), None);
        assert_eq!(parse_engine_instance("pid_1_luid_0x0_0x1"), None, "no engine part");
    }

    #[test]
    fn adapter_instances_give_their_luid() {
        assert_eq!(parse_adapter_instance("luid_0x00000000_0x0000D3F5_phys_0"), Some("0x00000000_0x0000D3F5".into()));
        assert_eq!(parse_adapter_instance("phys_0"), None);
    }

    #[test]
    fn luid_keys_match_the_counter_spelling() {
        assert_eq!(luid_key(0, 0xD3F5), "0x00000000_0x0000D3F5");
        assert_eq!(luid_key(-1, 1), "0xFFFFFFFF_0x00000001");
    }

    #[test]
    fn an_adapters_load_is_its_busiest_engine_summed_over_processes() {
        let items = vec![
            item("pid_100_luid_0x00000000_0x0000D3F5_phys_0_eng_0_engtype_3D", 30.0),
            item("pid_200_luid_0x00000000_0x0000D3F5_phys_0_eng_0_engtype_3D", 45.54),
            item("pid_100_luid_0x00000000_0x0000D3F5_phys_0_eng_3_engtype_Copy", 10.0),
            item("pid_100_luid_0x00000000_0x0000A001_phys_0_eng_0_engtype_3D", 2.0),
        ];
        let loads = adapter_loads(&items);
        assert_eq!(loads["0x00000000_0x0000D3F5"], 75.5);
        assert_eq!(loads["0x00000000_0x0000A001"], 2.0);
    }

    #[test]
    fn a_load_over_100_is_clamped() {
        let items = vec![
            item("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 80.0),
            item("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 70.0),
        ];
        assert_eq!(adapter_loads(&items)["0x0_0x1"], 100.0);
    }
}
```

- [ ] **Step 2: Run to see them fail**, `cargo test -p bureau-providers gpu_counters` → compile error.

- [ ] **Step 3: `gpu_counters.rs`**

```rust
//! Reading the GPU Engine / GPU Adapter Memory performance counters: pure string and number
//! work, so it is tested on Linux. Instance names look like
//! `pid_1234_luid_0x00000000_0x0000D3F5_phys_0_eng_0_engtype_3D`.

use std::collections::HashMap;

use crate::stats::round1;

fn hex(token: &str) -> Option<String> {
    let digits = token.strip_prefix("0x").or_else(|| token.strip_prefix("0X"))?;
    (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("0x{}", digits.to_uppercase()))
}

/// The adapter's id the way `luid_key` spells it.
pub fn luid_key(high: i32, low: u32) -> String {
    format!("0x{:08X}_0x{:08X}", high as u32, low)
}

fn luid_at(tokens: &[&str]) -> Option<(String, usize)> {
    let i = tokens.iter().position(|t| *t == "luid")?;
    let (high, low) = (hex(tokens.get(i + 1)?)?, hex(tokens.get(i + 2)?)?);
    Some((format!("{high}_{low}"), i + 3))
}

/// (adapter, engine) of a `GPU Engine` instance.
pub fn parse_engine_instance(name: &str) -> Option<(String, String)> {
    let tokens: Vec<&str> = name.split('_').collect();
    let (luid, rest) = luid_at(&tokens)?;
    let engine = tokens.get(rest..)?.join("_");
    (!engine.is_empty()).then_some((luid, engine))
}

/// The adapter of a `GPU Adapter Memory` instance (`luid_0x..._0x..._phys_0`).
pub fn parse_adapter_instance(name: &str) -> Option<String> {
    let tokens: Vec<&str> = name.split('_').collect();
    luid_at(&tokens).map(|(luid, _)| luid)
}

/// Per adapter: its busiest engine, with the processes' use of that engine summed (what Task
/// Manager shows as the GPU's load), clamped to 0-100.
pub fn adapter_loads(items: &[(String, f64)]) -> HashMap<String, f64> {
    let mut per_engine: HashMap<(String, String), f64> = HashMap::new();
    for (name, value) in items {
        if let Some(key) = parse_engine_instance(name) {
            *per_engine.entry(key).or_default() += value;
        }
    }
    let mut loads: HashMap<String, f64> = HashMap::new();
    for ((luid, _), sum) in per_engine {
        let slot = loads.entry(luid).or_default();
        *slot = slot.max(sum);
    }
    loads.values_mut().for_each(|v| *v = round1(v.clamp(0.0, 100.0)));
    loads
}
```

Add `pub mod gpu_counters;` to `lib.rs`.

- [ ] **Step 4: Run the pure tests**: `cargo test -p bureau-providers gpu_counters` → 5 passed.

- [ ] **Step 5: The Windows reader** (`windows/gpu.rs`). First its test (bottom of the file):

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_perf_data_struct_has_the_headers_size() {
        assert_eq!(std::mem::size_of::<AdapterPerfData>(), 64, "check d3dkmthk.h D3DKMT_ADAPTER_PERFDATA");
    }

    /// Windows only. A PC without a usable GPU has no reader: that is fine, the tile is hidden.
    #[test]
    fn reads_the_gpu_or_says_there_is_none() {
        let Some(mut gpu) = WindowsGpu::new() else { return };
        let _ = gpu.read();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let g = gpu.read().gpu.unwrap();
        assert!((0.0..=100.0).contains(&g.load.unwrap_or(0.0)));
        assert!(g.vram_total_mb.unwrap_or(1) > 0);
    }
}
```

The module:

```rust
//! GPU load and memory from the performance counters, adapter size from DXGI, temperature from
//! the graphics kernel's perf data (D3DKMT), which only some drivers fill in.

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{PCSTR, s, w};

use super::pdh::{Counter, Query};
use crate::gpu_counters::{adapter_loads, luid_key, parse_adapter_instance};
use crate::stats::{Gpu, Stats, StatsProvider, plausible_temp};

const MB: u64 = 1024 * 1024;

pub struct WindowsGpu {
    query: Query,
    engines: Counter,
    memory: Counter,
    luid: LUID,
    key: String,
    dedicated_mb: u64,
    temperature: bool,
}

/// The adapter with the most dedicated memory (the discrete card, when there is one).
fn primary_adapter() -> Option<(LUID, u64)> {
    // SAFETY: plain DXGI enumeration; the COM objects are released when dropped.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut best: Option<(LUID, u64)> = None;
    let mut i = 0;
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
        i += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let memory = desc.DedicatedVideoMemory as u64;
        if best.is_none_or(|(_, m)| memory > m) {
            best = Some((desc.AdapterLuid, memory));
        }
    }
    best
}

impl WindowsGpu {
    /// None when this computer has no GPU the counters know: the capability is then not advertised.
    pub fn new() -> Option<Self> {
        let (luid, dedicated) = primary_adapter()?;
        let query = Query::open().ok()?;
        let engines = query.add("\\GPU Engine(*)\\Utilization Percentage").ok()?;
        let memory = query.add("\\GPU Adapter Memory(*)\\Dedicated Usage").ok()?;
        query.collect().ok()?;
        Some(Self {
            query,
            engines,
            memory,
            key: luid_key(luid.HighPart, luid.LowPart),
            luid,
            dedicated_mb: dedicated / MB,
            temperature: true,
        })
    }
}

impl StatsProvider for WindowsGpu {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.gpu"]
    }

    fn read(&mut self) -> Stats {
        let mut gpu = Gpu { vram_total_mb: (self.dedicated_mb > 0).then_some(self.dedicated_mb), ..Gpu::default() };
        if self.query.collect().is_ok() {
            gpu.load = adapter_loads(&self.query.array(self.engines)).get(&self.key).copied();
            gpu.vram_used_mb = self
                .query
                .array(self.memory)
                .into_iter()
                .find(|(name, _)| parse_adapter_instance(name).as_deref() == Some(self.key.as_str()))
                .map(|(_, bytes)| bytes as u64 / MB);
        }
        if self.temperature {
            match d3dkmt::temperature_c(self.luid) {
                Some(t) => gpu.temp = plausible_temp(t),
                None => self.temperature = false, // this driver gives none: stop asking
            }
        }
        Stats { gpu: Some(gpu), ..Stats::default() }
    }
}

/// D3DKMTQueryAdapterInfo(KMTQAITYPE_ADAPTERPERFDATA). The structs are declared here as
/// d3dkmthk.h has them (the size is pinned by a test) and the functions are looked up in gdi32
/// at run time, so nothing needs an import library.
mod d3dkmt {
    use super::*;

    #[repr(C)]
    struct OpenAdapterFromLuid {
        luid: LUID,
        handle: u32,
    }
    #[repr(C)]
    struct QueryAdapterInfo {
        handle: u32,
        kind: u32,
        data: *mut core::ffi::c_void,
        size: u32,
    }
    #[repr(C)]
    struct CloseAdapter {
        handle: u32,
    }

    const KMTQAITYPE_ADAPTERPERFDATA: u32 = 62;

    type OpenFn = unsafe extern "system" fn(*mut OpenAdapterFromLuid) -> i32;
    type QueryFn = unsafe extern "system" fn(*mut QueryAdapterInfo) -> i32;
    type CloseFn = unsafe extern "system" fn(*mut CloseAdapter) -> i32;

    fn proc_address<T: Copy>(name: PCSTR) -> Option<T> {
        // SAFETY: gdi32 is loaded in every process that has a window station; the transmute
        // is from a function pointer to the function type that export has.
        unsafe {
            let module = GetModuleHandleW(w!("gdi32.dll")).ok()?;
            let p = GetProcAddress(module, name)?;
            Some(std::mem::transmute_copy::<_, T>(&p))
        }
    }

    pub fn temperature_c(luid: LUID) -> Option<f64> {
        let open: OpenFn = proc_address(s!("D3DKMTOpenAdapterFromLuid"))?;
        let query: QueryFn = proc_address(s!("D3DKMTQueryAdapterInfo"))?;
        let close: CloseFn = proc_address(s!("D3DKMTCloseAdapter"))?;
        let mut opened = OpenAdapterFromLuid { luid, handle: 0 };
        // SAFETY: valid structs of the documented layout; the adapter is closed below.
        if unsafe { open(&mut opened) } < 0 {
            return None;
        }
        let mut data = AdapterPerfData::default();
        let mut info = QueryAdapterInfo {
            handle: opened.handle,
            kind: KMTQAITYPE_ADAPTERPERFDATA,
            data: (&mut data as *mut AdapterPerfData).cast(),
            size: std::mem::size_of::<AdapterPerfData>() as u32,
        };
        let status = unsafe { query(&mut info) };
        let mut closing = CloseAdapter { handle: opened.handle };
        unsafe { close(&mut closing) };
        // The driver reports tenths of a degree; 0 means it doesn't know.
        (status >= 0 && data.temperature > 0).then(|| f64::from(data.temperature) / 10.0)
    }
}

#[repr(C)]
#[derive(Default)]
struct AdapterPerfData {
    physical_adapter_index: u32,
    memory_frequency: u64,
    max_memory_frequency: u64,
    max_memory_frequency_oc: u64,
    memory_bandwidth: u64,
    pcie_bandwidth: u64,
    fan_rpm: u32,
    power: u32,
    temperature: u32,
    power_state_override: u8,
}
```

(`AdapterPerfData` is declared at module level so the test can see it; `d3dkmt` refers to it through `super::*`.) Add `pub mod gpu;` to `windows/mod.rs`, and to `lib.rs`:

```rust
        let mut sources = vec![StatsSource { name: "windows", provider: Box::new(windows::WindowsStats::new()) }];
        if let Some(gpu) = windows::gpu::WindowsGpu::new() {
            sources.push(StatsSource { name: "gpu", provider: Box::new(gpu) });
        }
        sources
```

(replacing the single-element `vec![...]` in the `#[cfg(windows)]` branch of `system_stats_sources`).

- [ ] **Step 6: Build and run on Windows**

```bash
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
scripts/win-test.sh bureau-providers
```

On Windows run the test exe: `the_perf_data_struct_has_the_headers_size` and `reads_the_gpu_or_says_there_is_none` pass. Then see the real numbers: build the CLI (`scripts/win-build.sh`) after Task 13's doctor; for now note that `bureau-providers` tests print nothing. If the size test fails, the struct in `d3dkmthk.h` differs from the layout above: fix the struct from the SDK header (`C:\Program Files (x86)\Windows Kits\10\Include\<version>\km\d3dkmthk.h`, search `D3DKMT_ADAPTER_PERFDATA`); the temperature is hidden until it matches, nothing else depends on it.

- [ ] **Step 7: Commit**

```bash
git add companion-rs/crates/bureau-providers
git commit -m "bureau-providers: Windows GPU load and VRAM (PDH, DXGI), temperature from D3DKMT when the driver has it"
```

---

### Task 9: Album art in Rust: RGB565 frame, accent colour, Pillow-exact resample

Port of art.py. The decode uses the `image` crate; the resize is Pillow's own algorithm (`ImagingResample`: per-axis convolution, bicubic with a = -0.5, fixed-point 22-bit coefficients, horizontal then vertical, 8-bit between passes) so that, given the same decoded pixels, the frame is identical to Python's. The accent colour is `pick_accent` ported line by line (`colorsys`, Python's banker's `round`).

**Files:**
- Create: `companion-rs/crates/bureau-core/src/art.rs`, `companion-rs/crates/bureau-core/tests/art_golden.rs`
- Modify: `companion-rs/crates/bureau-core/{Cargo.toml,src/lib.rs}`, `companion-rs/tools/golden/record.py`
- Create (by the recorder): `companion-rs/tests/golden/art/**`, `pack.json`, `accent_pixels.json`

- [ ] **Step 1: Dependency**

```bash
cd companion-rs
cargo add -p bureau-core image --no-default-features --features jpeg,png,gif,bmp,tiff,webp
```

(`png` also gives the encoder the cover tests use.)

- [ ] **Step 2: Add the art group to the recorder** (`tools/golden/record.py`; add before `GROUPS`, and register `"art": record_art`)

```python
def record_art() -> None:
    import hashlib
    import io
    import random

    from PIL import Image, ImageDraw
    from bureau import art

    covers = OUT / "art" / "covers"
    covers.mkdir(parents=True, exist_ok=True)

    def gradient(w, h, c0, c1):
        img = Image.new("RGB", (w, h))
        px = img.load()
        for x in range(w):
            t = x / (w - 1)
            col = tuple(round(c0[i] + (c1[i] - c0[i]) * t) for i in range(3))
            for y in range(h):
                px[x, y] = col
        return img

    red = gradient(640, 640, (200, 20, 30), (90, 10, 20))
    ImageDraw.Draw(red).ellipse((200, 200, 440, 440), fill=(20, 40, 200))
    red.save(covers / "red.png")
    gradient(500, 300, (10, 20, 120), (5, 10, 60)).save(covers / "deepblue.png")      # not square: cropped
    gradient(400, 400, (40, 40, 40), (200, 200, 200)).save(covers / "grey.png")       # no accent
    alpha = Image.new("RGBA", (300, 300), (30, 180, 80, 255))
    ImageDraw.Draw(alpha).ellipse((0, 0, 150, 150), fill=(0, 0, 0, 0))
    alpha.save(covers / "alpha.png")                                                    # alpha is dropped
    tiny = Image.new("RGB", (40, 40))
    d = ImageDraw.Draw(tiny)
    for i in range(0, 40, 4):
        d.rectangle((i, 0, i + 1, 39), fill=(250, 200 - i * 4, 20 + i * 5))
    tiny.save(covers / "tiny.png")                                                      # upscaled
    bars = Image.new("RGB", (640, 640))
    d = ImageDraw.Draw(bars)
    for i, col in enumerate([(220, 40, 40), (240, 180, 30), (40, 190, 90), (40, 120, 220), (150, 60, 200)]):
        d.rectangle((i * 128, 0, i * 128 + 127, 639), fill=col)
    bars.save(covers / "bars.jpg", quality=90)                                          # JPEG: tolerance

    expected = []
    for path in sorted(covers.iterdir()):
        data = path.read_bytes()
        entry = {"file": path.name, "sha256": {}, "accent": art.accent(data)}
        for size in (64, 200, 352):
            frame, accent = art.process(data, size)
            assert accent == entry["accent"] or size != 352, (path.name, size)
            entry["sha256"][str(size)] = hashlib.sha256(frame).hexdigest()
            if (path.suffix == ".png" and size == 64) or (path.suffix == ".jpg" and size == 352):
                (OUT / "art" / f"{path.name}.{size}.bin").write_bytes(frame)
                entry["frame"] = f"{path.name}.{size}.bin"
        expected.append(entry)
    write("art/expected.json", expected)

    rng = random.Random(7)
    pack = []
    for n in (1, 2, 3, 4):
        rgb = bytes(rng.randrange(256) for _ in range(n * n * 3))
        pack.append({"size": n, "rgb": rgb.hex(), "frame": art._rgb565(Image.frombytes("RGB", (n, n), rgb), n).hex()})
    extremes = bytes([0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 255, 0])
    pack.append({"size": 2, "rgb": extremes.hex(), "frame": art._rgb565(Image.frombytes("RGB", (2, 2), extremes), 2).hex()})
    write("pack.json", pack)

    def px(*colours, noise=0):
        out = [c for c, n in colours for _ in range(n)]
        out += [(rng.randrange(256), rng.randrange(256), rng.randrange(256)) for _ in range(noise)]
        return out

    sets = {
        "empty": [],
        "vivid_red_on_grey": px(((220, 30, 40), 150), ((128, 128, 128), 250)),
        "deep_blue_needs_lightening": px(((10, 20, 160), 300), ((20, 20, 20), 100)),
        "all_grey": px(((128, 128, 128), 400)),
        "specks_under_3_percent": px(((250, 20, 20), 8), ((128, 128, 128), 392)),
        "two_hues_green_wins": px(((30, 200, 60), 200), ((220, 30, 40), 120), ((90, 90, 90), 80)),
        "noise": px(noise=400),
        "pale": px(((250, 235, 235), 400)),
    }
    write("accent_pixels.json", [
        {"name": k, "pixels": b"".join(bytes(p) for p in v).hex(),
         "accent": (art.hex_colour(art.pick_accent(v)) if art.pick_accent(v) else None)}
        for k, v in sets.items()
    ])
```

Run (from `companion/`): `uv run --extra art python ../companion-rs/tools/golden/record.py art`
Expected: `wrote art/expected.json`, `wrote pack.json`, `wrote accent_pixels.json`; `tests/golden/art/covers/` has six images; `.64.bin` files for the PNGs and one `bars.jpg.352.bin` (248 KB).

- [ ] **Step 3: The golden test** (`bureau-core/tests/art_golden.rs`)

```rust
//! **golden**: the Rust album-art code against what Pillow and art.py produced (recorded once).

use bureau_core::art::{self, process};
use bureau_core::testing::golden_dir;
use serde_json::Value;

fn json(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(golden_dir().join(name)).unwrap()).unwrap()
}
fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}
fn sha(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn rgb565_packing_is_byte_exact() {
    for case in json("pack.json").as_array().unwrap() {
        let n = case["size"].as_u64().unwrap() as u16;
        let got = art::rgb565(n, n, &unhex(case["rgb"].as_str().unwrap()));
        assert_eq!(got, unhex(case["frame"].as_str().unwrap()), "size {n}");
    }
}

#[test]
fn the_accent_colour_is_exact_for_the_same_pixels() {
    for case in json("accent_pixels.json").as_array().unwrap() {
        let raw = unhex(case["pixels"].as_str().unwrap());
        let pixels: Vec<[u8; 3]> = raw.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
        let got = art::pick_accent(&pixels).map(art::hex_colour);
        assert_eq!(got.as_deref(), case["accent"].as_str(), "{}", case["name"]);
    }
}

#[test]
fn png_covers_match_pillow_byte_for_byte() {
    let mut checked = 0;
    for e in json("art/expected.json").as_array().unwrap() {
        let file = e["file"].as_str().unwrap();
        if !file.ends_with(".png") {
            continue;
        }
        let image = std::fs::read(golden_dir().join("art/covers").join(file)).unwrap();
        for size in [64u16, 200, 352] {
            let got = process(&image, size, true);
            let frame = got.frame.expect("a frame");
            assert_eq!(sha(&frame), e["sha256"][size.to_string()].as_str().unwrap(), "{file} at {size}");
        }
        assert_eq!(process(&image, 352, false).accent.as_deref(), e["accent"].as_str(), "{file}");
        checked += 1;
    }
    assert!(checked >= 5, "{checked}");
}

/// RGB565 pixels as (r5, g6, b5).
fn channels(frame: &[u8]) -> Vec<[i32; 3]> {
    frame[8..]
        .chunks_exact(2)
        .map(|p| {
            let v = i32::from(u16::from_le_bytes([p[0], p[1]]));
            [v >> 11, (v >> 5) & 0x3F, v & 0x1F]
        })
        .collect()
}

#[test]
fn a_jpeg_cover_is_close_to_pillows() {
    let e = json("art/expected.json")
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["file"] == "bars.jpg")
        .cloned()
        .unwrap();
    let image = std::fs::read(golden_dir().join("art/covers/bars.jpg")).unwrap();
    let want = std::fs::read(golden_dir().join("art").join(e["frame"].as_str().unwrap())).unwrap();
    let got = process(&image, 352, true);
    let (a, b) = (channels(got.frame.as_ref().unwrap()), channels(&want));
    assert_eq!(a.len(), b.len());
    let diffs: Vec<i32> = a.iter().zip(&b).flat_map(|(x, y)| (0..3).map(move |i| (x[i] - y[i]).abs())).collect();
    let mean = diffs.iter().sum::<i32>() as f64 / diffs.len() as f64;
    assert!(mean <= 0.75 && *diffs.iter().max().unwrap() <= 3, "mean {mean}, max {:?}", diffs.iter().max());
    // The decoders differ by a level or two, so the colour is only close, not identical.
    let close = |x: &str, y: &str| {
        let p = |s: &str| (1..7).step_by(2).map(|i| i32::from_str_radix(&s[i..i + 2], 16).unwrap()).collect::<Vec<_>>();
        p(x).iter().zip(p(y)).all(|(a, b)| (a - b).abs() <= 12)
    };
    match (got.accent.as_deref(), e["accent"].as_str()) {
        (None, None) => {}
        (Some(x), Some(y)) => assert!(close(x, y), "{x} vs {y}"),
        other => panic!("accent differs: {other:?}"),
    }
}

#[test]
fn what_is_not_a_cover_gives_nothing() {
    for junk in [&b""[..], b"not an image", &[0u8; 64]] {
        let p = process(junk, 200, true);
        assert!(p.frame.is_none() && p.accent.is_none());
    }
}
```

- [ ] **Step 4: Unit tests inside `art.rs`** (bottom)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_follows_what_the_board_takes() {
        assert_eq!(size_for(None), 200);
        assert_eq!(size_for(Some(240)), 200);
        assert_eq!(size_for(Some(352)), 352);
        assert_eq!(size_for(Some(1000)), 352);
        assert_eq!(size_for(Some(100)), 200, "never below the old size");
    }

    #[test]
    fn frames_have_the_documented_header() {
        let f = frame(2, 3, &[9; 12]);
        assert_eq!(&f[..8], &[b'B', b'A', 1, 1, 2, 0, 3, 0]);
        assert_eq!(f.len(), 8 + 12);
        assert_eq!(clear_frame(), vec![b'B', b'A', 1, 1, 0, 0, 0, 0]);
    }

    #[test]
    fn primaries_pack_little_endian_rgb565() {
        let f = rgb565(2, 2, &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(&f[8..], &[0x00, 0xF8, 0xE0, 0x07, 0x1F, 0x00, 0xFF, 0xFF]);
    }

    #[test]
    fn resampling_to_the_same_size_changes_nothing() {
        let src: Vec<u8> = (0..4 * 4 * 3).map(|i| (i * 5 % 256) as u8).collect();
        assert_eq!(resample(&src, 4, 4, [0.0, 0.0, 4.0, 4.0], 4, 4, true), src);
    }

    #[test]
    fn a_flat_colour_stays_flat_whatever_the_scale() {
        let src = vec![77u8; 10 * 6 * 3];
        let out = resample(&src, 10, 6, fit_box(10, 6), 5, 5, true);
        assert!(out.iter().all(|&v| v == 77));
    }

    #[test]
    fn the_crop_is_centred_and_square() {
        assert_eq!(fit_box(500, 300), [100.0, 0.0, 400.0, 300.0]);
        assert_eq!(fit_box(300, 500), [0.0, 100.0, 300.0, 400.0]);
        assert_eq!(fit_box(10, 10), [0.0, 0.0, 10.0, 10.0]);
    }

    #[test]
    fn grey_and_empty_have_no_accent_and_red_has() {
        assert_eq!(pick_accent(&[]), None);
        assert_eq!(pick_accent(&[[128, 128, 128]; 100]), None);
        let a = pick_accent(&[[220, 30, 40]; 100]).expect("a vivid colour");
        assert!(contrast(a, ACCENT_BACKGROUND) >= ACCENT_MIN_CONTRAST);
        assert_eq!(hex_colour([0x1E, 0xBF, 0x57]), "#1EBF57");
    }
}
```

- [ ] **Step 5: Run to see failures**: `cargo test -p bureau-core art` → compile error (`art` missing).

- [ ] **Step 6: Write `art.rs`** (above the tests; add `pub mod art;` to `lib.rs`)

```rust
//! Album art for the board, sent as a binary WebSocket frame, and its accent colour (art.py).
//!
//! The board is too slow to decode a JPEG comfortably, so the companion crops the cover square,
//! shrinks it and sends raw RGB565 (PROTOCOL.md "Binary frames"). The decode is the `image`
//! crate's; the shrinking is Pillow's algorithm, so the frame matches Python's.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

pub const ART_SIZE: u16 = 200; // for boards that don't say how big they take
pub const ART_SIZE_LARGE: u16 = 352; // the Music page's artwork size
pub const MAX_PIXELS: u64 = 25_000_000;
pub const MAX_COVER_BYTES: usize = 16 << 20;

const ACCENT_SAMPLE: usize = 48;
const ACCENT_MIN_SAT: f64 = 0.35;
const ACCENT_MIN_VAL: f64 = 0.20;
const ACCENT_MIN_SHARE: f64 = 0.03;
const ACCENT_HUE_BINS: usize = 24;
const ACCENT_BACKGROUND: [u8; 3] = [0x12, 0x12, 0x12];
const ACCENT_MIN_CONTRAST: f64 = 3.0;
const ACCENT_FINAL_MIN_SAT: f64 = 0.30;

/// The cover size to send to a board whose `welcome` said `art_max` (None: it didn't).
pub fn size_for(art_max: Option<u32>) -> u16 {
    match art_max {
        Some(n) if n >= u32::from(ART_SIZE_LARGE) => ART_SIZE_LARGE,
        _ => ART_SIZE,
    }
}

/// Header (`BA`, kind 1, format 1, width, height: little-endian) then the pixels.
pub fn frame(width: u16, height: u16, pixels: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(8 + pixels.len());
    f.extend_from_slice(b"BA");
    f.extend_from_slice(&[1, 1]);
    f.extend_from_slice(&width.to_le_bytes());
    f.extend_from_slice(&height.to_le_bytes());
    f.extend_from_slice(pixels);
    f
}

/// Tells the board there is no cover for this track.
pub fn clear_frame() -> Vec<u8> {
    frame(0, 0, &[])
}

/// RGB bytes to a frame of little-endian RGB565 (high byte RRRRRGGG, low byte GGGBBBBB).
pub fn rgb565(width: u16, height: u16, rgb: &[u8]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(rgb.len() / 3 * 2);
    for px in rgb.chunks_exact(3) {
        let (r, g, b) = (px[0], px[1], px[2]);
        pixels.push(((g << 3) & 0xE0) | (b >> 3));
        pixels.push((r & 0xF8) | (g >> 5));
    }
    frame(width, height, &pixels)
}

// ---- Pillow's resampling (libImaging/Resample.c) ------------------------------------------

const PRECISION_BITS: u32 = 22;

fn bicubic(x: f64) -> f64 {
    let a = -0.5;
    let x = x.abs();
    if x < 1.0 {
        ((a + 2.0) * x - (a + 3.0)) * x * x + 1.0
    } else if x < 2.0 {
        (((x - 5.0) * x + 8.0) * x - 4.0) * a
    } else {
        0.0
    }
}

fn boxcar(x: f64) -> f64 {
    if x > -0.5 && x <= 0.5 { 1.0 } else { 0.0 }
}

struct Coeffs {
    first: Vec<usize>,
    k: Vec<Vec<i64>>,
}

fn coeffs(in_size: usize, in0: f64, in1: f64, out: usize, support: f64, filter: fn(f64) -> f64) -> Coeffs {
    let scale = (in1 - in0) / out as f64;
    let filterscale = scale.max(1.0);
    let support = support * filterscale;
    let ss = 1.0 / filterscale;
    let (mut first, mut k) = (Vec::with_capacity(out), Vec::with_capacity(out));
    for xx in 0..out {
        let center = in0 + (xx as f64 + 0.5) * scale;
        let xmin = ((center - support + 0.5) as i64).max(0);
        let xmax = ((center + support + 0.5) as i64).min(in_size as i64) - xmin;
        let mut w: Vec<f64> =
            (0..xmax.max(0)).map(|x| filter((x as f64 + xmin as f64 - center + 0.5) * ss)).collect();
        let total: f64 = w.iter().sum();
        if total != 0.0 {
            w.iter_mut().for_each(|v| *v /= total);
        }
        let one = f64::from(1u32 << PRECISION_BITS);
        k.push(w.iter().map(|v| if *v < 0.0 { (-0.5 + v * one) as i64 } else { (0.5 + v * one) as i64 }).collect());
        first.push(xmin as usize);
    }
    Coeffs { first, k }
}

fn clip8(v: i64) -> u8 {
    v.clamp(0, 255) as u8
}

fn pass_horizontal(src: &[u8], w: usize, h: usize, c: &Coeffs, out_w: usize) -> Vec<u8> {
    let mut out = vec![0u8; out_w * h * 3];
    for y in 0..h {
        for x in 0..out_w {
            for ch in 0..3 {
                let mut sum = 1i64 << (PRECISION_BITS - 1);
                for (i, kv) in c.k[x].iter().enumerate() {
                    sum += i64::from(src[(y * w + c.first[x] + i) * 3 + ch]) * kv;
                }
                out[(y * out_w + x) * 3 + ch] = clip8(sum >> PRECISION_BITS);
            }
        }
    }
    out
}

fn pass_vertical(src: &[u8], w: usize, c: &Coeffs, out_h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * out_h * 3];
    for y in 0..out_h {
        for x in 0..w {
            for ch in 0..3 {
                let mut sum = 1i64 << (PRECISION_BITS - 1);
                for (i, kv) in c.k[y].iter().enumerate() {
                    sum += i64::from(src[((c.first[y] + i) * w + x) * 3 + ch]) * kv;
                }
                out[(y * w + x) * 3 + ch] = clip8(sum >> PRECISION_BITS);
            }
        }
    }
    out
}

/// `Image.resize((out_w, out_h), BICUBIC or BOX, box=[x0, y0, x1, y1])` on interleaved RGB.
pub fn resample(src: &[u8], w: usize, h: usize, region: [f64; 4], out_w: usize, out_h: usize, bicubic_filter: bool) -> Vec<u8> {
    let (support, filter): (f64, fn(f64) -> f64) = if bicubic_filter { (2.0, bicubic) } else { (0.5, boxcar) };
    let horizontal = coeffs(w, region[0], region[2], out_w, support, filter);
    let vertical = coeffs(h, region[1], region[3], out_h, support, filter);
    let temp = pass_horizontal(src, w, h, &horizontal, out_w);
    pass_vertical(&temp, out_w, &vertical, out_h)
}

/// The area `ImageOps.fit` crops to make a centred square.
pub fn fit_box(w: usize, h: usize) -> [f64; 4] {
    let (wf, hf) = (w as f64, h as f64);
    let (cw, ch) = if wf >= hf { (hf, hf) } else { (wf, wf) };
    let (left, top) = ((wf - cw) * 0.5, (hf - ch) * 0.5);
    [left, top, left + cw, top + ch]
}

// ---- accent colour (colorsys, ported) ------------------------------------------------------

fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let maxc = r.max(g).max(b);
    let minc = r.min(g).min(b);
    let range = maxc - minc;
    if minc == maxc {
        return (0.0, 0.0, maxc);
    }
    let s = range / maxc;
    let (rc, gc, bc) = ((maxc - r) / range, (maxc - g) / range, (maxc - b) / range);
    let h = if r == maxc {
        bc - gc
    } else if g == maxc {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    ((h / 6.0).rem_euclid(1.0), s, maxc)
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    if s == 0.0 {
        return (v, v, v);
    }
    let i = (h * 6.0) as i64;
    let f = h * 6.0 - i as f64;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

fn luminance(rgb: [u8; 3]) -> f64 {
    let lin = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn py_round(x: f64) -> u8 {
    x.round_ties_even().clamp(0.0, 255.0) as u8
}

/// The most prominent vivid hue in `pixels`, made bright enough for a dark UI; None if none.
pub fn pick_accent(pixels: &[[u8; 3]]) -> Option<[u8; 3]> {
    if pixels.is_empty() {
        return None;
    }
    let mut weight = [0.0f64; ACCENT_HUE_BINS];
    let mut sums = [[0.0f64; 3]; ACCENT_HUE_BINS];
    let mut counts = [0usize; ACCENT_HUE_BINS];
    for &[r, g, b] in pixels {
        let (h, s, v) = rgb_to_hsv(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
        if s < ACCENT_MIN_SAT || v < ACCENT_MIN_VAL {
            continue;
        }
        let i = (h * ACCENT_HUE_BINS as f64) as usize % ACCENT_HUE_BINS;
        let w = s * v; // vivid, bright pixels count for more than muddy ones
        weight[i] += w;
        counts[i] += 1;
        sums[i][0] += f64::from(r) * w;
        sums[i][1] += f64::from(g) * w;
        sums[i][2] += f64::from(b) * w;
    }
    let mut best = 0;
    for i in 1..ACCENT_HUE_BINS {
        if weight[i] > weight[best] {
            best = i;
        }
    }
    if (counts[best] as f64) < ACCENT_MIN_SHARE * pixels.len() as f64 {
        return None;
    }
    let w = weight[best];
    let (h, s, v) = rgb_to_hsv(sums[best][0] / w / 255.0, sums[best][1] / w / 255.0, sums[best][2] / w / 255.0);
    // Bright and saturated enough to work as an accent: lift the value first, then mix in
    // white a step at a time while it is still too dark (deep blues are).
    let (s, v) = (s.max(0.45), v.max(0.75));
    let (r, g, b) = hsv_to_rgb(h, s, v);
    let mut rgb = [py_round(r * 255.0), py_round(g * 255.0), py_round(b * 255.0)];
    for _ in 0..20 {
        if contrast(rgb, ACCENT_BACKGROUND) >= ACCENT_MIN_CONTRAST {
            break;
        }
        rgb = rgb.map(|c| py_round(f64::from(c) + (255.0 - f64::from(c)) * 0.1));
    }
    if contrast(rgb, ACCENT_BACKGROUND) < ACCENT_MIN_CONTRAST {
        return None;
    }
    let sat = rgb_to_hsv(f64::from(rgb[0]) / 255.0, f64::from(rgb[1]) / 255.0, f64::from(rgb[2]) / 255.0).1;
    (sat >= ACCENT_FINAL_MIN_SAT).then_some(rgb)
}

pub fn hex_colour(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

// ---- the cover pipeline ----------------------------------------------------------------

pub struct Processed {
    pub frame: Option<Vec<u8>>,
    pub accent: Option<String>,
}

fn decode(bytes: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    if bytes.len() > MAX_COVER_BYTES {
        return None;
    }
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    // Only the common cover formats go through a decoder (art.py COVER_FORMATS).
    if !matches!(
        reader.format()?,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif | ImageFormat::Bmp | ImageFormat::Tiff
    ) {
        return None;
    }
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None; // a "decompression bomb": don't decode it
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(256 << 20);
    decoder.set_limits(limits).ok()?;
    let rgb = DynamicImage::from_decoder(decoder).ok()?.to_rgb8();
    Some((rgb.into_raw(), w as usize, h as usize))
}

/// A JPEG/PNG/... cover to (frame, accent "#RRGGBB"). Decodes the image once. Nothing for
/// what isn't an image we take.
pub fn process(image: &[u8], size: u16, want_frame: bool) -> Processed {
    let Some((rgb, w, h)) = decode(image) else { return Processed { frame: None, accent: None } };
    let s = usize::from(size);
    let square = resample(&rgb, w, h, fit_box(w, h), s, s, true);
    let frame = want_frame.then(|| rgb565(size, size, &square));
    let small = resample(&square, s, s, [0.0, 0.0, s as f64, s as f64], ACCENT_SAMPLE, ACCENT_SAMPLE, false);
    let pixels: Vec<[u8; 3]> = small.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    Processed { frame, accent: pick_accent(&pixels).map(hex_colour) }
}
```

- [ ] **Step 7: Run all the art tests**

Run: `cargo test -p bureau-core art`
Expected: unit tests pass; golden: `rgb565_packing_is_byte_exact`, `the_accent_colour_is_exact_for_the_same_pixels`, `png_covers_match_pillow_byte_for_byte`, `a_jpeg_cover_is_close_to_pillows`, `what_is_not_a_cover_gives_nothing` pass.

**If `png_covers_match_pillow_byte_for_byte` fails**, do not loosen it. The likely causes, in order: (1) the crop box for a non-square cover (compare `deepblue.png`, 500x300, against the others: the box arithmetic); (2) Pillow's `Image.resize` shortcut for an unchanged size (`tiny.png` 40 to 64 is an upscale, so not that); (3) the `image` crate's PNG decode of the RGBA cover (`alpha.png`: Pillow `convert("RGB")` drops alpha without blending, and `to_rgb8` does the same; if the crate premultiplies, convert the channels by hand). Fix the port, not the test; stop and report if a cause is not found.

- [ ] **Step 8: Commit**

```bash
git add companion-rs/crates/bureau-core companion-rs/tools companion-rs/tests companion-rs/Cargo.lock
git commit -m "bureau-core: album art (RGB565 frame, accent colour, Pillow-exact resample) with golden files from Python"
```

---

### Task 10: The cover the board has (`Cover`)

Port of cover.py: which track's cover the board has, when a cover that failed to load is tried again, the size for the board's Wi-Fi signal. The signal arrives from the board's `diag` on another task, so it travels through a small shared cell (`CoverSignal`) instead of a lock held across a slow read.

**Files:**
- Create: `companion-rs/crates/bureau-core/src/cover.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs` (`pub mod cover;`)

- [ ] **Step 1: Tests first** (bottom of `cover.rs`; they are `test_cover.py`'s cases)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ART_SIZE, ART_SIZE_LARGE, clear_frame};
    use image::{ImageFormat, Rgb, RgbImage};
    use std::cell::Cell;

    fn png(colour: [u8; 3], w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        RgbImage::from_pixel(w, h, Rgb(colour)).write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn size_of(frame: &[u8]) -> usize {
        (((frame.len() - 8) / 2) as f64).sqrt() as usize
    }

    const SONG: (Option<&str>, Option<&str>) = (Some("Song"), Some("Band"));

    /// The player's cover, as the closure Cover asks, counting calls.
    struct Artwork {
        image: Cell<Option<Vec<u8>>>,
        calls: Cell<u32>,
    }
    impl Artwork {
        fn new(image: Option<Vec<u8>>) -> Self {
            Self { image: Cell::new(image), calls: Cell::new(0) }
        }
        fn get(&self) -> Option<Vec<u8>> {
            self.calls.set(self.calls.get() + 1);
            let image = self.image.take();
            self.image.set(image.clone());
            image
        }
    }

    fn ask(c: &mut Cover, track: (Option<&str>, Option<&str>), now: Instant, a: &Artwork) -> Option<Vec<u8>> {
        c.frame(track.0, track.1, now, || a.get())
    }

    #[test]
    fn a_cover_is_sent_once_per_track() {
        let a = Artwork::new(Some(png([0, 0, 255], 64, 64)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        let first = ask(&mut c, SONG, t, &a).unwrap();
        assert!(first.starts_with(b"BA") && first.len() == 8 + 200 * 200 * 2);
        assert!(ask(&mut c, SONG, t, &a).is_none(), "same track: nothing");
        a.image.set(None);
        assert_eq!(ask(&mut c, (Some("Other"), Some("Band")), t, &a), Some(clear_frame()));
        assert_eq!(ask(&mut c, (None, None), t, &a), Some(clear_frame()), "stopped");
        assert_eq!(a.calls.get(), 2, "nothing playing: not asked");
    }

    #[test]
    fn the_accent_belongs_to_the_cover_the_board_has() {
        let a = Artwork::new(Some(png([29, 185, 84], 64, 64)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        assert_eq!(c.accent, None);
        ask(&mut c, SONG, t, &a);
        assert_eq!(c.accent.as_deref(), Some("#1EBF57"));
        ask(&mut c, SONG, t, &a);
        assert_eq!(c.accent.as_deref(), Some("#1EBF57"), "kept while the track plays");
        a.image.set(Some(png([128, 128, 128], 64, 64)));
        ask(&mut c, (Some("Grey"), Some("Band")), t, &a);
        assert_eq!(c.accent, None, "a grey cover has none");
    }

    #[test]
    fn a_failed_cover_is_retried_a_bounded_number_of_times() {
        let a = Artwork::new(None);
        let mut c = Cover::new(CoverSignal::new());
        let mut t = Instant::now();
        assert_eq!(ask(&mut c, SONG, t, &a), Some(clear_frame()), "failed: blank for now");
        assert!(ask(&mut c, SONG, t, &a).is_none(), "too soon to try again");
        t += ART_RETRY - Duration::from_millis(500);
        assert!(ask(&mut c, SONG, t, &a).is_none() && a.calls.get() == 1);
        for expected in [2, 3] {
            t += ART_RETRY;
            assert!(ask(&mut c, SONG, t, &a).is_none(), "the board keeps the blank cover");
            assert_eq!(a.calls.get(), expected);
        }
        t += ART_RETRY;
        assert!(ask(&mut c, SONG, t, &a).is_none() && a.calls.get() == 3, "then it stops");
    }

    #[test]
    fn a_retry_that_works_is_sent() {
        let a = Artwork::new(None);
        let mut c = Cover::new(CoverSignal::new());
        let mut t = Instant::now();
        ask(&mut c, SONG, t, &a);
        a.image.set(Some(png([0, 0, 255], 64, 64)));
        t += ART_RETRY;
        let f = ask(&mut c, SONG, t, &a).unwrap();
        assert!(f.starts_with(b"BA") && c.accent.is_some());
        t += ART_RETRY;
        assert!(ask(&mut c, SONG, t, &a).is_none() && a.calls.get() == 2, "the board has it now");
    }

    #[test]
    fn a_new_track_starts_its_retries_afresh() {
        let a = Artwork::new(None);
        let mut c = Cover::new(CoverSignal::new());
        let mut t = Instant::now();
        for _ in 0..4 {
            ask(&mut c, SONG, t, &a);
            t += ART_RETRY;
        }
        assert_eq!(a.calls.get(), 3, "this track is given up on");
        let next = (Some("Next"), Some("Band"));
        assert_eq!(ask(&mut c, next, t, &a), Some(clear_frame()));
        t += ART_RETRY;
        ask(&mut c, next, t, &a);
        assert_eq!(a.calls.get(), 5);
    }

    #[test]
    fn a_new_session_sends_the_cover_again_at_the_boards_size() {
        let a = Artwork::new(Some(png([0, 0, 255], 600, 400)));
        let mut c = Cover::new(CoverSignal::new());
        let t = Instant::now();
        c.begin(None); // an older board doesn't say: the old size
        assert_eq!(size_of(&ask(&mut c, SONG, t, &a).unwrap()), usize::from(ART_SIZE));
        assert!(ask(&mut c, SONG, t, &a).is_none());
        c.begin(Some(352)); // reconnected: the board has nothing
        assert_eq!(c.accent, None);
        assert_eq!(size_of(&ask(&mut c, SONG, t, &a).unwrap()), usize::from(ART_SIZE_LARGE));
        c.begin(Some(100));
        assert_eq!(size_of(&ask(&mut c, SONG, t, &a).unwrap()), usize::from(ART_SIZE), "never below the old size");
    }

    #[test]
    fn covers_shrink_while_the_board_signal_is_weak() {
        let mut c = Cover::new(CoverSignal::new());
        c.begin(Some(352));
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.signal(Some(-72));
        assert_eq!(c.size(), ART_SIZE);
        c.signal(Some(-65)); // in between: stays small
        assert_eq!(c.size(), ART_SIZE);
        c.signal(Some(-55));
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.signal(Some(-66)); // in between: stays large
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.signal(None); // not a reading: nothing changes
        assert_eq!(c.size(), ART_SIZE_LARGE);
        c.begin(None); // an older board: never above its size
        c.signal(Some(-40));
        assert_eq!(c.size(), ART_SIZE);
    }

    #[test]
    fn a_session_that_begins_on_a_weak_link_starts_small() {
        let mut c = Cover::new(CoverSignal::new());
        c.signal(Some(-72));
        c.begin(Some(352));
        assert_eq!(c.size(), ART_SIZE);
    }

    #[test]
    fn the_signal_cell_reaches_the_cover_at_the_next_frame() {
        let signal = CoverSignal::new();
        let mut c = Cover::new(signal.clone());
        c.begin(Some(352));
        let a = Artwork::new(Some(png([0, 0, 255], 64, 64)));
        signal.set(Some(-80));
        assert_eq!(size_of(&ask(&mut c, SONG, Instant::now(), &a).unwrap()), usize::from(ART_SIZE));
    }
}
```

- [ ] **Step 2: Run to see it fail**: `cargo test -p bureau-core cover` → compile error.

- [ ] **Step 3: Write `cover.rs`**

```rust
//! The album cover the board is showing: which track it belongs to, how big this board takes
//! it over this link, and when a cover that failed to load is tried again (cover.py).

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use crate::art::{self, ART_SIZE};

pub const ART_RETRIES: u32 = 2; // more tries for a cover that failed to load...
pub const ART_RETRY: Duration = Duration::from_secs(10); // ...at least this far apart
pub const WEAK_RSSI_DBM: i64 = -67; // below this, send small album art...
pub const STRONG_RSSI_DBM: i64 = -62; // ...until the board's signal is back above this

const NO_SIGNAL: i64 = i64::MIN;

/// The board's Wi-Fi strength (its `diag`), handed from the task that hears it to the feed that
/// sends covers. 248 KB frames over a poor link stalled the board's web server long enough to
/// drop the connection (seen at -72 dBm).
#[derive(Clone)]
pub struct CoverSignal(Arc<AtomicI64>);

impl CoverSignal {
    pub fn new() -> Self {
        Self(Arc::new(AtomicI64::new(NO_SIGNAL)))
    }
    pub fn set(&self, rssi: Option<i64>) {
        self.0.store(rssi.unwrap_or(NO_SIGNAL), Ordering::Relaxed);
    }
    fn get(&self) -> Option<i64> {
        Some(self.0.load(Ordering::Relaxed)).filter(|v| *v != NO_SIGNAL)
    }
}

impl Default for CoverSignal {
    fn default() -> Self {
        Self::new()
    }
}

type Track = (Option<String>, Option<String>);

pub struct Cover {
    /// The accent colour of the cover the board has.
    pub accent: Option<String>,
    size: u16,
    board_size: u16,
    rssi: Option<i64>,
    signal: CoverSignal,
    track: Option<Track>,
    tries: u32,
    retry_at: Option<Instant>,
}

impl Cover {
    pub fn new(signal: CoverSignal) -> Self {
        Self {
            accent: None,
            size: ART_SIZE,
            board_size: ART_SIZE,
            rssi: None,
            signal,
            track: None,
            tries: 0,
            retry_at: None,
        }
    }

    /// What is sent now (smaller while the board's Wi-Fi is weak).
    pub fn size(&self) -> u16 {
        self.size
    }

    /// A new session: the board has no cover yet, and its `welcome` says what size it takes.
    pub fn begin(&mut self, art_max: Option<u32>) {
        self.track = None;
        self.accent = None;
        self.board_size = art::size_for(art_max);
        let weak = self.rssi.is_some_and(|r| r < WEAK_RSSI_DBM);
        self.size = if weak { ART_SIZE } else { self.board_size };
    }

    /// The board's Wi-Fi strength, with hysteresis: small below -67 dBm, large again above -62.
    pub fn signal(&mut self, rssi: Option<i64>) {
        self.rssi = rssi;
        let Some(r) = rssi else { return };
        if r < WEAK_RSSI_DBM && self.size > ART_SIZE {
            tracing::info!("board Wi-Fi is weak ({r} dBm): sending smaller album art");
            self.size = ART_SIZE;
        } else if r >= STRONG_RSSI_DBM && self.size < self.board_size {
            tracing::info!("board Wi-Fi is good again ({r} dBm): full-size album art");
            self.size = self.board_size;
        }
    }

    /// The cover to send when the track changes; None when the board already has it. `artwork`
    /// reads the player's cover (called only when there is a track and a try to make). Also
    /// works out the cover's accent colour from the same decode.
    pub fn frame(
        &mut self,
        title: Option<&str>,
        artist: Option<&str>,
        now: Instant,
        artwork: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<Vec<u8>> {
        let latest = self.signal.get();
        if latest != self.rssi {
            self.signal(latest);
        }
        let track: Track = (title.map(String::from), artist.map(String::from));
        let mut retry = false;
        if self.track.as_ref() == Some(&track) {
            // The cover failed to load: a few more tries for this track, spaced out.
            let due = self.retry_at.is_some_and(|t| now >= t);
            if !(0 < self.tries && self.tries <= ART_RETRIES && due) {
                return None;
            }
            retry = true;
        } else {
            self.tries = 0;
        }
        self.track = Some(track);
        if !retry {
            self.accent = None;
        }
        let has_title = title.is_some_and(|t| !t.is_empty());
        let encoded = if has_title {
            artwork().and_then(|image| {
                let done = art::process(&image, self.size, true);
                self.accent = done.accent;
                done.frame
            })
        } else {
            None
        };
        if let Some(frame) = encoded {
            self.tries = 0;
            return Some(frame);
        }
        if has_title && self.tries <= ART_RETRIES {
            self.tries += 1;
            self.retry_at = Some(now + ART_RETRY);
        }
        // The board already shows the blank cover on a retry: do not resend it.
        if retry { None } else { Some(art::clear_frame()) }
    }
}
```

- [ ] **Step 4: Run**: `cargo test -p bureau-core cover` → 9 passed. (`the_accent_belongs...` asserts `#1EBF57`, the value the Python test expects, so it also checks the whole decode-resize-accent path against Python's own test.)

- [ ] **Step 5: Commit**

```bash
git add companion-rs/crates/bureau-core
git commit -m "bureau-core: Cover (once per track, bounded retries, size for the board's signal)"
```

---

### Task 11: Now playing: the model, `MediaProvider`, `MediaFeed`

**Files:**
- Create: `companion-rs/crates/bureau-core/src/actions.rs` (first part: `ActionError`, `MediaCommand`; Task 15 adds the rest)
- Create: `companion-rs/crates/bureau-providers/src/media.rs`, `companion-rs/crates/bureau-providers/tests/golden_media.rs`
- Modify: `companion-rs/tools/golden/record.py`, both `lib.rs`

- [ ] **Step 1: `ActionError` and `MediaCommand`** (`bureau-core/src/actions.rs`; add `pub mod actions;`)

```rust
//! What the board can ask for (PROTOCOL.md `action`) and how the answer is worded.

/// A reason the board shows ("Failed · not found"). Always one of PROTOCOL.md's standard
/// reasons, written for the board: never a path, a command line or anything from the config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionError(pub &'static str);

impl ActionError {
    pub const fn new(reason: &'static str) -> Self {
        Self(reason)
    }
}

impl std::fmt::Display for ActionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Prev,
}
```

- [ ] **Step 2: The recorder's media group** (`tools/golden/record.py`; register `"media": record_media`)

```python
def record_media() -> None:
    from bureau.providers.base import NowPlaying

    inputs = [
        {"playing": True, "title": "S", "artist": "A", "position_s": 3, "duration_s": 200,
         "can_seek": True, "can_volume": True, "volume": 62},
        {"playing": True, "title": "S", "can_seek": True},                                  # no duration: no seek
        {"playing": True, "title": "S", "duration_s": 100, "can_seek": False},
        {"playing": False, "can_volume": True, "volume": 130},                               # clamped, no track
        {"playing": False, "volume": 50},                                                    # can't set: not sent
        {"playing": False},
        {"playing": False, "title": "Paused", "artist": "B", "app": "Spotify", "position_s": 0, "duration_s": 243},
        {"playing": True, "title": "Midnight City", "artist": "M83", "app": "Chrome", "album": "Hurry Up",
         "position_s": 73, "duration_s": 243, "can_seek": True},
        {"playing": True, "title": "Live", "duration_s": 0, "can_seek": True},
        {"playing": False, "can_volume": True, "volume": 0},
    ]
    write("media.json", [{"input": i, "expected": NowPlaying(**i).to_payload()} for i in inputs])
```

Run (from `companion/`): `uv run --extra art python ../companion-rs/tools/golden/record.py media` → `wrote media.json`.

- [ ] **Step 3: Tests first** (`media.rs`, bottom; and the golden test)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    #[test]
    fn the_app_name_comes_from_the_aumid() {
        assert_eq!(app_name("Spotify.exe").as_deref(), Some("Spotify"));
        assert_eq!(
            app_name("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic").as_deref(),
            Some("Microsoft.ZuneMusic_8wekyb3d8bbwe")
        );
        assert_eq!(app_name(""), None);
    }

    struct Fake {
        now: Mutex<NowPlaying>,
        art: Option<Vec<u8>>,
    }
    impl MediaProvider for Fake {
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["media"]
        }
        fn now_playing(&self) -> NowPlaying {
            self.now.lock().unwrap().clone()
        }
        fn control(&self, _c: MediaCommand) -> Result<(), ActionError> {
            Ok(())
        }
        fn artwork(&self) -> Option<Vec<u8>> {
            self.art.clone()
        }
    }

    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(64, 64, image::Rgb([29, 185, 84])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn feed(now: NowPlaying, art: Option<Vec<u8>>) -> (MediaFeed, Arc<Fake>) {
        let fake = Arc::new(Fake { now: Mutex::new(now), art });
        (MediaFeed::new(fake.clone(), CoverSignal::new(), MediaState::default()), fake)
    }

    fn playing(title: &str) -> NowPlaying {
        NowPlaying { playing: true, title: Some(title.into()), artist: Some("Band".into()), ..NowPlaying::default() }
    }

    #[test]
    fn the_feed_advertises_media_and_art() {
        let (f, _) = feed(NowPlaying::default(), None);
        assert_eq!(f.capabilities(), vec!["media", "media.art"]);
    }

    #[test]
    fn a_new_track_sends_media_with_its_accent_then_the_cover_frame() {
        let (mut f, _) = feed(playing("Song"), Some(png()));
        f.begin(&Welcome { firmware: None, art_max: Some(352) });
        let payload = f.read().unwrap().unwrap();
        assert_eq!(payload["title"], json!("Song"));
        assert_eq!(payload["accent"], json!("#1EBF57"));
        let frames = f.after();
        assert_eq!(frames.len(), 1);
        let Outgoing::Binary(bytes) = &frames[0] else { panic!() };
        assert!(bytes.starts_with(b"BA") && bytes.len() == 8 + 352 * 352 * 2);
        // the same track again: the message is unchanged (the runner skips it), no new frame
        let again = f.read().unwrap().unwrap();
        assert_eq!(again, payload);
        assert!(f.after().is_empty());
    }

    #[test]
    fn nothing_playing_sends_playing_false_and_a_blank_cover_once() {
        let (mut f, _) = feed(NowPlaying::default(), None);
        f.begin(&Welcome { firmware: None, art_max: None });
        let payload = f.read().unwrap().unwrap();
        assert_eq!(Value::Object(payload), json!({"playing": false}));
        assert_eq!(f.after().len(), 1, "the blank cover");
        f.read().unwrap();
        assert!(f.after().is_empty());
    }

    #[test]
    fn the_last_payload_is_shared_for_the_actions_checks() {
        let state = MediaState::default();
        let fake = Arc::new(Fake {
            now: Mutex::new(NowPlaying { duration_s: Some(200), can_seek: Some(true), ..playing("S") }),
            art: None,
        });
        let mut f = MediaFeed::new(fake, CoverSignal::new(), state.clone());
        f.read().unwrap();
        let seen = state.snapshot();
        assert_eq!((seen.get("duration_s"), seen.get("can_seek")), (Some(&json!(200)), Some(&json!(true))));
    }
}
```

`bureau-providers/tests/golden_media.rs`:

```rust
//! **golden**: NowPlaying's payload equals what Python's `NowPlaying.to_payload` gives.

use bureau_core::testing::{assert_json_eq, golden_dir};
use bureau_providers::media::NowPlaying;
use serde_json::Value;

#[test]
fn payloads_match_python() {
    let text = std::fs::read_to_string(golden_dir().join("media.json")).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(cases.len() >= 10);
    for case in cases {
        let got = NowPlaying::from_json(&case["input"]).to_payload();
        assert_json_eq(&Value::Object(got), &case["expected"]);
    }
}
```

- [ ] **Step 4: Run to see failures**: `cargo test -p bureau-providers media` → compile error.

- [ ] **Step 5: Write `media.rs`** (above the tests; `pub mod media;` in `lib.rs`)

```rust
//! Now playing: what a media provider reports, the feed that sends it, and the cover after it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::actions::{ActionError, MediaCommand};
use bureau_core::art;
use bureau_core::cover::{Cover, CoverSignal};
use bureau_core::feed::{Feed, Outgoing, Payload, Policy};
use bureau_core::poller::Poller;
use bureau_core::protocol::Welcome;
use serde_json::Value;

pub const MEDIA_TIMEOUT: Duration = Duration::from_secs(6);
pub const ART_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NowPlaying {
    pub playing: bool,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub app: Option<String>,
    pub position_s: Option<i64>,
    pub duration_s: Option<i64>,
    /// For the lyrics lookup only (M4): never sent in `media`.
    pub album: Option<String>,
    /// Only set where the provider really can (PROTOCOL.md `media`); None: not sent.
    pub can_seek: Option<bool>,
    pub can_volume: Option<bool>,
    pub volume: Option<i64>,
}

impl NowPlaying {
    /// base.py `NowPlaying.to_payload`.
    pub fn to_payload(&self) -> Payload {
        // The computer's volume is known with or without a track.
        let mut sound = Payload::new();
        if let (Some(volume), Some(true)) = (self.volume, self.can_volume) {
            sound.insert("can_volume".into(), true.into());
            sound.insert("volume".into(), volume.clamp(0, 100).into());
        }
        let mut out = Payload::new();
        if !self.playing && self.title.as_deref().is_none_or(str::is_empty) {
            out.insert("playing".into(), false.into());
            out.extend(sound);
            return out;
        }
        out.insert("playing".into(), self.playing.into());
        for (key, value) in [("title", &self.title), ("artist", &self.artist), ("app", &self.app)] {
            if let Some(v) = value {
                out.insert(key.into(), v.clone().into());
            }
        }
        for (key, value) in [("position_s", self.position_s), ("duration_s", self.duration_s)] {
            if let Some(v) = value {
                out.insert(key.into(), v.into());
            }
        }
        if self.can_seek == Some(true) && self.duration_s.is_some_and(|d| d != 0) {
            out.insert("can_seek".into(), true.into());
        }
        out.extend(sound);
        out
    }

    /// From the recorded golden inputs (and handy in tests).
    pub fn from_json(v: &Value) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        let n = |k: &str| v.get(k).and_then(Value::as_i64);
        let b = |k: &str| v.get(k).and_then(Value::as_bool);
        Self {
            playing: b("playing").unwrap_or(false),
            title: s("title"),
            artist: s("artist"),
            app: s("app"),
            position_s: n("position_s"),
            duration_s: n("duration_s"),
            album: s("album"),
            can_seek: b("can_seek"),
            can_volume: b("can_volume"),
            volume: n("volume"),
        }
    }
}

/// `Spotify.exe` -> `Spotify`; `Pkg!App` -> `Pkg` (the AppUserModelId's first part).
pub fn app_name(aumid: &str) -> Option<String> {
    let first = aumid.split('!').next().unwrap_or("");
    let name = first.strip_suffix(".exe").unwrap_or(first);
    (!name.is_empty()).then(|| name.to_string())
}

/// Methods take `&self` and block: the feed calls them on poller threads, the dispatcher on a
/// worker thread, each with its own time limit.
pub trait MediaProvider: Send + Sync + 'static {
    /// `["media"]` when this machine can read what is playing, else empty.
    fn capabilities(&self) -> Vec<&'static str>;
    fn now_playing(&self) -> NowPlaying;
    fn control(&self, command: MediaCommand) -> Result<(), ActionError>;
    /// Move the current track to `seconds` (already checked against its duration).
    fn seek(&self, _seconds: u32) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    /// Set the system output volume, 0-100.
    fn set_volume(&self, _percent: u32) -> Result<(), ActionError> {
        Err(ActionError::new("not supported"))
    }
    /// The current track's cover as an image file (JPEG, PNG...), if the OS offers one.
    fn artwork(&self) -> Option<Vec<u8>> {
        None
    }
}

/// The last `media` payload read, for the action checks (a seek only within the duration, and
/// only where the player said it can).
#[derive(Clone, Default)]
pub struct MediaState(Arc<Mutex<Payload>>);

impl MediaState {
    pub fn snapshot(&self) -> Payload {
        self.0.lock().map(|g| g.clone()).unwrap_or_default()
    }
    fn set(&self, payload: &Payload) {
        if let Ok(mut g) = self.0.lock() {
            *g = payload.clone();
        }
    }
}

/// Now playing, sent when it changes, with the track's cover after it (feeds.py `MediaFeed`).
pub struct MediaFeed {
    caps: Vec<&'static str>,
    now: Poller<NowPlaying>,
    art: Poller<Option<Vec<u8>>>,
    cover: Cover,
    state: MediaState,
    frame: Option<Vec<u8>>,
}

impl MediaFeed {
    pub fn new(provider: Arc<dyn MediaProvider>, signal: CoverSignal, state: MediaState) -> Self {
        let mut caps = provider.capabilities();
        if caps.contains(&"media") {
            caps.push("media.art"); // the image decoder is built in: art is always possible
        }
        let (p1, p2) = (provider.clone(), provider);
        Self {
            caps,
            now: Poller::new("media", move || p1.now_playing()),
            art: Poller::new("media cover", move || p2.artwork()),
            cover: Cover::new(signal),
            state,
            frame: None,
        }
    }
}

impl Feed for MediaFeed {
    fn name(&self) -> &'static str {
        "media"
    }
    fn policy(&self) -> Policy {
        // read() may wait for the player (6 s) and for its cover (12 s): the runner's limit is above that.
        Policy { timeout: Duration::from_secs(25), ..Policy::new(Duration::from_secs(1)) }
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.caps.clone()
    }
    fn begin(&mut self, welcome: &Welcome) {
        self.frame = None;
        self.cover.begin(welcome.art_max);
    }
    fn read(&mut self) -> Result<Option<Payload>, String> {
        let np = self.now.poll(MEDIA_TIMEOUT)?;
        let mut payload = np.to_payload();
        self.state.set(&payload);
        let art = &mut self.art;
        self.frame = self.cover.frame(np.title.as_deref(), np.artist.as_deref(), Instant::now(), || {
            art.poll(ART_TIMEOUT).ok().flatten().filter(|b| b.len() <= art::MAX_COVER_BYTES)
        });
        if let Some(accent) = &self.cover.accent
            && np.title.as_deref().is_some_and(|t| !t.is_empty())
        {
            payload.insert("accent".into(), accent.clone().into());
        }
        Ok(Some(payload))
    }
    fn after(&mut self) -> Vec<Outgoing> {
        self.frame.take().map(Outgoing::Binary).into_iter().collect()
    }
}
```

Update `bureau-providers/Cargo.toml`: `image = { version = "0.25", default-features = false, features = ["png"] }` under `[dev-dependencies]` (use the exact version `cargo add` picked for core). `lib.rs`: `pub mod media;` and re-export `pub use media::{MediaFeed, MediaProvider, MediaState, NowPlaying};`. Imports needed in `media.rs` tests: `use bureau_core::feed::Outgoing;` is already imported at top.

- [ ] **Step 6: Run**: `cargo test -p bureau-providers` → media tests and `payloads_match_python` (10 cases) pass; `cargo test -p bureau-core` still passes.

- [ ] **Step 7: Commit**

```bash
git add companion-rs/crates companion-rs/tools companion-rs/tests
git commit -m "bureau-providers: NowPlaying, MediaProvider and MediaFeed with the cover after its message; golden payloads"
```

---

### Task 12: Windows media (WinRT `GlobalSystemMediaTransportControls`)

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/windows/media.rs`
- Modify: `windows/mod.rs` (`pub mod media;`), `lib.rs` (`system_media()`)

- [ ] **Step 1: Test first** (bottom of `windows/media.rs`; Windows-only, runs on this PC)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_without_a_session_gracefully_and_refuses_commands_with_no_player() {
        let m = WindowsMedia::new();
        assert_eq!(m.capabilities(), vec!["media"]);
        let np = m.now_playing(); // whatever this PC is playing, or nothing
        assert!(np.title.as_deref() != Some(""), "an empty title is None, not \"\"");
        if np.title.is_none() && !np.playing {
            assert_eq!(m.control(MediaCommand::Next), Err(ActionError::new("no player")));
        }
    }
}
```

- [ ] **Step 2: Write the provider**

```rust
//! System-wide now playing through Windows' media session API: Spotify, browsers, the Media
//! Player app, anything in the volume flyout. Seeking works only where the session says it
//! takes a new position. Volume is not offered here (Core Audio is another API; Python
//! didn't either), so `can_volume` is never sent.

use std::sync::Mutex;

use bureau_core::actions::{ActionError, MediaCommand};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

use crate::media::{MediaProvider, NowPlaying, app_name};

const TICKS_PER_S: i64 = 10_000_000; // WinRT TimeSpan: 100 ns

/// Every thread that calls WinRT joins the multithreaded apartment once.
fn ensure_apartment() {
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    DONE.with(|d| {
        if !d.get() {
            // SAFETY: plain apartment init; "already initialised" results are fine.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            d.set(true);
        }
    });
}

pub struct WindowsMedia {
    manager: Mutex<Option<Manager>>,
}

impl Default for WindowsMedia {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsMedia {
    pub fn new() -> Self {
        Self { manager: Mutex::new(None) }
    }

    fn session(&self) -> Option<Session> {
        ensure_apartment();
        let mut guard = self.manager.lock().ok()?;
        if guard.is_none() {
            *guard = Manager::RequestAsync().ok()?.get().ok();
        }
        guard.as_ref()?.GetCurrentSession().ok()
    }
}

fn seconds(ticks: i64) -> i64 {
    ticks / TICKS_PER_S // truncates toward zero, as `int(total_seconds())` does
}

impl MediaProvider for WindowsMedia {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }

    fn now_playing(&self) -> NowPlaying {
        let Some(s) = self.session() else { return NowPlaying::default() };
        let read = || -> windows::core::Result<NowPlaying> {
            let props = s.TryGetMediaPropertiesAsync()?.get()?;
            let info = s.GetPlaybackInfo()?;
            let timeline = s.GetTimelineProperties()?;
            let text = |h: windows::core::Result<windows::core::HSTRING>| {
                h.ok().map(|h| h.to_string()).filter(|t| !t.is_empty())
            };
            let duration = seconds(timeline.EndTime()?.Duration);
            Ok(NowPlaying {
                playing: info.PlaybackStatus()? == Status::Playing,
                title: text(props.Title()),
                artist: text(props.Artist()),
                app: s.SourceAppUserModelId().ok().and_then(|h| app_name(&h.to_string())),
                album: text(props.AlbumTitle()),
                position_s: Some(seconds(timeline.Position()?.Duration)),
                duration_s: (duration > 0).then_some(duration),
                can_seek: Some(info.Controls().and_then(|c| c.IsPlaybackPositionEnabled()).unwrap_or(false)),
                ..NowPlaying::default()
            })
        };
        read().unwrap_or_else(|e| {
            tracing::debug!("media read failed: {e}");
            NowPlaying::default()
        })
    }

    fn control(&self, command: MediaCommand) -> Result<(), ActionError> {
        let s = self.session().ok_or(ActionError::new("no player"))?;
        let taken = match command {
            MediaCommand::PlayPause => s.TryTogglePlayPauseAsync(),
            MediaCommand::Next => s.TrySkipNextAsync(),
            MediaCommand::Prev => s.TrySkipPreviousAsync(),
        }
        .and_then(|a| a.get())
        .map_err(|_| ActionError::new("player refused"))?;
        if taken { Ok(()) } else { Err(ActionError::new("player refused")) }
    }

    fn seek(&self, to: u32) -> Result<(), ActionError> {
        let s = self.session().ok_or(ActionError::new("no player"))?;
        let can = s
            .GetPlaybackInfo()
            .and_then(|i| i.Controls())
            .and_then(|c| c.IsPlaybackPositionEnabled())
            .unwrap_or(false);
        if !can {
            return Err(ActionError::new("not supported"));
        }
        // Positions are on the session's timeline, which may not start at 0.
        let start = s.GetTimelineProperties().and_then(|t| t.StartTime()).map_or(0, |t| t.Duration);
        let ticks = start + i64::from(to) * TICKS_PER_S;
        match s.TryChangePlaybackPositionAsync(ticks).and_then(|a| a.get()) {
            Ok(true) => Ok(()),
            _ => Err(ActionError::new("player refused")),
        }
    }

    /// Windows hands the cover over as a stream; copy it into memory.
    fn artwork(&self) -> Option<Vec<u8>> {
        let s = self.session()?;
        let props = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
        let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
        let size = stream.Size().ok()?;
        if size == 0 || size > bureau_core::art::MAX_COVER_BYTES as u64 {
            return None; // the app says how big; don't allocate whatever it says
        }
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
        reader.LoadAsync(size as u32).ok()?.get().ok()?;
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        Some(bytes)
    }
}
```

`lib.rs`:

```rust
/// This OS's media provider, if it has one (M1: Windows).
pub fn system_media() -> Option<std::sync::Arc<dyn MediaProvider>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(windows::media::WindowsMedia::new()))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
```

- [ ] **Step 3: Build and run**

```bash
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
scripts/win-test.sh bureau-providers
```

Run the test exe on Windows (with and without something playing): `reads_without_a_session_gracefully_...` passes both times. If a WinRT method name differs in this `windows` version (`Controls()` returns `Result`, `Duration` field name), adapt per the ground rules.

- [ ] **Step 4: Commit**

```bash
git add companion-rs/crates/bureau-providers
git commit -m "bureau-providers: Windows media through GlobalSystemMediaTransportControls (now playing, controls, seek, cover)"
```

---

### Task 13: Assemble in the CLI, `doctor`, an in-process media session test, and checkpoint A

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/handler.rs`, `companion-rs/crates/bureau-cli/src/assemble.rs`, `companion-rs/crates/bureau-providers/tests/media_session.rs`
- Modify: `bureau-cli/src/{main.rs,run.rs,doctor.rs}`, `bureau-providers/{Cargo.toml,src/lib.rs}`

- [ ] **Step 1: The handler** (`bureau-providers/src/handler.rs`: what the board sends after `welcome`; Task 18 adds actions)

Test first (bottom):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn msg(kind: &str, data: serde_json::Value) -> Message {
        Message::new(kind, data.as_object().unwrap().clone())
    }

    #[test]
    fn a_diag_feeds_the_covers_signal_and_the_sink() {
        let signal = CoverSignal::new();
        let kept = std::sync::Arc::new(std::sync::Mutex::new(None));
        let sink = kept.clone();
        let h = CompanionHandler::new(signal.clone()).with_diag_sink(Box::new(move |d| {
            *sink.lock().unwrap() = Some(d.clone());
        }));
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        h.handle(msg("diag", json!({"firmware": "0.1.0", "rssi": -72, "evil": 1})), tx);
        let mut cover = bureau_core::cover::Cover::new(signal);
        cover.begin(Some(352));
        // the next frame call applies the signal
        let _ = cover.frame(None, None, std::time::Instant::now(), || None);
        assert_eq!(cover.size(), bureau_core::art::ART_SIZE);
        let d = kept.lock().unwrap().clone().unwrap();
        assert_eq!(d.get("rssi"), Some(&json!(-72)));
        assert!(d.get("evil").is_none());
    }

    #[test]
    fn other_messages_are_ignored() {
        let h = CompanionHandler::new(CoverSignal::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        h.handle(msg("surprise", json!({})), tx);
        assert!(rx.try_recv().is_err());
    }
}
```

Module:

```rust
//! What the companion does with the messages the board sends after `welcome`.

use bureau_core::cover::CoverSignal;
use bureau_core::diag::{clean_diag, rssi};
use bureau_core::feed::Outgoing;
use bureau_core::protocol::Message;
use bureau_core::session::BoardHandler;
use serde_json::{Map, Value};
use tokio::sync::mpsc;

type DiagSink = Box<dyn Fn(&Map<String, Value>) + Send + Sync>;

pub struct CompanionHandler {
    signal: CoverSignal,
    diag_sink: Option<DiagSink>,
}

impl CompanionHandler {
    pub fn new(signal: CoverSignal) -> Self {
        Self { signal, diag_sink: None }
    }

    /// Called with each cleaned `diag` (stage C writes `board-diag.json` from it).
    pub fn with_diag_sink(mut self, sink: DiagSink) -> Self {
        self.diag_sink = Some(sink);
        self
    }
}

impl BoardHandler for CompanionHandler {
    fn handle(&self, msg: Message, _out: mpsc::Sender<Outgoing>) {
        match msg.kind.as_str() {
            "diag" => {
                let clean = clean_diag(&msg.data);
                if clean.is_empty() {
                    return;
                }
                self.signal.set(rssi(&clean));
                tracing::debug!("board diag received");
                if let Some(sink) = &self.diag_sink {
                    sink(&clean);
                }
            }
            other => tracing::debug!("ignoring a {} message", bureau_core::text::printable(other, 32)),
        }
    }
}
```

`lib.rs`: `pub mod handler;`. The `tracing` dependency exists (Task 7).

- [ ] **Step 2: `assemble.rs`** (`bureau-cli/src/assemble.rs`, add `mod assemble;` to `main.rs`)

```rust
//! What one session is made of: the feeds, and what to do with what the board sends.

use std::sync::Arc;

use bureau_core::config::Config;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::session::Extras;
use bureau_providers::handler::CompanionHandler;
use bureau_providers::{MediaFeed, MediaState, StatsFeed, system_media, system_stats_sources};

pub struct Parts {
    pub feeds: FeedSet,
    pub extras: Extras,
}

pub fn assemble(_cfg: &Config) -> Parts {
    let signal = CoverSignal::new();
    let state = MediaState::default();
    let mut specs = vec![spec(|| Box::new(StatsFeed::new(system_stats_sources())))];
    if let Some(media) = system_media() {
        let (signal, state) = (signal.clone(), state.clone());
        specs.push(spec(move || Box::new(MediaFeed::new(media.clone(), signal.clone(), state.clone()))));
    }
    let feeds = FeedSet::new(specs);
    Parts { feeds, extras: Extras { config: None, handler: Arc::new(CompanionHandler::new(signal)) } }
}
```

`run.rs`: `pub async fn run(dir: &Path, board: &BoardConfig, cfg: &Config)`; in `attempt` replace the `make_feeds()` and `extras` lines:

```rust
            let parts = crate::assemble::assemble(cfg);
            let caps = parts.feeds.capabilities();
            // ... hello built from `caps` as before ...
            let (feeds, extras) = (parts.feeds, parts.extras);
            let joined = tokio::spawn(async move { session::run(ws, h, &token, feeds, extras).await }).await;
```

Delete `make_feeds` and the `IgnoreBoard` import. `main.rs`: `run::run(&dir, &board, &cfg).await`.

- [ ] **Step 3: `doctor`** (replace the "Readings" part of `doctor.rs`)

```rust
    let mut stats = bureau_providers::StatsFeed::new(bureau_providers::system_stats_sources());
    let caps = bureau_core::feed::Feed::capabilities(&stats);
    println!("Readings    {}", if caps.is_empty() { "none on this OS yet".into() } else { caps.join(", ") });
    let _ = bureau_core::feed::Feed::read(&mut stats);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    if let Ok(Some(data)) = bureau_core::feed::Feed::read(&mut stats) {
        for (section, values) in &data {
            // Numbers only: nothing in a reading is secret.
            println!("  {:<10} {}", section, values);
        }
    }
    match bureau_providers::system_media() {
        Some(media) => {
            let np = media.now_playing();
            match (np.title.as_deref(), np.artist.as_deref()) {
                (Some(t), a) => println!(
                    "Media       {} — {} ({}{})",
                    a.unwrap_or("?"),
                    t,
                    if np.playing { "playing" } else { "paused" },
                    np.app.as_deref().map(|a| format!(", {a}")).unwrap_or_default()
                ),
                (None, _) => println!("Media       nothing playing"),
            }
        }
        None => println!("Media       not supported on this OS yet"),
    }
```

Remove the M0 `system_stats` code and the cpu/ram printing. Keep the rest.

- [ ] **Step 4: The in-process media session test** (`bureau-providers/tests/media_session.rs`: stats and media over a real session, against an in-memory board that checks the frames)

```rust
//! A session with the real feeds over an in-memory WebSocket: `media` then a cover frame of the
//! size the board asked for, with `config` first.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::protocol::Message;
use bureau_core::session::{self, End, Extras, IgnoreBoard};
use bureau_providers::media::{MediaFeed, MediaProvider, MediaState, NowPlaying};
use bureau_providers::{Cpu, Stats, StatsFeed, StatsProvider, StatsSource};
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::duplex;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::protocol::Role;

struct Player(Vec<u8>);
impl MediaProvider for Player {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }
    fn now_playing(&self) -> NowPlaying {
        NowPlaying { playing: true, title: Some("Song".into()), artist: Some("Band".into()), ..NowPlaying::default() }
    }
    fn control(&self, _c: bureau_core::actions::MediaCommand) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn artwork(&self) -> Option<Vec<u8>> {
        Some(self.0.clone())
    }
}
struct Cpu1;
impl StatsProvider for Cpu1 {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu"]
    }
    fn read(&mut self) -> Stats {
        Stats { cpu: Some(Cpu { load: Some(1.0), temp: None }), ..Stats::default() }
    }
}

#[tokio::test]
async fn config_then_stats_then_media_then_a_352_cover() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(80, 80, image::Rgb([29, 185, 84])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let player: Arc<dyn MediaProvider> = Arc::new(Player(png.into_inner()));
    let feeds = FeedSet::new(vec![
        spec(|| Box::new(StatsFeed::new(vec![StatsSource { name: "t", provider: Box::new(Cpu1) }]))),
        spec(move || Box::new(MediaFeed::new(player.clone(), CoverSignal::new(), MediaState::default()))),
    ]);
    assert_eq!(feeds.capabilities(), vec!["stats.cpu", "media", "media.art"]);

    let (a, b) = duplex(1 << 20);
    let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
    let mut board = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    let board_task = tokio::spawn(async move {
        board.next().await.unwrap().unwrap(); // hello
        let welcome = json!({"v": 1, "type": "welcome", "data": {"firmware": "t", "art_max": 352}});
        board.send(Ws::text(welcome.to_string())).await.unwrap();
        let mut frames = 0;
        while frames < 5 {
            match board.next().await.unwrap().unwrap() {
                Ws::Text(t) => log.lock().unwrap().push(Message::decode(&t).unwrap().kind),
                Ws::Binary(bytes) => {
                    assert!(bytes.starts_with(b"BA") && bytes.len() == 8 + 352 * 352 * 2, "{} bytes", bytes.len());
                    log.lock().unwrap().push("cover".into());
                }
                _ => continue,
            }
            frames += 1;
        }
        let _ = board.close(None).await;
    });
    let config = Message::new("config", json!({"shortcuts": []}).as_object().unwrap().clone());
    let hello = Message::new("hello", json!({}).as_object().unwrap().clone());
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        session::run(client, hello, "t", feeds, Extras { config: Some(config), handler: Arc::new(IgnoreBoard) }),
    )
    .await
    .expect("the session ended");
    board_task.await.unwrap();
    assert_eq!(result.end, End::Closed);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0], "config", "{seen:?}");
    for want in ["stats", "media", "cover"] {
        assert!(seen.iter().any(|k| k == want), "{want} missing: {seen:?}");
    }
    let (media, cover) = (seen.iter().position(|k| k == "media"), seen.iter().position(|k| k == "cover"));
    assert!(media < cover, "the cover follows its message: {seen:?}");
}
```

`bureau-providers/Cargo.toml` dev-dependencies add: `tokio = { version = "1.54.1", features = ["rt-multi-thread", "macros", "time", "io-util"] }`, `tokio-tungstenite = { version = "0.30.0", default-features = false, features = ["handshake"] }`, `futures-util = { version = "0.3.34", default-features = false, features = ["sink", "std"] }`.

- [ ] **Step 5: Run everything**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo test -p bureau-cli -- --include-ignored     # the Python mock board still accepts our stats (needs uv)
```

Expected: all pass.

- [ ] **Step 6: Commit**

```bash
git add companion-rs
git commit -m "bureau-cli: assemble feeds and handler; doctor shows stats and now playing; in-process media session test"
```

- [ ] **Step 7: CHECKPOINT A (on this PC, with the real board)**

1. `scripts/win-build.sh` (builds `bureau.exe`), then quit the Python `Bureau.exe` from its tray.
2. PowerShell: `companion-rs\target\win\bureau.exe doctor`. Expected: readings listed (`stats.cpu, stats.ram, stats.disk, stats.net` plus `stats.gpu` when a GPU is found), one line per section with numbers, `Media` line for what is playing, secrets shown only as found/missing.
3. `companion-rs\target\win\bureau.exe run`. Play a song in Spotify. Expected on the board: CPU, RAM, disk, network and GPU tiles live; the Music page shows the title, artist and the cover; changing track changes the cover and the Music tab's tint within a few seconds; pausing is reflected; stopping the player clears the cover. Let it run 10 minutes: the log has no repeating warnings.
4. Stop it (Ctrl-C), restart the Python app.
5. Report: doctor output (numbers only), anything the board showed wrongly, the log lines. Stop here if the cover looks wrong: compare with the Python app's cover for the same track.

---

# Stage B: actions and shortcuts

**Ends with:** taps on the board start shortcuts (open an app, a URL, a key combo, a command, lock the PC), control media (play/pause, next, previous, seek) and get a result back.

---

### Task 14: Shortcuts from `config.toml` and the `config` message

**Files:**
- Create: `companion-rs/crates/bureau-core/src/shortcuts.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs` (`pub mod shortcuts;`)

The board only ever names a shortcut by id; this is the list it can name.

- [ ] **Step 1: Write the tests first** (bottom of `shortcuts.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse;
    use serde_json::json;

    const TOML: &str = r#"
[[shortcuts]]
id = "vscode"
label = "VS Code"
kind = "app"
target = "code"
icon = "code"

[[shortcuts]]
id = "mute"
kind = "keys"
target = "ctrl+shift+m"

[[shortcuts]]
id = "lock"
label = "Lock"
kind = "lock"

[[shortcuts]]
label = "no id: skipped"
kind = "lock"

[[shortcuts]]
id = "odd"
kind = "teleport"
"#;

    #[test]
    fn reads_the_list_and_skips_what_has_no_id_or_kind() {
        let list = shortcuts(&parse(TOML).unwrap());
        let ids: Vec<&str> = list.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["vscode", "mute", "lock", "odd"]);
        assert_eq!(list[0].kind, ShortcutKind::App);
        assert_eq!(list[0].target, "code");
        assert_eq!(list[1].label, "mute", "the label defaults to the id");
        assert_eq!(list[1].icon, "");
        assert_eq!(list[3].kind, ShortcutKind::Unknown, "run later as: not supported");
    }

    #[test]
    fn at_most_16_entries_are_read_before_any_is_skipped() {
        let many: String = (0..20).map(|i| format!("[[shortcuts]]\nid = \"s{i}\"\nkind = \"lock\"\n")).collect();
        assert_eq!(shortcuts(&parse(&many).unwrap()).len(), MAX_SHORTCUTS);
    }

    #[test]
    fn no_section_is_an_empty_list() {
        assert!(shortcuts(&parse("").unwrap()).is_empty());
        assert!(shortcuts(&parse("shortcuts = 5").unwrap()).is_empty(), "wrong type: none, not a crash");
    }

    #[test]
    fn the_config_message_names_but_never_carries_targets() {
        let list = shortcuts(&parse(TOML).unwrap());
        let m = config_message(&list);
        assert_eq!(m.kind, "config");
        let sent = serde_json::Value::Object(m.data.clone());
        assert_eq!(sent["shortcuts"][0], json!({"id": "vscode", "label": "VS Code", "icon": "code"}));
        assert!(!m.encode().contains("ctrl+shift+m"), "a target is never sent to the board");
        assert!(!m.encode().contains("target"), "no target field at all");
    }

    #[test]
    fn config_fixtures_decode() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/fixtures/config");
        let mut seen = 0;
        for entry in std::fs::read_dir(dir).expect("protocol/fixtures/config exists") {
            let text = std::fs::read_to_string(entry.unwrap().path()).unwrap();
            let m = crate::protocol::Message::decode(&text).unwrap();
            assert_eq!(m.kind, "config");
            seen += 1;
        }
        assert!(seen >= 1);
    }

    #[test]
    fn a_message_we_build_has_the_shape_the_fixtures_have() {
        let built = config_message(&shortcuts(&parse(TOML).unwrap()));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/fixtures/config");
        for entry in std::fs::read_dir(dir).unwrap() {
            let fixture = crate::protocol::Message::decode(&std::fs::read_to_string(entry.unwrap().path()).unwrap()).unwrap();
            for item in fixture.data["shortcuts"].as_array().unwrap() {
                let keys: Vec<&String> = item.as_object().unwrap().keys().collect();
                assert!(keys.iter().all(|k| ["id", "label", "icon"].contains(&k.as_str())), "{keys:?}");
            }
        }
        for item in built.data["shortcuts"].as_array().unwrap() {
            assert!(item["id"].is_string() && item["label"].is_string() && item["icon"].is_string());
        }
    }
}
```

- [ ] **Step 2: Run to see it fail**: `cargo test -p bureau-core shortcuts` → compile error (`shortcuts` missing).

- [ ] **Step 3: Write `shortcuts.rs`** (above the tests)

```rust
//! The shortcuts `config.toml` defines (`[[shortcuts]]`, at most 16) and the `config` message
//! that tells the board their ids, labels and icons. Targets stay on this computer.

use serde_json::{Map, Value, json};

use crate::config::Config;
use crate::protocol::Message;

pub const MAX_SHORTCUTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutKind {
    Url,
    Keys,
    Command,
    App,
    Lock,
    /// A kind this companion doesn't know: listed, and answered with "not supported" when tapped.
    Unknown,
}

impl ShortcutKind {
    fn parse(s: &str) -> Self {
        match s {
            "url" => Self::Url,
            "keys" => Self::Keys,
            "command" => Self::Command,
            "app" => Self::App,
            "lock" => Self::Lock,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    pub id: String,
    pub label: String,
    pub kind: ShortcutKind,
    /// A URL, key combo, command line or app. Never logged above debug, never sent to the board.
    pub target: String,
    pub icon: String,
}

/// The first 16 `[[shortcuts]]` tables, minus any with no `id` or `kind` (Python refused the
/// whole file there; skipping one button is kinder and the log says which).
pub fn shortcuts(cfg: &Config) -> Vec<Shortcut> {
    let Some(Value::Array(items)) = cfg.rest.get("shortcuts").map(|v| serde_json::to_value(v).unwrap_or_default()) else {
        return Vec::new();
    };
    let text = |t: &Map<String, Value>, k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
    items
        .iter()
        .take(MAX_SHORTCUTS)
        .enumerate()
        .filter_map(|(i, v)| {
            let t = v.as_object()?;
            let (Some(id), Some(kind)) = (text(t, "id").filter(|s| !s.is_empty()), text(t, "kind")) else {
                tracing::warn!("shortcut #{} has no id or kind: skipped", i + 1);
                return None;
            };
            Some(Shortcut {
                label: text(t, "label").unwrap_or_else(|| id.clone()),
                kind: ShortcutKind::parse(&kind),
                target: text(t, "target").unwrap_or_default(),
                icon: text(t, "icon").unwrap_or_default(),
                id,
            })
        })
        .collect()
}

/// PROTOCOL.md `config`: what the board's shortcut page shows.
pub fn config_message(list: &[Shortcut]) -> Message {
    let shortcuts: Vec<Value> = list.iter().map(|s| json!({"id": s.id, "label": s.label, "icon": s.icon})).collect();
    let mut data = Map::new();
    data.insert("shortcuts".into(), Value::Array(shortcuts));
    Message::new("config", data)
}
```

(`toml::Table` serialises to `serde_json::Value` through serde; `toml` has the `serde` feature on by default. If `Config.rest` holds `toml::Value` types, `serde_json::to_value(v)` is the conversion; keep it.)

- [ ] **Step 4: Run**: `cargo test -p bureau-core shortcuts` → 6 passed. If `config_fixtures_decode` fails because the fixture directory is named differently, `ls protocol/fixtures` and use the directory that holds the `config` example; do not weaken the test.

- [ ] **Step 5: Commit**

```bash
git add companion-rs/crates/bureau-core
git commit -m "bureau-core: shortcuts from config.toml and the config message"
```

---

### Task 15: What the board's `action` can ask for: parsing, the answer, rate limits, media checks

**Files:**
- Modify: `companion-rs/crates/bureau-core/src/actions.rs` (Task 11 made it; append below `MediaCommand`)

The pure rules of `app.py handle/_act/_media_action/_record_launch`, tested on Linux.

- [ ] **Step 1: Tests first** (append a test module to `actions.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{Duration, Instant};

    fn data(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn a_well_formed_action_is_understood() {
        let r = parse_action(&data(json!({"kind": "shortcut", "id": "vscode"}))).unwrap();
        assert_eq!((r.kind, r.id.as_str()), (ActionKind::Shortcut, "vscode"));
        let r = parse_action(&data(json!({"kind": "media", "id": 5}))).unwrap();
        assert_eq!(r.id, "5", "a number id is its text, as str(5) is");
    }

    #[test]
    fn malformed_unknown_and_alert_actions_get_no_request() {
        for bad in [
            json!({}),
            json!({"kind": 3, "id": "x"}),
            json!({"kind": "shortcut", "id": true}),
            json!({"kind": "shortcut", "id": [1]}),
            json!({"kind": "alert", "id": "dismiss"}),
            json!({"kind": "nuke", "id": "x"}),
        ] {
            assert!(parse_action(&data(bad.clone())).is_none(), "{bad}");
        }
        // a missing id is the empty id, as in Python, and is then simply unknown
        assert_eq!(parse_action(&data(json!({"kind": "shortcut"}))).unwrap().id, "");
    }

    #[test]
    fn the_result_names_the_action_and_the_reason() {
        let req = ActionRequest { kind: ActionKind::Light, id: "desk:on".into() };
        let ok = action_result(&req, Ok(())).unwrap();
        assert_eq!(serde_json::Value::Object(ok.data), json!({"id": "desk:on", "kind": "light", "ok": true}));
        let bad = action_result(&req, Err(ActionError::new("timed out"))).unwrap();
        assert_eq!(
            serde_json::Value::Object(bad.data),
            json!({"id": "desk:on", "kind": "light", "ok": false, "error": "timed out"})
        );
    }

    #[test]
    fn an_id_the_board_never_sends_is_not_echoed() {
        let req = ActionRequest { kind: ActionKind::Shortcut, id: "x".repeat(65) };
        assert!(action_result(&req, Ok(())).is_none());
        let req = ActionRequest { kind: ActionKind::Shortcut, id: "x".repeat(64) };
        assert!(action_result(&req, Ok(())).is_some());
    }

    #[test]
    fn media_ids() {
        assert_eq!(parse_media_id("play_pause"), Ok(MediaAction::Control(MediaCommand::PlayPause)));
        assert_eq!(parse_media_id("next"), Ok(MediaAction::Control(MediaCommand::Next)));
        assert_eq!(parse_media_id("prev"), Ok(MediaAction::Control(MediaCommand::Prev)));
        assert_eq!(parse_media_id("seek:73"), Ok(MediaAction::Seek(73)));
        assert_eq!(parse_media_id("volume:0"), Ok(MediaAction::Volume(0)));
        assert_eq!(parse_media_id("seek:999999"), Ok(MediaAction::Seek(999_999)));
        for bad in ["", "stop", "seek:", "seek:-1", "seek:1.5", "seek:1234567", "volume: 5", "SEEK:5", "seek:٣"] {
            assert_eq!(parse_media_id(bad), Err(ActionError::new("unknown id")), "{bad:?}");
        }
    }

    fn state(v: serde_json::Value) -> crate::feed::Payload {
        data(v)
    }

    #[test]
    fn a_seek_needs_a_player_that_can_and_stays_inside_the_track() {
        let ok = state(json!({"duration_s": 200, "can_seek": true}));
        assert_eq!(check_media(MediaAction::Seek(200), &ok), Ok(()));
        assert_eq!(check_media(MediaAction::Seek(201), &ok), Err(ActionError::new("out of range")));
        for no in [
            state(json!({"duration_s": 200})),
            state(json!({"duration_s": 200, "can_seek": false})),
            state(json!({"can_seek": true})),
            state(json!({"duration_s": 0, "can_seek": true})),
            state(json!({"duration_s": 200.5, "can_seek": true})),
            state(json!({})),
        ] {
            assert_eq!(check_media(MediaAction::Seek(5), &no), Err(ActionError::new("not supported")), "{no:?}");
        }
    }

    #[test]
    fn a_volume_needs_a_system_that_can_and_stays_in_0_to_100() {
        let ok = state(json!({"can_volume": true, "volume": 40}));
        assert_eq!(check_media(MediaAction::Volume(100), &ok), Ok(()));
        assert_eq!(check_media(MediaAction::Volume(101), &ok), Err(ActionError::new("out of range")));
        assert_eq!(check_media(MediaAction::Volume(5), &state(json!({}))), Err(ActionError::new("not supported")));
    }

    #[test]
    fn controls_need_no_state() {
        assert_eq!(check_media(MediaAction::Control(MediaCommand::Next), &state(json!({}))), Ok(()));
    }

    #[test]
    fn one_launch_per_control_per_second_and_five_in_ten() {
        let mut lim = RateLimiter::default();
        let t = Instant::now();
        assert_eq!(lim.check(("shortcut", "a"), t), Ok(()));
        assert_eq!(lim.check(("shortcut", "a"), t + Duration::from_millis(900)), Err(ActionError::new("too soon")));
        assert_eq!(lim.check(("shortcut", "b"), t + Duration::from_millis(900)), Ok(()), "another control");
        assert_eq!(lim.check(("shortcut", "a"), t + Duration::from_millis(1100)), Ok(()));
        // 3 launches so far (a, b, a); two more fill the burst
        assert_eq!(lim.check(("shortcut", "c"), t + Duration::from_secs(2)), Ok(()));
        assert_eq!(lim.check(("shortcut", "d"), t + Duration::from_secs(3)), Ok(()));
        assert_eq!(lim.check(("shortcut", "e"), t + Duration::from_secs(4)), Err(ActionError::new("too soon")));
        // ten seconds after the first launch, room again
        assert_eq!(lim.check(("shortcut", "e"), t + Duration::from_millis(10_100)), Ok(()));
    }

    #[test]
    fn a_refused_launch_does_not_use_up_the_burst() {
        let mut lim = RateLimiter::default();
        let t = Instant::now();
        lim.check(("shortcut", "a"), t).unwrap();
        for i in 1..20 {
            let _ = lim.check(("shortcut", "a"), t + Duration::from_millis(i * 10));
        }
        assert_eq!(lim.check(("shortcut", "b"), t + Duration::from_millis(500)), Ok(()));
    }

    #[test]
    fn every_reason_fits_the_boards_40_bytes() {
        for r in REASONS {
            assert!(r.len() <= 40 && r.is_ascii(), "{r}");
        }
    }
}
```

- [ ] **Step 2: Run to see failures**: `cargo test -p bureau-core actions` → compile errors.

- [ ] **Step 3: Implement** (append to `actions.rs`, above the tests)

```rust
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::feed::Payload;
use crate::protocol::Message;

/// The standard reasons (PROTOCOL.md `action_result`), the only text the board is ever sent.
pub const REASONS: &[&str] = &[
    "unknown id",
    "not supported",
    "out of range",
    "too soon",
    "timed out",
    "not found",
    "permission denied",
    "not configured",
    "missing dependency",
    "no player",
    "player refused",
    "failed",
];

pub const RESULT_ID_MAX: usize = 64;
pub const SHORTCUT_GAP: Duration = Duration::from_secs(1);
pub const SHORTCUT_BURST: usize = 5;
pub const SHORTCUT_BURST_WINDOW: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Media,
    Shortcut,
    Light,
    Agent,
}

impl ActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Media => "media",
            Self::Shortcut => "shortcut",
            Self::Light => "light",
            Self::Agent => "agent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRequest {
    pub kind: ActionKind,
    pub id: String,
}

/// What the board asked for, or None when it isn't a request we answer (malformed, an `alert`
/// that needs no answer, or a kind we don't know). Nothing here is run: the id is only a name.
pub fn parse_action(data: &Map<String, Value>) -> Option<ActionRequest> {
    let kind = data.get("kind").and_then(Value::as_str)?;
    let id = match data.get("id") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => n.to_string(),
        Some(_) => return None,
    };
    let kind = match kind {
        "media" => ActionKind::Media,
        "shortcut" => ActionKind::Shortcut,
        "light" => ActionKind::Light,
        "agent" => ActionKind::Agent,
        "alert" => {
            tracing::info!("alert action {}", crate::text::printable(&id, 32));
            return None;
        }
        other => {
            tracing::warn!("unknown action kind {}", crate::text::printable(other, 32));
            return None;
        }
    };
    Some(ActionRequest { kind, id })
}

/// PROTOCOL.md `action_result`. None for an id longer than the board ever sends: not echoed.
pub fn action_result(req: &ActionRequest, outcome: Result<(), ActionError>) -> Option<Message> {
    if req.id.chars().count() > RESULT_ID_MAX {
        return None;
    }
    let mut data = Map::new();
    data.insert("id".into(), req.id.clone().into());
    data.insert("kind".into(), req.kind.as_str().into());
    data.insert("ok".into(), outcome.is_ok().into());
    if let Err(e) = outcome {
        data.insert("error".into(), e.0.into());
    }
    Some(Message::new("action_result", data))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaAction {
    Control(MediaCommand),
    Seek(u32),
    Volume(u32),
}

/// `play_pause`, `next`, `prev`, `seek:<0-999999>`, `volume:<0-999999>`, ASCII digits only.
pub fn parse_media_id(id: &str) -> Result<MediaAction, ActionError> {
    match id {
        "play_pause" => return Ok(MediaAction::Control(MediaCommand::PlayPause)),
        "next" => return Ok(MediaAction::Control(MediaCommand::Next)),
        "prev" => return Ok(MediaAction::Control(MediaCommand::Prev)),
        _ => {}
    }
    let unknown = ActionError::new("unknown id");
    let (verb, digits) = id.split_once(':').ok_or(unknown)?;
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(unknown);
    }
    let value: u32 = digits.parse().map_err(|_| unknown)?;
    match verb {
        "seek" => Ok(MediaAction::Seek(value)),
        "volume" => Ok(MediaAction::Volume(value)),
        _ => Err(unknown),
    }
}

/// The checks that come before touching the player, against the last `media` message sent.
pub fn check_media(action: MediaAction, now: &Payload) -> Result<(), ActionError> {
    let truthy = |k: &str| now.get(k).and_then(Value::as_bool) == Some(true);
    match action {
        MediaAction::Control(_) => Ok(()),
        MediaAction::Seek(to) => {
            let duration = now.get("duration_s").and_then(Value::as_i64).filter(|d| *d > 0);
            let Some(duration) = duration.filter(|_| truthy("can_seek")) else {
                return Err(ActionError::new("not supported"));
            };
            if i64::from(to) > duration { Err(ActionError::new("out of range")) } else { Ok(()) }
        }
        MediaAction::Volume(percent) => {
            if !truthy("can_volume") {
                Err(ActionError::new("not supported"))
            } else if percent > 100 {
                Err(ActionError::new("out of range"))
            } else {
                Ok(())
            }
        }
    }
}

/// One launch per control per second, and five launches in ten seconds, all controls together:
/// a real tap needs no more, something cycling through every id is no person.
#[derive(Default)]
pub struct RateLimiter {
    last: HashMap<(String, String), Instant>,
    launches: VecDeque<Instant>,
}

impl RateLimiter {
    /// Ok records the launch; Err("too soon") records nothing.
    pub fn check(&mut self, key: (&str, &str), now: Instant) -> Result<(), ActionError> {
        while self.launches.front().is_some_and(|t| now.duration_since(*t) >= SHORTCUT_BURST_WINDOW) {
            self.launches.pop_front();
        }
        let key = (key.0.to_owned(), key.1.to_owned());
        let too_soon_for_this = self.last.get(&key).is_some_and(|t| now.duration_since(*t) < SHORTCUT_GAP);
        if too_soon_for_this || self.launches.len() >= SHORTCUT_BURST {
            return Err(ActionError::new("too soon"));
        }
        self.last.insert(key, now);
        self.launches.push_back(now);
        Ok(())
    }
}
```

`ActionError` derives `Copy` and `PartialEq` already (Task 11), which the `unknown` reuse and the `assert_eq!`s need. `crate::text::printable` is M0's (`text.rs`). In `tests`, `use crate::feed::Payload` is `Map<String, Value>`.

- [ ] **Step 4: Run**: `cargo test -p bureau-core actions` → 11 passed. Then `cargo clippy --workspace --all-targets -- -D warnings`.

- [ ] **Step 5: Commit**

```bash
git add companion-rs/crates/bureau-core
git commit -m "bureau-core: action parsing, action_result, media checks and the launch rate limit"
```

---

### Task 16: Shortcut kinds without the OS: key combos, URLs, the runner trait

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/keys.rs`, `companion-rs/crates/bureau-providers/src/shortcut.rs`
- Modify: `companion-rs/crates/bureau-providers/src/lib.rs`

Port of `parse_windows_combo` and `BaseShortcutRunner.run`. Everything is pure or goes through a trait, so it is tested on Linux with a recording fake.

- [ ] **Step 1: Tests first**

`keys.rs` (bottom):

```rust
#[cfg(test)]
mod tests {
    use super::*;

    /// A US keyboard for the characters that aren't letters or digits.
    fn us(c: char) -> Option<u8> {
        match c {
            '-' => Some(0xBD),
            '=' => Some(0xBB),
            '+' => Some(0xBB),
            ',' => Some(0xBC),
            _ => None,
        }
    }

    fn vks(s: &str) -> Result<Vec<u8>, ActionError> {
        parse_combo(s, &us)
    }

    #[test]
    fn letters_digits_and_named_keys() {
        assert_eq!(vks("ctrl+shift+m"), Ok(vec![0x11, 0x10, b'M']));
        assert_eq!(vks("CTRL + Alt + 5"), Ok(vec![0x11, 0x12, b'5']));
        assert_eq!(vks("win+d"), Ok(vec![0x5B, b'D']));
        assert_eq!(vks("f24"), Ok(vec![0x87]));
        assert_eq!(vks("f1"), Ok(vec![0x70]));
        assert_eq!(vks("media_play_pause"), Ok(vec![0xB3]));
        assert_eq!(vks("esc"), vks("escape"));
        assert_eq!(vks("return"), vks("enter"));
    }

    #[test]
    fn punctuation_goes_through_the_keyboard_layout() {
        assert_eq!(vks("ctrl+plus"), Ok(vec![0x11, 0xBB]));
        assert_eq!(vks("ctrl+minus"), Ok(vec![0x11, 0xBD]));
        assert_eq!(vks("ctrl+,"), Ok(vec![0x11, 0xBC]));
        assert_eq!(vks("ctrl+;"), Err(ActionError::new("not configured")), "the layout has no such key");
    }

    #[test]
    fn nonsense_is_not_configured() {
        for bad in ["", "   ", "+", "ctrl+", "ctrl++m", "ctrl+nonsense", "ctrl+ab"] {
            assert_eq!(vks(bad), Err(ActionError::new("not configured")), "{bad:?}");
        }
    }

    #[test]
    fn at_most_8_keys() {
        assert!(vks("a+b+c+d+e+f+g+h").is_ok());
        assert_eq!(vks("a+b+c+d+e+f+g+h+i"), Err(ActionError::new("not configured")));
    }

    #[test]
    fn keys_go_down_in_order_and_up_in_reverse() {
        let ev = key_events(&[0x11, 0x10, b'M']);
        let shape: Vec<(u8, bool)> = ev.iter().map(|e| (e.vk, e.up)).collect();
        assert_eq!(shape, [(0x11, false), (0x10, false), (b'M', false), (b'M', true), (0x10, true), (0x11, true)]);
    }

    #[test]
    fn navigation_keys_are_sent_as_extended() {
        let ev = key_events(&[0x25, b'A']);
        assert!(ev[0].extended && !ev[1].extended);
        assert!(is_extended(0x5B) && is_extended(0xAF) && !is_extended(0x11));
    }
}
```

`shortcut.rs` (bottom):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::shortcuts::{Shortcut, ShortcutKind};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<String>>,
    }
    impl ShortcutRunner for Fake {
        fn vk_for_char(&self, c: char) -> Option<u8> {
            (c == '-').then_some(0xBD)
        }
        fn send_keys(&self, vks: &[u8]) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("keys {vks:?}"));
            Ok(())
        }
        fn open_url(&self, url: &str) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("url {url}"));
            Ok(())
        }
        fn open_app(&self, app: &str) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("app {app}"));
            Ok(())
        }
        fn run_command(&self, line: &str) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("command {line}"));
            Ok(())
        }
        fn lock(&self) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push("lock".into());
            Ok(())
        }
    }

    fn sc(kind: ShortcutKind, target: &str) -> Shortcut {
        Shortcut { id: "x".into(), label: "X".into(), kind, target: target.into(), icon: String::new() }
    }

    fn run(kind: ShortcutKind, target: &str) -> (Result<(), ActionError>, Vec<String>) {
        let f = Fake::default();
        let r = f.run(&sc(kind, target));
        (r, f.calls.lock().unwrap().clone())
    }

    #[test]
    fn each_kind_reaches_its_primitive() {
        assert_eq!(run(ShortcutKind::Lock, "").1, ["lock"]);
        assert_eq!(run(ShortcutKind::App, "notepad").1, ["app notepad"]);
        assert_eq!(run(ShortcutKind::Command, "code --new-window").1, ["command code --new-window"]);
        assert_eq!(run(ShortcutKind::Keys, "ctrl+m").1, ["keys [17, 77]"]);
        assert_eq!(run(ShortcutKind::Url, "https://example.com/a?b=c").1, ["url https://example.com/a?b=c"]);
    }

    #[test]
    fn urls_are_http_or_https_only_and_plain() {
        for bad in ["", "ftp://x", "file:///c:/windows/system32/calc.exe", "javascript:alert(1)", "https://a\nb", "example.com"] {
            let (r, calls) = run(ShortcutKind::Url, bad);
            assert_eq!(r, Err(ActionError::new("not configured")), "{bad:?}");
            assert!(calls.is_empty());
        }
        assert!(run(ShortcutKind::Url, "HTTPS://Example.com").0.is_ok());
        assert!(run(ShortcutKind::Url, &format!("https://x.com/{}", "a".repeat(2100))).0.is_err(), "too long");
    }

    #[test]
    fn an_empty_command_or_app_is_not_configured() {
        for kind in [ShortcutKind::Command, ShortcutKind::App] {
            for bad in ["", "   ", "a\u{0}b", "a\nb"] {
                let (r, calls) = run(kind, bad);
                assert_eq!(r, Err(ActionError::new("not configured")), "{kind:?} {bad:?}");
                assert!(calls.is_empty());
            }
        }
    }

    #[test]
    fn an_unknown_kind_is_not_supported() {
        assert_eq!(run(ShortcutKind::Unknown, "x").0, Err(ActionError::new("not supported")));
    }

    #[test]
    fn a_bad_combo_sends_nothing() {
        let (r, calls) = run(ShortcutKind::Keys, "ctrl+nonsense");
        assert_eq!(r, Err(ActionError::new("not configured")));
        assert!(calls.is_empty());
    }

    #[test]
    fn the_runner_advertises_shortcuts() {
        assert_eq!(Fake::default().capabilities(), vec!["shortcuts"]);
    }
}
```

- [ ] **Step 2: Run to see them fail**: `cargo test -p bureau-providers keys shortcut` → compile errors.

- [ ] **Step 3: `keys.rs`** (above its tests)

```rust
//! Key combos like `ctrl+shift+m` as Windows virtual-key codes, and the order they are pressed
//! in. Pure: the keyboard layout is a closure, so this runs anywhere.

use bureau_core::actions::ActionError;

pub const MAX_KEYS: usize = 8;

fn not_configured() -> ActionError {
    ActionError::new("not configured")
}

/// Named keys (pynput's names, so a config works on every OS) to VK_* codes.
fn named(part: &str) -> Option<u8> {
    Some(match part {
        "backspace" => 0x08,
        "tab" => 0x09,
        "enter" | "return" => 0x0D,
        "shift" => 0x10,
        "shift_l" => 0xA0,
        "shift_r" => 0xA1,
        "ctrl" | "control" => 0x11,
        "ctrl_l" => 0xA2,
        "ctrl_r" => 0xA3,
        "alt" | "option" => 0x12,
        "alt_l" => 0xA4,
        "alt_r" | "alt_gr" => 0xA5,
        "pause" => 0x13,
        "caps_lock" => 0x14,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "page_up" => 0x21,
        "page_down" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "print_screen" => 0x2C,
        "insert" => 0x2D,
        "delete" => 0x2E,
        "win" | "cmd" | "super" | "command" | "cmd_l" | "win_l" => 0x5B,
        "cmd_r" | "win_r" => 0x5C,
        "menu" => 0x5D,
        "num_lock" => 0x90,
        "scroll_lock" => 0x91,
        "media_volume_mute" => 0xAD,
        "media_volume_down" => 0xAE,
        "media_volume_up" => 0xAF,
        "media_next" => 0xB0,
        "media_previous" => 0xB1,
        "media_stop" => 0xB2,
        "media_play_pause" => 0xB3,
        f if f.starts_with('f') => {
            let n: u8 = f[1..].parse().ok().filter(|n| (1..=24).contains(n))?;
            0x6F + n
        }
        _ => return None,
    })
}

pub fn is_extended(vk: u8) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2C | 0x2D | 0x2E | 0x5B | 0x5C | 0x5D | 0xA3 | 0xA5 | 0xAD..=0xB3)
}

/// `layout` answers for characters that aren't letters or digits (Windows: `VkKeyScanW`).
pub fn parse_combo(combo: &str, layout: &dyn Fn(char) -> Option<u8>) -> Result<Vec<u8>, ActionError> {
    let raw = combo.trim();
    if raw.is_empty() {
        return Err(not_configured());
    }
    let mut vks = Vec::new();
    for part in raw.to_lowercase().split('+') {
        let part = part.trim();
        if part.is_empty() {
            return Err(not_configured());
        }
        if let Some(vk) = named(part) {
            vks.push(vk);
            continue;
        }
        let alias = match part {
            "plus" => "+",
            "minus" => "-",
            "equal" | "equals" => "=",
            other => other,
        };
        let mut chars = alias.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return Err(not_configured()) };
        vks.push(match c {
            'a'..='z' => c.to_ascii_uppercase() as u8,
            '0'..='9' => c as u8,
            _ => layout(c).ok_or_else(not_configured)?,
        });
    }
    if vks.len() > MAX_KEYS {
        return Err(not_configured());
    }
    Ok(vks)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub vk: u8,
    pub up: bool,
    pub extended: bool,
}

/// Everything down in the order given, then everything up in reverse.
pub fn key_events(vks: &[u8]) -> Vec<KeyEvent> {
    let ev = |vk: u8, up: bool| KeyEvent { vk, up, extended: is_extended(vk) };
    vks.iter().map(|&v| ev(v, false)).chain(vks.iter().rev().map(|&v| ev(v, true))).collect()
}
```

The two `+` tests: `"ctrl++m"` splits into `["ctrl","","m"]` (an empty part: error), and `"+"` into `["",""]` (error). `"ctrl+plus"` goes through the alias. Note Python allowed any count of keys; the cap of 8 is new (a combo has no use for more, and `SendInput` is given an array whose size the config controls).

- [ ] **Step 4: `shortcut.rs`** (above its tests; add `pub mod keys; pub mod shortcut;` to `lib.rs`)

```rust
//! Running a shortcut: what each kind does, with the OS reduced to five primitives.

use bureau_core::actions::ActionError;
use bureau_core::shortcuts::{Shortcut, ShortcutKind};

use crate::keys::parse_combo;

const MAX_URL: usize = 2048;

fn not_configured() -> ActionError {
    ActionError::new("not configured")
}

/// No control characters (a newline in a command line or URL is never meant), not empty.
fn plain(text: &str) -> Result<&str, ActionError> {
    let t = text.trim();
    if t.is_empty() || t.chars().any(char::is_control) { Err(not_configured()) } else { Ok(t) }
}

fn check_url(target: &str) -> Result<&str, ActionError> {
    let url = plain(target)?;
    let lower = url.to_ascii_lowercase();
    if url.len() > MAX_URL || !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err(not_configured());
    }
    Ok(url)
}

/// `run` only means the shortcut started (the browser was asked, the process was created): the
/// board says "Started", never "Done". Nothing here goes through a shell.
pub trait ShortcutRunner: Send + Sync + 'static {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["shortcuts"]
    }
    /// The virtual-key code for a character that is no letter or digit, on the current layout.
    fn vk_for_char(&self, c: char) -> Option<u8>;
    fn send_keys(&self, vks: &[u8]) -> Result<(), ActionError>;
    fn open_url(&self, url: &str) -> Result<(), ActionError>;
    fn open_app(&self, app: &str) -> Result<(), ActionError>;
    fn run_command(&self, line: &str) -> Result<(), ActionError>;
    fn lock(&self) -> Result<(), ActionError>;

    fn run(&self, s: &Shortcut) -> Result<(), ActionError> {
        // The target can hold a token (a URL with a key, a command line): never logged here.
        tracing::info!("shortcut {} ({:?})", bureau_core::text::printable(&s.id, 32), s.kind);
        match s.kind {
            ShortcutKind::Url => self.open_url(check_url(&s.target)?),
            ShortcutKind::Keys => {
                let vks = parse_combo(&s.target, &|c| self.vk_for_char(c))?;
                self.send_keys(&vks)
            }
            ShortcutKind::Command => self.run_command(plain(&s.target)?),
            ShortcutKind::App => self.open_app(plain(&s.target)?),
            ShortcutKind::Lock => self.lock(),
            ShortcutKind::Unknown => Err(ActionError::new("not supported")),
        }
    }
}
```

Python's `url` kind accepted any scheme through `webbrowser.open`; a `file:` or `ms-msdt:` URL there was a launcher for anything. `url` is now http(s) only; other schemes belong to `app` (`spotify:`, `ms-settings:`), which is what the sample config already uses. State this in the M1 notes of `docs/ENGINEERING_STATUS.md` when stage B lands.

- [ ] **Step 5: Run**: `cargo test -p bureau-providers keys shortcut` → 11 passed.

- [ ] **Step 6: Commit**

```bash
git add companion-rs/crates/bureau-providers
git commit -m "bureau-providers: key combos, URL and command checks, the ShortcutRunner trait"
```

---

### Task 17: The Windows shortcut runner (SendInput, ShellExecuteEx, CreateProcess, LockWorkStation)

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/windows/shortcuts.rs`
- Modify: `windows/mod.rs` (`pub mod shortcuts;`), `lib.rs` (`system_shortcuts()`), `bureau-providers/Cargo.toml` (windows features)

Windows crate features to add if Task 1's list lacks them: `Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_Shell`, `Win32_System_Threading`, `Win32_Security`, `Win32_System_Shutdown`, `Win32_UI_WindowsAndMessaging`.

No keyboard hook anywhere (Trend Micro's lesson): `SendInput` only.

- [ ] **Step 1: Tests first** (bottom of `windows/shortcuts.rs`; they run on this PC)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use bureau_core::shortcuts::{Shortcut, ShortcutKind};

    fn sc(kind: ShortcutKind, target: &str) -> Shortcut {
        Shortcut { id: "t".into(), label: "t".into(), kind, target: target.into(), icon: String::new() }
    }

    #[test]
    fn the_layout_knows_punctuation_and_not_nonsense() {
        let r = WindowsShortcuts;
        assert!(r.vk_for_char('-').is_some());
        assert!(r.vk_for_char('\u{10FFFF}').is_none(), "outside the BMP: no key");
    }

    /// F24 is bound to nothing, so pressing it is harmless wherever the focus is.
    #[test]
    fn sends_a_harmless_key() {
        assert_eq!(WindowsShortcuts.run(&sc(ShortcutKind::Keys, "f24")), Ok(()));
    }

    #[test]
    fn starts_a_program_without_a_shell_and_without_waiting() {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let line = format!("\"{system}\\System32\\whoami.exe\" /?");
        assert_eq!(WindowsShortcuts.run(&sc(ShortcutKind::Command, &line)), Ok(()));
    }

    #[test]
    fn a_missing_program_is_not_found_not_a_dialog() {
        let r = WindowsShortcuts.run(&sc(ShortcutKind::Command, r"C:\definitely\not\here.exe"));
        assert_eq!(r, Err(ActionError::new("not found")));
        let r = WindowsShortcuts.run(&sc(ShortcutKind::App, "definitely-not-an-app-xyz"));
        assert_eq!(r, Err(ActionError::new("not found")));
    }

    #[test]
    fn shell_characters_in_an_app_name_are_just_characters() {
        // Python fell back to `cmd /c start` where `&` would have run a second command.
        let r = WindowsShortcuts.run(&sc(ShortcutKind::App, "nothing & calc.exe"));
        assert_eq!(r, Err(ActionError::new("not found")));
    }
}
```

Locking the screen is not unit-tested (it would lock the test machine); checkpoint B does it by hand.

- [ ] **Step 2: Run to see it fail**: `scripts/win-test.sh bureau-providers` → compile error.

- [ ] **Step 3: Write the runner**

```rust
//! Shortcuts through the Windows API. No `cmd.exe`, no keyboard hook.

use std::mem::size_of;

use bureau_core::actions::ActionError;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VkKeyScanW,
};
use windows::Win32::UI::Shell::{SEE_MASK_FLAG_NO_UI, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, PWSTR, w};

use crate::keys::key_events;
use crate::shortcut::ShortcutRunner;

pub struct WindowsShortcuts;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn missing(code: u32) -> bool {
    code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0
}

/// `ShellExecuteExW` with "open": a path, a registered name ("notepad"), a URL, or a scheme
/// ("spotify:", "ms-settings:"). `SEE_MASK_FLAG_NO_UI` keeps Windows from popping its own error box.
fn shell_open(target: &str) -> Result<(), ActionError> {
    let file = wide(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised and `file` outlives the call.
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(()),
        Err(_) => {
            // SAFETY: reads this thread's last error.
            let code = unsafe { GetLastError() }.0;
            Err(ActionError::new(if missing(code) { "not found" } else { "failed" }))
        }
    }
}

impl ShortcutRunner for WindowsShortcuts {
    fn vk_for_char(&self, c: char) -> Option<u8> {
        let mut units = [0u16; 2];
        if c.encode_utf16(&mut units).len() != 1 {
            return None;
        }
        // SAFETY: plain lookup in the current keyboard layout.
        let scanned = unsafe { VkKeyScanW(units[0]) };
        (scanned != -1 && (scanned & 0xFF) != 0xFF).then_some((scanned & 0xFF) as u8)
    }

    fn send_keys(&self, vks: &[u8]) -> Result<(), ActionError> {
        let inputs: Vec<INPUT> = key_events(vks)
            .into_iter()
            .map(|e| {
                let mut flags = KEYBD_EVENT_FLAGS(0);
                if e.up {
                    flags |= KEYEVENTF_KEYUP;
                }
                if e.extended {
                    flags |= KEYEVENTF_EXTENDEDKEY;
                }
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT { wVk: VIRTUAL_KEY(u16::from(e.vk)), dwFlags: flags, ..Default::default() },
                    },
                }
            })
            .collect();
        // SAFETY: a slice of fully initialised INPUTs and their real size.
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() { Ok(()) } else { Err(ActionError::new("permission denied")) }
    }

    fn open_url(&self, url: &str) -> Result<(), ActionError> {
        shell_open(url)
    }

    fn open_app(&self, app: &str) -> Result<(), ActionError> {
        shell_open(app)
    }

    /// The line is handed to CreateProcess whole (no `cmd.exe`, nothing re-parses `&` or `|`);
    /// the program is the line's first word, found as Windows finds it.
    fn run_command(&self, line: &str) -> Result<(), ActionError> {
        let mut command = wide(line); // CreateProcessW may write into this buffer
        let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: a mutable NUL-terminated line, initialised structs, handles closed below.
        let started = unsafe {
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_NEW_PROCESS_GROUP,
                None,
                PCWSTR::null(),
                &startup,
                &mut process,
            )
        };
        match started {
            Ok(()) => {
                // SAFETY: the two handles CreateProcess just gave us; we don't wait for the process.
                unsafe {
                    let _ = CloseHandle(process.hThread);
                    let _ = CloseHandle(process.hProcess);
                }
                Ok(())
            }
            Err(_) => {
                // SAFETY: reads this thread's last error.
                let code = unsafe { GetLastError() }.0;
                Err(ActionError::new(if missing(code) { "not found" } else { "failed" }))
            }
        }
    }

    fn lock(&self) -> Result<(), ActionError> {
        // SAFETY: no arguments.
        unsafe { LockWorkStation() }.map_err(|_| ActionError::new("permission denied"))
    }
}
```

`lib.rs`:

```rust
/// This OS's shortcut runner (M1: Windows).
pub fn system_shortcuts() -> Option<std::sync::Arc<dyn shortcut::ShortcutRunner>> {
    #[cfg(windows)]
    {
        Some(std::sync::Arc::new(windows::shortcuts::WindowsShortcuts))
    }
    #[cfg(not(windows))]
    {
        None
    }
}
```

- [ ] **Step 4: Build and run on Windows**

```bash
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
scripts/win-test.sh bureau-providers
```

On Windows run the test exe: all five tests pass, and no Notepad, calculator or error box appears. If `CreateProcessW` reports a code other than file/path not found for a missing exe (for example `ERROR_BAD_EXE_FORMAT`), the mapping is fine ("failed"); if the missing-program test fails only for that reason, print `GetLastError()` once, add the code to `missing`, and note it in the commit message.

- [ ] **Step 5: Commit**

```bash
git add companion-rs/crates/bureau-providers
git commit -m "bureau-providers: Windows shortcut runner (SendInput, ShellExecuteEx, CreateProcess, LockWorkStation)"
```

---

### Task 18: The dispatcher, wired into the session, an in-process action test, and checkpoint B

**Files:**
- Create: `companion-rs/crates/bureau-providers/src/dispatch.rs`, `companion-rs/crates/bureau-providers/tests/action_session.rs`
- Modify: `handler.rs`, `lib.rs`, `bureau-cli/src/assemble.rs`, `bureau-cli/src/run.rs` (nothing new: `Parts` carries the config message)

- [ ] **Step 1: Tests first** (`dispatch.rs`, bottom)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{MediaProvider, NowPlaying};
    use bureau_core::actions::MediaCommand;
    use bureau_core::shortcuts::ShortcutKind;
    use serde_json::json;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Runner {
        ran: Mutex<Vec<String>>,
        fail: Option<ActionError>,
        slow: bool,
    }
    impl ShortcutRunner for Runner {
        fn vk_for_char(&self, _c: char) -> Option<u8> {
            None
        }
        fn send_keys(&self, _v: &[u8]) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_url(&self, _u: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_app(&self, a: &str) -> Result<(), ActionError> {
            if self.slow {
                std::thread::sleep(Duration::from_millis(400));
            }
            self.ran.lock().unwrap().push(a.into());
            self.fail.map_or(Ok(()), Err)
        }
        fn run_command(&self, _l: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn lock(&self) -> Result<(), ActionError> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct Player {
        calls: Mutex<Vec<String>>,
    }
    impl MediaProvider for Player {
        fn capabilities(&self) -> Vec<&'static str> {
            vec!["media"]
        }
        fn now_playing(&self) -> NowPlaying {
            NowPlaying::default()
        }
        fn control(&self, c: MediaCommand) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("{c:?}"));
            Ok(())
        }
        fn seek(&self, s: u32) -> Result<(), ActionError> {
            self.calls.lock().unwrap().push(format!("seek {s}"));
            Ok(())
        }
    }

    fn app(id: &str, target: &str) -> Shortcut {
        Shortcut { id: id.into(), label: id.into(), kind: ShortcutKind::App, target: target.into(), icon: String::new() }
    }

    fn dispatcher(runner: Runner, player: Option<Arc<Player>>, state: MediaState) -> Dispatcher {
        let media = player.map(|p| p as Arc<dyn MediaProvider>);
        Dispatcher::new(vec![app("notes", "notepad"), app("calc", "calc")], Arc::new(runner), media, state, None)
            .with_timeout(Duration::from_millis(200))
    }

    fn req(kind: ActionKind, id: &str) -> ActionRequest {
        ActionRequest { kind, id: id.into() }
    }

    fn result(m: Option<Message>) -> serde_json::Value {
        serde_json::Value::Object(m.expect("a result").data)
    }

    #[tokio::test]
    async fn a_shortcut_by_id_runs_and_says_started() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(r, json!({"id": "notes", "kind": "shortcut", "ok": true}));
    }

    #[tokio::test]
    async fn an_id_that_is_not_configured_runs_nothing() {
        let runner = Arc::new(Runner::default());
        let d = Dispatcher::new(vec![app("notes", "notepad")], runner.clone(), None, MediaState::default(), None);
        let r = result(d.handle(req(ActionKind::Shortcut, "notepad")).await);
        assert_eq!(r["ok"], json!(false));
        assert_eq!(r["error"], json!("unknown id"));
        assert!(runner.ran.lock().unwrap().is_empty(), "the board names ids, never programs");
    }

    #[tokio::test]
    async fn a_failure_is_reported_with_its_reason_not_its_text() {
        let runner = Runner { fail: Some(ActionError::new("not found")), ..Runner::default() };
        let d = dispatcher(runner, None, MediaState::default());
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!((r["ok"].clone(), r["error"].clone()), (json!(false), json!("not found")));
    }

    #[tokio::test]
    async fn a_second_tap_within_a_second_is_too_soon() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        assert_eq!(result(d.handle(req(ActionKind::Shortcut, "notes")).await)["ok"], json!(true));
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(r["error"], json!("too soon"));
        assert_eq!(result(d.handle(req(ActionKind::Shortcut, "calc")).await)["ok"], json!(true));
    }

    #[tokio::test]
    async fn a_launch_that_hangs_times_out_without_blocking_the_caller() {
        let runner = Runner { slow: true, ..Runner::default() };
        let d = dispatcher(runner, None, MediaState::default());
        let started = std::time::Instant::now();
        let r = result(d.handle(req(ActionKind::Shortcut, "notes")).await);
        assert_eq!(r["error"], json!("timed out"));
        assert!(started.elapsed() < Duration::from_millis(350));
    }

    #[tokio::test]
    async fn media_controls_reach_the_player() {
        let player = Arc::new(Player::default());
        let d = dispatcher(Runner::default(), Some(player.clone()), MediaState::default());
        assert_eq!(result(d.handle(req(ActionKind::Media, "next")).await)["ok"], json!(true));
        assert_eq!(player.calls.lock().unwrap().as_slice(), ["Next"]);
    }

    #[tokio::test]
    async fn a_seek_is_checked_against_the_last_media_message() {
        let player = Arc::new(Player::default());
        let state = MediaState::default();
        let d = dispatcher(Runner::default(), Some(player.clone()), state.clone());
        assert_eq!(result(d.handle(req(ActionKind::Media, "seek:30")).await)["error"], json!("not supported"));
        state.set_for_test(json!({"duration_s": 100, "can_seek": true}));
        assert_eq!(result(d.handle(req(ActionKind::Media, "seek:101")).await)["error"], json!("out of range"));
        assert_eq!(result(d.handle(req(ActionKind::Media, "seek:30")).await)["ok"], json!(true));
        assert_eq!(player.calls.lock().unwrap().as_slice(), ["seek 30"]);
    }

    #[tokio::test]
    async fn media_with_no_provider_is_not_supported() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        assert_eq!(result(d.handle(req(ActionKind::Media, "next")).await)["error"], json!("not supported"));
    }

    #[tokio::test]
    async fn lights_and_agents_are_not_supported_until_stage_d() {
        let d = dispatcher(Runner::default(), None, MediaState::default());
        for kind in [ActionKind::Light, ActionKind::Agent] {
            assert_eq!(result(d.handle(req(kind, "x")).await)["error"], json!("not supported"));
        }
    }
}
```

`MediaState::set_for_test` is a `#[cfg(test)]`-less helper so the integration test can use it too: add to `media.rs` next to `set`:

```rust
    /// For tests of what depends on the last media message.
    pub fn set_for_test(&self, v: serde_json::Value) {
        if let Some(map) = v.as_object() {
            self.set(map);
        }
    }
```

- [ ] **Step 2: Run to see failures**: `cargo test -p bureau-providers dispatch` → compile error.

- [ ] **Step 3: `dispatch.rs`** (above its tests; `pub mod dispatch;` in `lib.rs`)

```rust
//! Carrying out what the board asked for, and the answer it gets back (app.py `_act`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bureau_core::actions::{
    ActionError, ActionKind, ActionRequest, MediaAction, RateLimiter, action_result, check_media, parse_media_id,
};
use bureau_core::feed::Refresher;
use bureau_core::protocol::Message;
use bureau_core::shortcuts::Shortcut;
use bureau_core::text::printable;

use crate::media::{MediaProvider, MediaState};
use crate::shortcut::ShortcutRunner;

pub const ACTION_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Dispatcher {
    shortcuts: Vec<Shortcut>,
    runner: Arc<dyn ShortcutRunner>,
    media: Option<Arc<dyn MediaProvider>>,
    media_state: MediaState,
    media_refresh: Option<Refresher>,
    limiter: Mutex<RateLimiter>,
    timeout: Duration,
}

impl Dispatcher {
    pub fn new(
        shortcuts: Vec<Shortcut>,
        runner: Arc<dyn ShortcutRunner>,
        media: Option<Arc<dyn MediaProvider>>,
        media_state: MediaState,
        media_refresh: Option<Refresher>,
    ) -> Self {
        Self {
            shortcuts,
            runner,
            media,
            media_state,
            media_refresh,
            limiter: Mutex::new(RateLimiter::default()),
            timeout: ACTION_TIMEOUT,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The `action_result` to send (None for an id the board never sends).
    pub async fn handle(&self, req: ActionRequest) -> Option<Message> {
        let outcome = self.act(&req).await;
        if let Err(e) = &outcome {
            tracing::warn!("{} action {} failed: {}", req.kind.as_str(), printable(&req.id, 32), e);
        }
        action_result(&req, outcome)
    }

    async fn act(&self, req: &ActionRequest) -> Result<(), ActionError> {
        match req.kind {
            ActionKind::Media => self.media(&req.id).await,
            ActionKind::Shortcut => self.shortcut(&req.id).await,
            // Stage D gives these their own owners (lights, the Claude tracker).
            ActionKind::Light | ActionKind::Agent => Err(ActionError::new("not supported")),
        }
    }

    /// Runs blocking OS work on its own thread, with a time limit; the thread is left to finish.
    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T, ActionError> + Send + 'static,
    ) -> Result<T, ActionError> {
        match tokio::time::timeout(self.timeout, tokio::task::spawn_blocking(work)).await {
            Err(_) => Err(ActionError::new("timed out")),
            Ok(Err(_)) => Err(ActionError::new("failed")), // the work panicked
            Ok(Ok(result)) => result,
        }
    }

    async fn shortcut(&self, id: &str) -> Result<(), ActionError> {
        let found = self.shortcuts.iter().find(|s| s.id == id).cloned();
        let shortcut = found.ok_or_else(|| {
            tracing::warn!("board asked for unknown shortcut {}", printable(id, 32));
            ActionError::new("unknown id")
        })?;
        self.limiter.lock().map_err(|_| ActionError::new("failed"))?.check(("shortcut", id), Instant::now())?;
        let runner = self.runner.clone();
        self.blocking(move || runner.run(&shortcut)).await
    }

    async fn media(&self, id: &str) -> Result<(), ActionError> {
        let action = parse_media_id(id)?;
        let provider = self.media.clone().ok_or(ActionError::new("not supported"))?;
        check_media(action, &self.media_state.snapshot())?;
        let result = self
            .blocking(move || match action {
                MediaAction::Control(c) => provider.control(c),
                MediaAction::Seek(to) => provider.seek(to),
                MediaAction::Volume(p) => provider.set_volume(p),
            })
            .await;
        if let Some(refresh) = &self.media_refresh {
            refresh.refresh(); // the board should see the change now, not at the next heartbeat
        }
        result
    }
}
```

- [ ] **Step 4: Wire it into the handler.** In `handler.rs` add a test and the code. Test (inside its `tests`):

```rust
    #[tokio::test]
    async fn an_action_is_answered_on_the_outgoing_channel() {
        use crate::dispatch::Dispatcher;
        use crate::media::MediaState;
        let runner = std::sync::Arc::new(crate::shortcut::tests_support::NoopRunner);
        let d = Dispatcher::new(vec![], runner, None, MediaState::default(), None);
        let h = CompanionHandler::new(CoverSignal::new()).with_dispatcher(std::sync::Arc::new(d));
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        h.handle(msg("action", json!({"kind": "shortcut", "id": "nope"})), tx);
        let Outgoing::Json(reply) = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await.unwrap().unwrap()
        else {
            panic!("a JSON reply")
        };
        assert_eq!(reply.kind, "action_result");
        assert_eq!(reply.data["error"], json!("unknown id"));
    }

    #[tokio::test]
    async fn an_alert_or_a_malformed_action_gets_no_reply() {
        let h = CompanionHandler::new(CoverSignal::new());
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        h.handle(msg("action", json!({"kind": "alert", "id": "dismiss"})), tx.clone());
        h.handle(msg("action", json!({"kind": 3})), tx);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(rx.try_recv().is_err());
    }
```

`tests_support::NoopRunner` is a tiny runner for tests in other modules; add to `shortcut.rs`:

```rust
/// A runner that does nothing, for tests of the code around it.
#[doc(hidden)]
pub mod tests_support {
    use super::*;
    pub struct NoopRunner;
    impl ShortcutRunner for NoopRunner {
        fn vk_for_char(&self, _c: char) -> Option<u8> {
            None
        }
        fn send_keys(&self, _v: &[u8]) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_url(&self, _u: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn open_app(&self, _a: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn run_command(&self, _l: &str) -> Result<(), ActionError> {
            Ok(())
        }
        fn lock(&self) -> Result<(), ActionError> {
            Ok(())
        }
    }
}
```

In `handler.rs` change the struct, constructor and `handle`:

```rust
use std::sync::Arc;

use bureau_core::actions::{ActionRequest, parse_action};

use crate::dispatch::Dispatcher;

pub struct CompanionHandler {
    signal: CoverSignal,
    diag_sink: Option<DiagSink>,
    dispatcher: Option<Arc<Dispatcher>>,
}
// new(): dispatcher: None.

    pub fn with_dispatcher(mut self, d: Arc<Dispatcher>) -> Self {
        self.dispatcher = Some(d);
        self
    }
```

and a new arm in `handle`:

```rust
            "action" => {
                let (Some(d), Some(req)) = (self.dispatcher.clone(), parse_action(&msg.data)) else { return };
                // `handle` must not block: the work and its answer go on their own task.
                tokio::spawn(async move {
                    if let Some(reply) = d.handle(req).await {
                        let _ = out.send(Outgoing::Json(reply)).await;
                    }
                });
            }
```

(rename the `_out` parameter to `out`; drop the unused `ActionRequest` import if the compiler says so).

- [ ] **Step 5: The in-process test of a tap over a session** (`bureau-providers/tests/action_session.rs`)

```rust
//! A tap on the board over a real session: config first, then the action's answer, and the
//! media feed is told to send now.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bureau_core::config::parse;
use bureau_core::cover::CoverSignal;
use bureau_core::feed::{FeedSet, spec};
use bureau_core::protocol::Message;
use bureau_core::session::{self, End, Extras};
use bureau_core::shortcuts::{config_message, shortcuts};
use bureau_providers::dispatch::Dispatcher;
use bureau_providers::handler::CompanionHandler;
use bureau_providers::media::{MediaFeed, MediaProvider, MediaState, NowPlaying};
use bureau_providers::shortcut::ShortcutRunner;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::io::duplex;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Ws;
use tokio_tungstenite::tungstenite::protocol::Role;

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);
impl ShortcutRunner for Recorder {
    fn vk_for_char(&self, _c: char) -> Option<u8> {
        None
    }
    fn send_keys(&self, _v: &[u8]) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn open_url(&self, _u: &str) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn open_app(&self, a: &str) -> Result<(), bureau_core::actions::ActionError> {
        self.0.lock().unwrap().push(a.into());
        Ok(())
    }
    fn run_command(&self, _l: &str) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
    fn lock(&self) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
}

struct Player;
impl MediaProvider for Player {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["media"]
    }
    fn now_playing(&self) -> NowPlaying {
        NowPlaying { playing: true, title: Some("S".into()), ..NowPlaying::default() }
    }
    fn control(&self, _c: bureau_core::actions::MediaCommand) -> Result<(), bureau_core::actions::ActionError> {
        Ok(())
    }
}

#[tokio::test]
async fn a_tap_runs_the_configured_shortcut_and_is_answered() {
    let cfg = parse("[[shortcuts]]\nid = \"notes\"\nlabel = \"Notes\"\nkind = \"app\"\ntarget = \"notepad\"\n").unwrap();
    let list = shortcuts(&cfg);
    let config = config_message(&list);
    let runner = Arc::new(Recorder::default());
    let player: Arc<dyn MediaProvider> = Arc::new(Player);
    let (state, signal) = (MediaState::default(), CoverSignal::new());
    let p = player.clone();
    let (s2, g2) = (state.clone(), signal.clone());
    let feeds = FeedSet::new(vec![spec(move || Box::new(MediaFeed::new(p.clone(), g2.clone(), s2.clone())))]);
    let dispatcher = Dispatcher::new(list, runner.clone(), Some(player), state, feeds.refresher("media"));
    let handler = CompanionHandler::new(signal).with_dispatcher(Arc::new(dispatcher));

    let (a, b) = duplex(1 << 20);
    let client = WebSocketStream::from_raw_socket(a, Role::Client, None).await;
    let mut board = WebSocketStream::from_raw_socket(b, Role::Server, None).await;
    let board_task = tokio::spawn(async move {
        board.next().await.unwrap().unwrap(); // hello
        board.send(Ws::text(json!({"v":1,"type":"welcome","data":{"firmware":"t"}}).to_string())).await.unwrap();
        let first = Message::decode(board.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(first.kind, "config", "config before anything else");
        assert_eq!(first.data["shortcuts"][0]["id"], json!("notes"));
        for id in ["notes", "evil.exe", "notes"] {
            let tap = json!({"v":1,"type":"action","data":{"kind":"shortcut","id":id}});
            board.send(Ws::text(tap.to_string())).await.unwrap();
        }
        let mut results = Vec::new();
        while results.len() < 3 {
            if let Ws::Text(t) = board.next().await.unwrap().unwrap() {
                let m = Message::decode(&t).unwrap();
                if m.kind == "action_result" {
                    results.push((m.data["id"].clone(), m.data["ok"].clone(), m.data.get("error").cloned()));
                }
            }
        }
        let _ = board.close(None).await;
        results
    });
    let hello = Message::new("hello", json!({}).as_object().unwrap().clone());
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        session::run(client, hello, "t", feeds, Extras { config: Some(config), handler: Arc::new(handler) }),
    )
    .await
    .expect("the session ended");
    let results = board_task.await.unwrap();
    assert_eq!(result.end, End::Closed);
    assert_eq!(results[0], (json!("notes"), json!(true), None));
    assert_eq!(results[1], (json!("evil.exe"), json!(false), Some(json!("unknown id"))));
    assert_eq!(results[2].2, Some(json!("too soon")), "a second tap within the second");
    assert_eq!(runner.0.lock().unwrap().as_slice(), ["notepad"], "only the configured shortcut ran, once");
}
```

- [ ] **Step 6: Assemble** (`bureau-cli/src/assemble.rs`: replace `assemble` so the config message and the dispatcher come from the config)

```rust
use bureau_core::shortcuts::{config_message, shortcuts};
use bureau_providers::dispatch::Dispatcher;
use bureau_providers::system_shortcuts;

pub fn assemble(cfg: &Config) -> Parts {
    let signal = CoverSignal::new();
    let state = MediaState::default();
    let media = system_media();
    let mut specs = vec![spec(|| Box::new(StatsFeed::new(system_stats_sources())))];
    if let Some(media) = media.clone() {
        let (signal, state) = (signal.clone(), state.clone());
        specs.push(spec(move || Box::new(MediaFeed::new(media.clone(), signal.clone(), state.clone()))));
    }
    let feeds = FeedSet::new(specs);

    let list = shortcuts(cfg);
    let mut handler = CompanionHandler::new(signal);
    let mut config = None;
    if let Some(runner) = system_shortcuts() {
        config = Some(config_message(&list));
        let dispatcher = Dispatcher::new(list, runner, media, state, feeds.refresher("media"));
        handler = handler.with_dispatcher(Arc::new(dispatcher));
    }
    Parts { feeds, extras: Extras { config, handler: Arc::new(handler) } }
}
```

and `capabilities` for `hello` gains `"shortcuts"` when a runner exists: `Parts` gets `pub extra_caps: Vec<&'static str>`, set to `runner.capabilities()`; `run.rs` builds the hello capabilities from `parts.feeds.capabilities()` plus `parts.extra_caps`. (Python's `capabilities` also listed `shortcuts` whenever the runner existed, whatever the list held.)

- [ ] **Step 7: Run everything**

```bash
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
```

Expected: all pass, including `a_tap_runs_the_configured_shortcut_and_is_answered`.

- [ ] **Step 8: Commit**

```bash
git add companion-rs
git commit -m "bureau-providers: Dispatcher for media and shortcut actions, answered over the session; config sent first"
```

- [ ] **Step 9: CHECKPOINT B (this PC, the real board)**

1. `scripts/win-build.sh`; quit the Python `Bureau.exe`; `companion-rs\target\win\bureau.exe run`.
2. On the board's Shortcuts page, with your own `config.toml` shortcuts: tap one of each kind you have (an app, a URL, a key combo such as one that opens a harmless overlay, a command). Expected: the thing starts, the board shows "Started", and the log has `shortcut <id> (App)` and no target text. A second tap within a second shows the "too soon" answer. Tap **Lock**: the PC locks.
3. Music page: play/pause, next, previous, and drag the progress bar (seek) while Spotify plays: each takes effect within a second and the Music page updates (the media feed was told to send now).
4. Confirm the Python `Bureau.exe` shows the same behaviour for the same taps (compare once), then stop `bureau.exe run` and restart the Python app.
5. Report anything that differs. Stage B is done when every kind you use works; stage C does not start before.

---

# Stages C to F (outlines)

> **To be expanded into its own plan before work starts.** Each stage below lists its files, its interfaces and its tests so the work can be sized and ordered, and nothing more: the code is written when the stage is planned, against the code stages A and B leave behind. Do not start a stage from this outline.

---

## Stage C: pair, update, check-update, board-info, self-update

**Ends with:** a new board can be paired from the Rust CLI, firmware can be updated over Wi-Fi, the companion can update itself, and `board-info` prints what the board last reported.

| Task | Files | Interface | Tests |
|---|---|---|---|
| C1 `pair` | `bureau-core/src/pairing.rs`, `bureau-cli/src/pair.rs` | `discover(timeout) -> Vec<Found>` (mDNS `_bureau._tcp`, `mdns-sd` crate); `peek_certificate` (M0's `tls::peek_certificate`) then show the SHA-256 fingerprint, ask, save the pinned certificate (M0 `tls.rs`) and the token (M0 credentials) | fixture round trip of `pair`/`pair_result`; a fake board over TLS on loopback; "fingerprint refused" saves nothing |
| C2 `update` (firmware) | `bureau-core/src/ota.rs`, `bureau-cli/src/update.rs` | `push_firmware(path, board, token, progress)`: HTTPS to the pinned board, token in the header, 7 MB cap, no proxy (`reqwest` with `no_proxy`, or hand-rolled over the M0 TLS connector) | against a Rust fake OTA endpoint: success, 401, 413, a cut connection, "Allow?" refused on the board (the `ota_ask` answer) |
| C3 `check-update` | `bureau-core/src/releases.rs` | `latest_release(repo) -> Release{version, assets}`, `is_newer(current, latest)`; one GitHub API call, token from the credential store, never logged | parsing recorded GitHub JSON; version ordering incl. `MAJOR.MINOR.BUILD`; rate-limit and 404 are errors, not "up to date" |
| C4 `board-info` | `bureau-cli/src/board_info.rs` | prints `board-diag.json` (written by C5) and, with `--live`, asks the connected board; secrets never printed | golden output against Python's `board_info` for a recorded diag file |
| C5 diag sink | `bureau-providers/src/handler.rs` | `with_diag_sink` (Task 13) writes `board-diag.json` atomically at most every 30 s per identity (app.py `on_diag`) | write-rate test with an injected clock; atomic replace survives a crash mid-write |
| C6 self-update | `bureau-core/src/selfupdate.rs`, Windows part in `bureau-providers/src/windows/authenticode.rs` | `check(now) -> Option<Release>`, `download_and_verify(release) -> PathBuf` (SHA-256 from the release, then `WinVerifyTrust` and a **pinned publisher**), `launch_installer(path, silent)`; first check 60 s after launch, then every 24 h | download to a temp file, wrong hash, unsigned, wrong publisher all refuse; `BUREAU_ALLOW_UNSIGNED_UPDATE=1` is a build-time-visible dev switch, off in release |
| C7 mock-board parity | `bureau-cli/tests/`, `tools/mock_board.py` stays | the Python mock board's `CHECKS` run against the Rust companion for `pair`-less sessions; pairing and OTA use the Rust fakes above | the ignored `mock_board` test grows `action` and `config` cases |

Risks for C: the Python updater has no pinned publisher (`EXPECTED_PUBLISHER` is empty), so an installed Python companion cannot update itself to the Rust one; migration is by hand (stage F). `WinVerifyTrust` needs a signed build to test properly; until the signing certificate exists, C6 is tested with the dev switch and a fake verifier trait.

## Stage D: Govee, Claude, Transit, GitHub

**Ends with:** the four integrations the board shows today work from the Rust companion, each reading its secrets from the credential store, each with its own feed.

| Task | Files | Interface | Tests |
|---|---|---|---|
| D1 lights model | `bureau-providers/src/lights.rs` | `LightKind` trait (id, state, handle(`id:verb`)), `LightsFeed` (the `lights` message), the `light` action reaches `Dispatcher` (replacing its "not supported") | fixture round trip of `lights`; unknown light id is "unknown id"; the `apple` kind stays in the model and is refused on Windows (it belongs to M3) |
| D2 Govee LAN | `bureau-providers/src/govee.rs` | UDP multicast scan (239.255.255.250:4001/4002), unicast control on 4003, per-light timeout; devices named by IP in config, scan only as a fallback | a fake Govee on loopback UDP; scan finds nothing = lights hidden, never off; a note about Tailscale breaking multicast (home-network memory) |
| D3 Claude tracker | `bureau-core/src/claude.rs`, `bureau-cli/src/claude_hook.rs` | `bureau-cli claude-hook`, `bureau-cli claude-statusline [--then CMD]` (the one documented shell exception), a session store the hooks write, `agent` message and `agent` action `show:<8 hex>` | hook JSON in, store out (fixtures from Python's tests); `show` refuses an unknown or malformed id; the window is found from process ids the hook recorded, never from the board |
| D4 Claude window focus | `bureau-providers/src/windows/focus.rs` | `show(pid_chain) -> Result` (`EnumWindows`, `SetForegroundWindow` with the `AllowSetForegroundWindow` dance) | find-the-window test with a spawned `notepad`-like helper window |
| D5 Transit | `bureau-providers/src/transit.rs` | transitapp.com key from the store (1,500 calls/month: mornings only, as configured), line 117 at stop STM:101878 style ids from config; `transit` feed with backoff | recorded API JSON; call-budget limiter test; no key = capability absent |
| D6 STM feed | `bureau-providers/src/stm.rs` | GTFS-realtime protobuf (`prost`) when configured; the same `transit` message shape | recorded feed file; stale feed marks times unknown, never zero |
| D7 GitHub | `bureau-providers/src/github.rs` | token from the store, notifications/PR counts, ETag caching, `github` feed | recorded responses; 304 handling; a 401 disables the feed with one log line, no retry storm |
| D8 uptime | `bureau-providers/src/uptime.rs` | `GetTickCount64` based; **decision needed**: Python's `common/uptime.py` and the Rust M0 notes disagree on whether the board shows uptime or the companion's runtime | pure formatting test |
| D9 secrets audit | `docs/ENGINEERING_STATUS.md`, tests | one test that greps captured logs and `doctor` output of an integration run for every secret value used in the fixtures | fails the build if any token, key or URL-with-key appears |

Calendar feeds (iCal URLs) are not in M1's list; they are M4's "Windows parity" item unless you want them here (open question 5).

## Stage E: Tauri tray and settings window

**Ends with:** `Bureau.exe` runs in the tray like the Python app, with a settings window; no secrets ever reach the web view.

| Task | Files | Interface | Tests |
|---|---|---|---|
| E1 app crate | `companion-rs/app/` (own workspace, from the Task 2 spike), `app/src-tauri/` | the tray icon and menu (Open settings, Pause, Quit), the **top-level hidden window titled `BureauCompanionTray`** (FindWindow does not see message-only windows), clean exit on `WM_CLOSE`, `WM_QUERYENDSESSION`, `WM_ENDSESSION` | a Windows test that finds the window by title and posts `WM_CLOSE`, expecting exit code 0 within 3 s |
| E2 commands | `app/src-tauri/src/commands.rs` | a fixed list of `#[tauri::command]`s: `get_status`, `get_settings`, `set_setting(key, value)` from an allow-list, `check_update_now`; secrets are write-only (`set_secret(name, value)`, never read back) | each command's input validation as plain functions in `bureau-core`, tested on Linux; a test that no command's return type can contain a secret (a `Redacted` wrapper) |
| E3 web view | `app/dist/` (plain HTML/JS, no framework build), CSP from Task 2 | the settings form; strict CSP (no inline script, no remote origin); `freezePrototype` on | a Windows UI check by hand (checklist in the stage plan) plus a unit test that parses `tauri.conf.json` and fails if the CSP loosens |
| E4 lifecycle | `app/src-tauri/src/lifecycle.rs` | run the same `bureau_cli::run` loop in a task; the 60 s update check; autostart through the `Run` registry key; single instance by mutex (never two companions) | single-instance test; the autostart key is written and removed |

The build route (Task 2's result decides): Path A builds with `--target x86_64-pc-windows-gnu` in WSL; Path B builds in CI with MSVC only and tests the web view by hand; Path C uses a machine where cargo build scripts are not blocked.

## Stage F: NSIS installer, migration and rollback

**Ends with:** a one-click installer that replaces the Python/Inno install without losing config, and a way back.

| Task | Files | Interface | Tests |
|---|---|---|---|
| F1 installer | `companion-rs/installer/bureau.nsi`, `installer/build.sh` | accepts the Inno arguments the Python updater passes (`/SILENT`, `/VERYSILENT`, `/SUPPRESSMSGBOXES`, `/NORESTART`, `/DIR=`) through `SetSilent`; **non-solid `lzma`** (plain LZMA2 caused trouble with the antivirus); PE version info; installs `Bureau.exe` and `bureau-cli.exe` | `makensis` in WSL builds it; a silent install into a temp dir on Windows, then an uninstall that leaves the user's data |
| F2 migration | `installer/migrate.nsh` | find the Inno uninstall key `{B7D2A9E4-5C1F-4A63-8E0B-3F6C9D14A7B2}_is1`, stop the running Python app (by its tray window title), copy `config.toml` and the credential store as they are (the Rust companion reads them unchanged: M0), uninstall the Inno copy quietly | an install over a fake Inno registry key in a Windows Sandbox or VM; config byte-identical afterwards |
| F3 rollback | `installer/rollback.nsh`, `docs/` note | keep the Inno uninstaller's folder until the first successful 24 h run, then remove; a "Return to the Python version" entry that reinstalls it from the kept copy | the rollback path run once by hand and written down in the stage plan |
| F4 shortcuts | `installer/bureau.nsi` | Start menu and Run entries with an **AUMID** so toasts work; `bureau-cli.exe` on the user's PATH so existing Claude hook commands (`bureau claude-hook`) keep working: the shim named `bureau.exe` would collide with `Bureau.exe` on Windows, so hooks are rewritten to `bureau-cli` by the installer | after install, an old hook command line still runs |

## M1 is done when

- Stages A and B are used every day on this PC for 24 hours with the Python app off: no restart, no growth in memory, the board shows live stats, now playing with covers, and shortcuts work.
- Stage C's pairing and firmware update have been done once on the real board; stage D's four integrations show the same on the board as with Python.
- The tray app and the installer replace the Python app on this PC, and rollback has been tried once.
- Then, and only then, the C# companion branch is deleted (its port-reference job is finished), and M4 starts.

## Open questions and risks

1. **Tauri under the WSL/MinGW constraint is unproven.** Task 2 decides. If it fails, stage E becomes CI-only builds with hand testing, or moves to a cleaner machine (user's call).
2. **Migration from the Python app is manual.** Its self-updater needs a pinned publisher that was never set. Stage F installs over it by hand once.
3. **JPEG covers are tolerance-tested, not byte-identical.** PNG, the common Windows case, is exact. Say if byte-exact JPEG matters (it would mean porting Pillow's libjpeg-turbo DCT scaling).
4. **`url` shortcuts are http(s) only** (Python accepted any scheme). Other schemes go through `app`.
5. **Calendar and uptime** are not clearly in M1's four integrations. Calendar is deferred to M4 here; uptime is an open decision (D8).
6. **The `windows` crate version** (0.101 in the lockfile) may name a few APIs differently from this plan's code; the ground rules say to adapt names, not behaviour.
7. **The installed CLI is `bureau-cli.exe`**, not `bureau.exe`, because Windows file names are case-insensitive and `Bureau.exe` is the tray app. Existing Claude hook command lines are rewritten by the installer.
8. **Rust and Python cannot both run.** Two companions on one board fight over the session (the board answers `busy`/`replaced`); the plan tells you to quit the Python app at each checkpoint.

## Self-review

**Spec coverage.** Windows stats (CPU, RAM, disk, network, GPU) and media with covers: Tasks 3 to 13. Actions and shortcuts: 14 to 18. Pair, update, check-update, board-info, self-update: stage C. Govee, Claude, Transit, GitHub: stage D. Tray and settings: E. Installer, migration, rollback: F. Parity: goldens for stats shaping (Task 6), art and accent (Task 9), `NowPlaying` (Task 11); fixture round trips for `config` (Task 14) and the action messages (Task 15, 18); every later message type gets its fixture test in its own stage. Security: no shell with external strings (Tasks 16, 17: no `cmd.exe`, the one documented exception is D3's `--then`), the board names ids only (Tasks 15, 18), no secrets in logs (Tasks 14, 16: targets never logged; D9 audit), no secrets in the web view (E2), strict CSP (Task 2, E3). Milestone order M0, M1, M4, M2, M3 is used throughout, and deferrals go to M4. The one spec item with no task is calendar feeds: listed as open question 5.

**Placeholder scan.** Stages A and B contain no "TBD" or "similar to" text; every code step has its code. Stages C to F are outlines by design and say so in their banner and in the header.

**Type consistency.** `ActionError(pub &'static str)` (Task 11) is `Copy + PartialEq` and used so in Tasks 12, 15, 16, 17, 18. `Payload` is `serde_json::Map` everywhere. `Outgoing::{Json(Message), Binary(Vec<u8>)}` (Task 4) is what Tasks 11, 13, 18 send. `MediaState::{snapshot, set, set_for_test}` (Tasks 11, 18). `Shortcut`/`ShortcutKind` (Task 14) are what Tasks 16 to 18 take. `Refresher` comes from `FeedSet::refresher` (Task 4) and goes to `Dispatcher::new` (Task 18). `CompanionHandler::{new, with_diag_sink, with_dispatcher}` (Tasks 13, 18). `Cover::{new, begin, signal, size, frame}` and `CoverSignal::{new, set}` (Task 10) match their uses in Tasks 11, 13.

## Execution handoff

Plan complete and saved to `docs/superpowers/plans/2026-12-03-rust-companion-m1.md`. Two execution options:

1. **Subagent-driven (recommended).** A fresh subagent per task, a review between tasks. Start with Tasks 1 and 2 (the cargo-in-WSL scripts and the Tauri spike), because Task 2's outcome decides stage E.
2. **Inline execution.** Run the tasks in one session with a checkpoint after each stage.

Stages C to F need their own plans before any work starts on them.
