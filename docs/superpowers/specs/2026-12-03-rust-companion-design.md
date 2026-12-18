# Rust companion: design and milestones (2026-12-03)

## Goal

One companion written in Rust for Windows, macOS and Linux (including a headless
Raspberry Pi 5). It replaces both the Python companion (`companion/`) and the unpushed C#
port (`companion-win/`, branch `feat/windows-companion-csharp`). Every milestone except
M2b works with today's firmware and protocol; M2b adds optional protocol fields and a
firmware update for several devices on the board (PROTOCOL.md stays v1).

## Decisions

| Decision | Choice |
|---|---|
| Language / runtime | Rust (stable, 1.100+), Tokio |
| Structure | Cargo workspace: a core library used by a thin CLI and a thin Tauri app |
| UI | Tauri 2: tray icon + small settings window in plain HTML/CSS/JS (no Node, no bundler, no framework), OS webview |
| Python during the port | Frozen: bug fixes only. New companion features (e.g. #10, #16) are built in Rust only |
| Version | The Rust companion starts at 0.3.0, above the last Python installer (0.2.0), so update checks offer it |
| Reading the PC | The OS's own API on each platform (Windows API, Apple frameworks, Linux kernel/D-Bus interfaces), not cross-platform wrapper crates |
| TLS | `rustls` with one verifier that accepts only the pinned board certificate (ADR 0003). The only unverified read is at pairing, for the fingerprint |
| HTTP | `reqwest`, rustls, no system proxy (AGENTS.md) |
| Compatibility | Same `config.toml` (unknown or not-yet-ported sections are kept and ignored, never an error), same keychain entries, same pinned certificate, same `companion.lock`, same Claude spool format: switching needs no re-pairing, and Python and Rust can never run at once |
| First daily use | Windows: core + Govee, Claude, Transit app, GitHub |
| Pi 5 | Headless (Pi OS Lite), CLI as a systemd user service, `role = "fallback"` |
| Mock board and test tools | `tls_handshake` moves to Rust in M0 (it must test the client the companion really uses); `bureau-mock-board` is ported in M4, the Python one is the reference until then |
| End state | Board firmware in C (ESP-IDF + LVGL, unchanged); everything else in Rust; the settings window in HTML/CSS/JS. No project Python left (ESP-IDF's own `idf.py` still needs Python) |
| CI | New `companion-rs` half from M0: core and CLI tests on Windows and Linux x64, an aarch64 CLI build, the Tauri app built on Windows only; macOS and the Linux app added in M3. Runs only when `companion-rs/` changes |
| Several computers on the board | Direct: each computer connects to the board with its own paired token. One main companion (as today) plus up to 2 reporters that send only their own stats (`machine`) |

## Layout

```
companion-rs/
  Cargo.toml                      workspace
  crates/
    bureau-core/                  protocol types, config + secrets, TLS pinning, BoardLink,
                                  reconnect (pure next_step), session, Feed + FeedRunner,
                                  cover/art (RGB565 + accent), pairing, OTA, releases, redact
    bureau-providers/             StatsProvider / MediaProvider / ActionRunner traits
      src/windows/                Windows API (windows crate)
      src/macos/                  Apple frameworks (objc2, core-foundation, io-kit-sys, mach2)
      src/linux/                  /proc, /sys, hwmon, D-Bus (zbus)
      src/linux/raspberrypi.rs    Pi extras: throttling, fan, PMIC (via /dev/vcio)
    bureau-integrations/          govee, claude, transit_app, github (later stm, lyrics, …)
    bureau-cli/                   `bureau` binary (same subcommands as the Python CLI)
    bureau-mock-board/            fake board for tests, with its own checks written from
                                  PROTOCOL.md, independent of bureau-core's types (M4)
  app/                            Tauri 2 app: tray + settings window, embeds bureau-core
```

`claude-hook` and `claude-statusline` live in the small CLI binary because Claude Code
starts them on every event; they must start fast. The hook writes the same small JSON files
into `claude-spool/` as `claude_hook.py` (same names, fields and size limits), so a Rust hook
and a Python companion, or the reverse, work together during the switch. `claude-setup`
rewrites the hook command in `~/.claude/settings.json` to the Rust binary.

`bureau-core` and `bureau-cli` never depend on Tauri or a webview: the Pi binary is the CLI
alone. OS code sits behind `cfg(target_os)` so each target compiles only its own.

## Data flow

```
Provider (OS API) ──readings──┐
Integration ──────────────────┤→ Feed (one per outbound type, own period, skips unchanged)
                              ↓
                 FeedRunner → send queue → BoardLink (wss, pinned cert) ⇄ board
Board `action` → session dispatch → integration/provider, looked up by id in our config
```

- `hello` capabilities come from what each provider and integration reports at start.
  A reading we cannot get is a missing capability, never 0.
- The Tauri window and the CLI observe the core through one `Status` channel (connection,
  last error, health per feed). The UI never talks to the board itself.
- Nothing the board sends is executed. `action` only names a configured item.
- The settings window gets data through a fixed list of Tauri commands (Tauri capabilities
  allow only those), a strict CSP and no remote content. Secrets are written by the core and
  never sent to the webview; the window only learns "set" or "not set".

## Platform APIs

### Windows (M1)

| What | API |
|---|---|
| CPU | `GetSystemTimes`; PDH `\Processor Information(*)\% Processor Utility` |
| RAM | `GlobalMemoryStatusEx` |
| Disk | `GetDiskFreeSpaceExW` on the system drive |
| Network | `GetIfTable2` (no loopback/tunnel) |
| GPU load, VRAM | PDH `\GPU Engine(*)\Utilization Percentage`, `\GPU Adapter Memory(*)` |
| GPU temperature | `D3DKMTQueryAdapterInfo` (perf data); hidden if not reported |
| CPU temperature | hidden (no reliable user-mode API) |
| Uptime | `GetTickCount64` |
| Media, controls, seek, art | WinRT `GlobalSystemMediaTransportControlsSessionManager` |
| Secrets | `CredReadW` / `CredWriteW` with Python `keyring`'s exact rules: read the generic credential `bureau` if its user is `<name>`, else `<name>@bureau`; write by first copying the current `bureau` entry to `<its user>@bureau`, then writing `bureau` (value as UTF-16LE). Not the `keyring` crate: it names targets differently |
| Start at login | `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` |
| Single instance | `LockFileEx` on `%APPDATA%\bureau\companion.lock`, the same file the Python companion locks, so the two exclude each other |
| Lock, open app, focus | `LockWorkStation`, `ShellExecuteW` (no shell string), `SetForegroundWindow` |
| Key combos (shortcuts) | `SendInput`: no global keyboard hook (`SetWindowsHookEx`), which antivirus treats as a keylogger sign (the Python app dropped pynput on Windows for this, 9520e96) |
| Bluetooth (Govee) | WinRT `Windows.Devices.Bluetooth` |
| Find the board | `DnsServiceBrowse` (`_bureau._tcp`) |
| Notifications | WinRT toasts |

### Linux and Raspberry Pi 5 (M2)

| What | Interface |
|---|---|
| CPU, RAM, uptime | `/proc/stat`, `/proc/meminfo`, `/proc/uptime` |
| CPU frequency | `/sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq` |
| Disk | `statvfs("/")` |
| Network | `/sys/class/net/<if>/statistics/{rx,tx}_bytes` |
| Temperature | `/sys/class/thermal/thermal_zone*/temp`, hwmon |
| Pi: fan | hwmon `fan1_input` |
| Pi: throttling / under-voltage | `/sys/devices/platform/soc/soc:firmware/get_throttled`, else VideoCore mailbox `/dev/vcio` |
| Pi: PMIC voltages/power | VideoCore mailbox `/dev/vcio` |
| Pi: detection | `/proc/device-tree/model` |
| Media (desktop only) | MPRIS over D-Bus |
| Secrets | headless: a file mode 600 in the config dir; desktop: Secret Service (M3) |
| Bluetooth (Govee) | BlueZ over D-Bus |
| Find the board | Avahi over D-Bus, else plain mDNS |
| Service | systemd user unit (`bureau service install`), with `loginctl enable-linger` so it runs without anyone logged in |
| Single instance | `flock` on `companion.lock` |

Pi-only readings are capabilities of their own: hidden on other machines.

### macOS (M3)

| What | API |
|---|---|
| CPU | Mach `host_processor_info`, `host_statistics64` |
| RAM | `sysctl hw.memsize`, `host_statistics64(HOST_VM_INFO64)` |
| Disk | `statfs("/")` |
| Network | `getifaddrs` → `if_data` |
| GPU | IOKit `IOAccelerator` → `PerformanceStatistics` |
| Temperatures | IOKit `AppleSMC` on Intel; hidden on Apple Silicon |
| Uptime | `sysctl kern.boottime` |
| Media, controls, seek, art | ScriptingBridge (`SBApplication`) for Music and Spotify |
| Volume | CoreAudio `AudioObject{Get,Set}PropertyData` |
| Secrets | Security framework `SecItem*`, names as Python `keyring` writes them |
| Start at login | `SMAppService.mainApp` |
| Single instance | `flock` on `companion.lock` in the config directory (same file as Python) |
| Open app | `NSWorkspace` |
| Lock | `SACLockScreenImmediate`, else start the screensaver |
| Bluetooth | CoreBluetooth |
| Find the board | `dns_sd` `DNSServiceBrowse` |
| Notifications | `UNUserNotificationCenter` |

Exception: running an Apple Shortcut has no API; `shortcuts run <name>` is started with
an argument list, never a shell. macOS has no public system-wide Now Playing (MediaRemote
closed in 15.4), so media covers Music and Spotify, as today.

## Several devices on the board (direct)

The board shows every connected computer at once (e.g. the PC and the Pi). Each computer
connects to the board directly with its own paired token (the board already keeps up to 4
paired computers, PROTOCOL.md `pair`). No computer relays for another.

```
GEORGE-PC ──wss──> board   main: stats, media, lights, Claude, Transit, GitHub, actions
bureau-pi ──wss──> board   reporter: its own `machine` stats only
```

**Two kinds of session on the board.**

- **Main** (one, as today): everything PROTOCOL.md allows. Takeover rules unchanged.
- **Reporter** (up to 2): may send only `machine` (and keep-alives). It never takes the main
  slot by itself and is never `replaced`. One token holds at most one session: a second
  sign-in with the same token replaces the first, so one computer can't fill every slot.
  Main + 2 reporters leaves 2 of the TLS listener's 5 sockets free for updates and debug
  pages.

**Protocol (backward compatible, v stays 1).**

- `hello.report: true` (optional): "if the main slot is taken, keep me as a reporter".
  The board answers `welcome` with `as: "main"` or `as: "reporter"`. A `hello` without
  `report` behaves exactly as today (`busy` when it must wait).
- New message `machine` (reporter → board): `{name, kind ("pc"|"pi"|"mac"|"linux"),
  stats: {…same fields as `stats`, all optional, plus Pi extras `fan_rpm`, `throttled`,
  `power_w`}}`. Missing fields are hidden, never 0.
- New message `main_free` (board → reporters that sent `report`): the main slot just
  emptied (its socket closed or went quiet). The reporter may send a new `hello` on the same
  socket to become main. If two reporters answer, the first becomes main; the other stays a
  reporter (it gets `welcome` with `as: "reporter"` again, never `busy` and a hang-up).
- `diag` (board → companion, once a minute) gains an optional `machines` list
  `[{name, kind, as}]`, so the main companion's app can show every connected computer.
- New capability `machine` in the reporter's `hello`; fixture in
  `protocol/fixtures/machine/`; `hub_parse_machine` with host tests; `mock_board.CHECKS`.

**Firmware.**

- `hub_session.c`: a reporter table next to the main slot; sign-in with any paired token
  (same pause after a wrong one); reporter frames limited to `machine` by their own small
  message table and a small frame size; `main_free` when the main slot empties. Tests in
  `tests/test_session.c`, never in `hub_server.c`.
- UI: the System page shows one card per machine (main first, swipe between them); a Home
  widget setting (new `SETTINGS_LIST` row) picks which machine, or two side by side. A
  reporter silent for 15 s shows "—" in the stale style; a closed one is removed after 60 s.
  Cards reuse their objects (no rebuild per update).

**The Pi's behaviour** (`role = "fallback"` in its `config.toml`, which sends `yield` and
`report` in every `hello`):

- PC on → the PC is main; the Pi is a reporter, its card next to the PC's.
- PC sleeps or stops → the board sends `main_free` → the Pi says `hello` again and becomes
  main (stats as `stats`, plus Transit, GitHub, lights, countdowns, uptime).
- PC returns → it takes over (newest wins); the Pi is `replaced`, reconnects with `yield` +
  `report`, and is a reporter again. A restarting Pi never steals the board.
- When the main computer changes, the board's pages follow the new `hello` capabilities
  (e.g. the Claude page hides while the Pi is main): the existing "missing capability →
  hidden" rule, nothing new.

**App.** A Devices page lists the board's machines (from `diag.machines`) and
picks the Home widget's machine (see the HTML preview).

## Error handling

- Reconnect is a pure `next_step(state, event)`: backoff, `replaced`/`yield`/`busy`,
  token and certificate re-read on every connection.
- A failing provider or integration marks its data unavailable (the board shows "—"); it
  never ends the session. HTTP calls have timeouts, backoff and budgets (Transit:
  1,500 calls/month).
- A certificate mismatch is a hard error asking to re-pair; never a plaintext fallback.
- Logging goes through one redaction layer (tokens, keys, calendar/API URLs).

## Resource budget

The companion runs all day in the background, so it must stay light. The user asked for this
explicitly on 2026-12-04. These are targets; each release is measured against them on Windows
(release build, real board or the mock board, 10 minutes, plus a 1-hour leak check):

| What | Target |
|---|---|
| CPU, tray with no window, board connected, music playing | under 0.5 % of one core on average |
| CPU, board not reachable | about 0 % (reconnect backoff only; feeds stop) |
| Memory (private working set), tray with no window | under 40 MB |
| Memory growth over 1 hour | none beyond noise (no leak) |
| Settings window | WebView2 is started only when the window opens and torn down when it closes; memory returns to within 10 MB of the baseline within 30 s |
| Threads | bounded (the Tokio pool, the blocking pool's idle threads exit) |
| Logs on disk | rotated and capped (a few MB in all) |
| Network | integrations poll only while a board session is up, at their documented intervals |

Ways to get there:
- No busy loops: every poll is a timer, coalesced where possible.
- Nothing runs for a page or feature the board did not ask for (capabilities).
- Windows "efficiency mode" (EcoQoS power throttling via `SetProcessInformation`) for the
  background process.
- The heavy part of the tray app is the WebView: keep it closed by default.

The Tauri spike (M1 Task 2) also measures the idle tray's memory. If Tauri's tray with no
window cannot stay under the target, the fallback is a native tray icon (Win32
`Shell_NotifyIcon`) with the settings window started as a separate WebView only when opened.

## Testing

- Protocol: serde round-trip of every file in `protocol/fixtures/`.
- Core: reconnect steps, feeds, cover sizing, TLS verifier (right / wrong / expired
  certificate), config parsing of a full Python-era `config.toml`. Keychain: a Windows CI
  test writes credentials exactly as Python `keyring` names them (including the legacy
  `bureau` target) and reads them back; on your PC, `bureau doctor` shows each secret as
  found or missing, which is the real-entries check.
- Integration: the Rust companion against `bureau-mock-board` (with `--tls`), including the
  PC/Pi handover.
- Golden comparison: for the same inputs (recorded provider readings, integration
  responses), the Rust feeds must produce the same messages as the Python feeds, byte for
  byte after JSON normalisation. The Python outputs are recorded once per ported feed and
  committed next to the inputs, so the Rust tests never need Python. This catches porting
  drift that fixtures alone would miss.
- Providers: OS calls behind a small trait, fake readings in unit tests; real-API smoke
  tests on each OS's CI runner.
- Ported behaviour reuses the Python tests' inputs (Govee packets, Transit and GitHub
  responses, Claude hook payloads).

## Milestones

Each milestone ends with something you can run, and gets its own implementation plan.
Order: M0 → M1 → M4 → M2 (with M2b) → M3.

### M0: Foundations (no daily use yet)

- First, before the rest: a one-day spike that connects `tokio-tungstenite` + the rustls
  pinned verifier to the real board (ECDSA P-256 certificate, mbedTLS) and reads the board
  token from Credential Manager. If either fails, the design changes before anything else
  is built.
- Workspace, `ci.yml` half `companion-rs` (Windows + Linux x64 core and CLI tests, aarch64
  CLI build; the Tauri app builds on Windows only until M3), ADR 0005,
  AGENTS.md and GLOSSARY.md updates.
- Protocol types + fixture tests; config reader (every section of today's `config.toml`
  parses, unported ones are kept); Windows Credential Manager secrets read from the entries
  the Python app wrote on this PC; `companion.lock`; redaction.
- TLS pinned verifier; BoardLink; reconnect `next_step`; session (`hello`, `welcome`,
  `error`, `replaced`, `yield`, `busy`); Feed + FeedRunner.
- CLI: `bureau run` (stats feed from the Windows CPU/RAM readers only), `bureau doctor`;
  `bureau.exe` carries PE version info like the Python exes.
- TLS check against the board's own identities: `firmware/tests/test_tls_identity` writes a
  few sample board identities to `protocol/fixtures/tls/`; a Rust test runs real handshakes
  with them through the companion's actual rustls verifier (pinned certificate, the fixed
  name `bureau-board.invalid`, strict X.509). This replaces `tls_handshake.py`, which checks
  a Python client the Rust companion no longer uses.

**Done when:** `bureau run` connects over wss to the real board with the existing pairing,
and passes the mock-board tests.

### M1: Windows daily use

- Windows providers: all stats, GPU, media + covers (art → RGB565 + accent), actions
  (lock, open app, focus, shortcuts).
- `pair`, `update`, `check-update`, `board-info`, releases, `self-update`.
- Integrations: Govee (LAN, BLE, cloud scenes, `govee-scan`, `set-govee-key`), Claude
  (hook, status line, tokens, `claude-setup`, `omp-setup`, done toasts), Transit app
  (`transit-find`, `set-transit-key`), GitHub (`set-github-token`).
- Send `config` after `welcome`.
- The stats heartbeat gets its own path, or a stalled stats feed restarts, once there are
  several feeds (today, with one feed, a stalled one ends the session).
- Tauri tray + settings window (Status, This PC, Board, Integrations, Updates, Advanced, as
  in the HTML preview), autostart, single instance.
- Antivirus hygiene, carried over from the Python release (9520e96):
  - every exe carries PE version info (`CompanyName`/`ProductName` "Bureau", `FileDescription`,
    `FileVersion`, `OriginalFilename`, `LegalCopyright` "MIT License") and a manifest;
  - the tray's hidden window has the stable title `BureauCompanionTray` and quits cleanly on
    `WM_CLOSE`, `WM_QUERYENDSESSION` and `WM_ENDSESSION`, so the installer and uninstaller close
    it without `taskkill /F`;
  - the first self-update check waits 60 s after launch (cancelled on quit), away from the
    keychain read at start;
  - the installer uses plain LZMA2, not solid or maximum compression.
- NSIS installer `Bureau-Setup-<version>.exe` that silently removes the old Inno Setup
  install and keeps the config. It accepts the arguments the Python self-update passes
  (`/SILENT /CLOSEAPPLICATIONS /NORESTART /UPDATE=1`), so once the Rust release is
  published, the installed Python app offers it as an ordinary update: that is the
  migration path.
- Rollback: the last Python installer stays attached to its release; reinstalling it
  restores the old app with the same config.

**Done when:** installed on your PC in place of the Python `Bureau.exe`, 24 h soak with no
reconnect loop or memory growth, all four integrations seen working on the board. Then the
C# branch and its worktrees are deleted.

### M4: Windows parity, then remove Python (right after M1)

Order changed on 2026-12-03: M0 → M1 → **M4** → M2 → M3. Python is retired as soon as the
Rust companion covers everything this PC uses, before the Pi and macOS/Linux work.

- Port the rest for Windows: STM transit, lyrics, files, shortcuts, `screenshot`, `perf`,
  countdowns, `doctor` warnings (issue #10).
- Port `bureau-mock-board` to Rust (same `CHECKS` per message type, `--tls`). Its
  `CHECKS` stay hand-written rules from PROTOCOL.md, not a reuse of the companion's serde
  types, so a mistake in those types is still caught. The Python and Rust mock boards must
  agree on every fixture before the Python one is deleted.
- Delete `companion/`; update AGENTS.md, README, docs, ADR 0005.
- Trade-off of the new order: from M4 until M2/M3 there is no companion for macOS, Linux or
  the Pi (none is in use today). The Python companion stays in git history and its last
  release stays downloadable, so it can be reinstalled on those systems if needed.

**Done when:** every Python subcommand and feed has a Rust equivalent on Windows, or a recorded
decision to drop it (macOS/Linux-only behaviour moves to M2/M3), `git ls-files '*.py'` is
empty, and CI no longer installs Python except inside the ESP-IDF jobs.

### M2: Raspberry Pi 5 (headless fallback)

- Generic Linux providers and the Pi provider; file-based secrets on headless systems.
- `bureau service install` (systemd user unit), `role = "fallback"`.
- Always-on feeds that suit the Pi: countdowns and uptime ported here.
- aarch64 release binary.
- Lock file hardening on Unix (`O_NOFOLLOW`, 0600/0700) and SIGTERM handling for the systemd unit.

**Done when:** the Pi takes the board when the PC sleeps and gives it back when the PC
wakes, over a night's run.

### M2b: Several devices on the board

The firmware half of M2b depends on nothing in the Rust companion: it can be built (and
the Python mock board taught `machine`) in parallel with M1, so only the companion half waits
for M2.

- PROTOCOL.md: `hello.report`, `welcome.as`, `machine`, `main_free`; fixtures.
- Firmware: reporter slots and `main_free` in `hub_session.c` (+ `test_session.c`),
  `hub_parse_machine`, `ui_set_machine`, System page cards per machine, Home widget setting;
  sim renders (one, two, three machines; a stale one; minimal caps).
- Companion: `report` in `hello`, the reporter feed (`machine`), promotion on `main_free`,
  the app's Devices page; `mock_board` support.
- Tests: PC main + Pi reporter end to end against the mock board; reporter refused with a
  bad token; a reporter's non-`machine` message ignored; stale and removed cards.

**Done when:** the board shows the PC and the Pi together, the Pi's card goes stale within
15 s of unplugging it, and the Pi becomes main when the PC sleeps and steps back when it
wakes. Needs a firmware flash (with your OK).

### M3: macOS and Linux desktop

- macOS providers, `.app`/dmg, `SMAppService`, macOS CI job.
- Linux desktop: MPRIS, Secret Service, tray app as AppImage/deb.
- The macOS/Linux parts of the M4 port (shortcuts, lyrics, files and the rest on those systems).

**Done when:** the tray app runs on a Mac and a Linux desktop with stats, media and
pairing.

## Risks

- **Antivirus:** Trend Micro Maximum Security blocked unsigned PyInstaller and .NET builds. For
  Rust it blocks cargo's `build_script_build.exe` helpers ("Suspicious File Blocked"), and folder
  exceptions don't stop that check. So on Windows the companion is built in WSL and
  cross-compiled (`--target x86_64-pc-windows-gnu`); the finished `bureau.exe`, run from
  `companion-rs\target\win\` (an excepted folder), was not blocked (2026-12-03). CI builds
  the MSVC target. Release builds will be code-signed (M1) so installed copies stop being
  flagged.
- **Keychain compatibility:** Python `keyring`'s Credential Manager / Keychain naming must
  match exactly; the M0 spike reads the real board token on your PC, and a CI test pins the
  naming.
- **GPU temperature via D3DKMT** depends on the driver; hidden when absent.
- **Pi V3D GPU load** depends on the kernel exposing DRM `fdinfo`; check on the Pi before
  promising it.
- **Board memory:** each extra TLS session costs PSRAM (mbedTLS allocates there); three
  machines' cards must reuse objects to stay within the software-rendering budget.
- **Session rules are security-sensitive:** the reporter slot must not open a way to send
  anything but `machine`; covered by `test_session.c` and the fuzzers.
- **macOS** needs a Mac (or the CI runner) for every change to its providers.
