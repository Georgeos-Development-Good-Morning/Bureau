# AGENTS.md — working on Bureau

Short rules for anyone (human or agent) changing this repository. The
repository is the source of truth; `PROTOCOL.md` is the wire contract;
`docs/ENGINEERING_STATUS.md` tracks what is done, known bugs and baselines.

## Architecture

```
PC companion (Rust, companion-rs/)  ── WebSocket v1, JSON + RGB565 binary ──>  board (ESP32-S3, ESP-IDF 6.1, LVGL 9.2)
  crates/bureau-core/        protocol, config, keychain, TLS pin,         firmware/main/
                             link, session, reconnect, feeds                hub_server.c    web server: sockets, send queue (esp_http_server)
  crates/bureau-providers/   OS readings through each OS's own API          hub_session.c   who is signed in, what each frame does
                             (Windows today; macOS/Linux in M2/M3), and     hub_proto.c     parsers and checks (pure hub_parse_*)
                             one integration per kind (integration/:        hub_messages.c  one row per message type: parse, then store
                             feeds, caps, action handler) and the router    ui_model.c      what the computer sent (g_ui); no LVGL
  crates/bureau-runtime/     companion lock, reconnect loop, assembly,      ui*.c           LVGL UI (design system + pages; registry in ui_nav.c)
                             internet doors; reports its Status
  crates/bureau-cli/         the `bureau` binary (Runtime + Ctrl-C)
  crates/bureau-mock-board/  the fake board (binary + lib): its own         net.c           the Wi-Fi radio + mDNS; wifi_plan.c what to try next (pure)
                             CHECKS per message type, written from          ota*.c          HTTP OTA with rollback; the "Allow?" question; ota_check.c its pure checks
                             PROTOCOL.md, `--tls`, update endpoints,        shopping*.c     the list + phone web page; shop_store.c keeps it in NVS
                             /debug pages; no bureau-core                   weather.c       board-side Open-Meteo fetch
  app/                       the tray app (Tauri, `Bureau.exe`), installer/ the NSIS installer
protocol/fixtures/  example messages read by every half's tests and the simulator
```

The Python companion (`companion/`) was removed in M4 step 7 (ADR 0005). Until M2/M3 there is no
supported companion for macOS or Linux (accepted trade-off, ADR 0005).

- The board owns: shopping list, weather, settings, clock. These work with the PC off.
- The companion owns everything that needs the PC or heavy parsing (STM feed, GitHub, calendars).
- Capabilities in `hello` decide which widgets/pages exist. Missing capability → hidden, never zero.

Where a change goes (words as in `GLOSSARY.md`; decisions in `docs/adr/`):

- A new message: PROTOCOL.md, an example in `protocol/fixtures/<type>/`, its data type
  (`ui_types.h`, no UI in it), its `hub_parse_*` (`hub_proto.c`), its `ui_set_*` (`ui.h`) and
  `UI_PC_*` row (`ui_model.c`), a row in `hub_messages.c`,
  a Feed (`bureau-core/src/feed.rs` and the source in `bureau-providers`) and a check in
  `companion-rs/crates/bureau-mock-board/src/checks.rs` (`CHECKS`). Each new text field the
  board keeps: its slot in `bureau-core/src/board_slots.rs` and a value of exactly that length
  in `protocol/fixtures/<type>/full-slots.json`, checked by both halves' tests.
- A new integration (Rust): `bureau-providers/src/integration/<kind>.rs` with
  `report(config, outside) -> Report` (on, or why absent: not configured / unavailable here, and
  what it does; reads and decides, builds and starts nothing), `open(config, outside) ->
  (Report, Option<Self>)` that starts from that report, and `impl Integration` (its feeds with
  their refreshers, capabilities beyond them, the handler of its `ActionKind` with its own
  throttle on a `lane::Lane`); one line in the list of `Assembly::with` and one in `reports`
  (`bureau-runtime/src/assemble.rs`, in `hello`'s order); `bureau doctor` prints the report, so
  it needs no lines of its own there (Media and Claude add live readings after theirs). What it must
  do with no board and no feed running (Claude reads its agents' events) is its `upkeep()`. A test per integration: config → report. Its handler
  looks the board's id up in the companion's own config or state and refuses any other; a kind
  with no handler is "not supported" by the router.
- A new page: its `ui_<page>.c` with a descriptor (switch, capabilities, dock rank), a
  `UI_TAB_*`, a line in `PAGES[]` (`ui_nav.c`), and the three build source lists.
- A new switch in Settings: one row in `SETTINGS_LIST` (`settings.h`, append only: saved bits are
  positional) and its place in `section_build` (`ui_settings.c`); a test pins older positions.
- Something drawn over the pages (a dialog, a progress screen, a question): a layer in `ui_layers.c`
  (which may open over which, which it closes), its root through `ui_overlays.c`; never
  `lv_obj_move_foreground` by hand. A number or text that two places show (lights on, websites down,
  the computer's meters, today's weather, a countdown's days, the board's own Wi-Fi): its view (`ui_summary.c`,
  `ui_computer_view.c`, `ui_weather_view.c`, `ui_wifi_view.c`, `ui_agenda_view.c`, `ui_countdown_days` in `ui_text.c`), asked by every
  place; a value asked for on the board and awaiting the computer (Music's seek, volume): `ui_pending.c`;
  a tap on an item of a list a message can reorder: hold its id on the press, look it up on the click (`ui_held.c`).
  Each is pure with a host test; the sim's scenarios show it.
- A rule about who is signed in: `hub_session.c` with a test in `tests/test_session.c`, never
  `hub_server.c`; who may sign in: `pair_book.c`, not `pair.c`. A new kind of light: a
  `LightKind` in `bureau-providers/src/lights.rs`, which answers with a typed `Description`
  (`light_reading.rs` alone writes the board's JSON).
- A rule of the tray app's Lights editor (what an id or a name may be, which entries reach the
  board, when a save is refused): `bureau-core/src/light_layout.rs` and its `review`, which the
  page draws; never in `app/dist/app.js`. A new command: `commands.rs`, `lib.rs`, `build.rs`,
  `capabilities/settings.json` and `tests/replies.rs`; a new reply type is sealed in `status.rs`.
- A new internet host: a door in `bureau-runtime` that refuses every other address, over
  `http_exchange::HttpExchange`, with its row in `bureau-core/tests/unverified_tls_only_in_peek.rs`.
- Reaching the board (Rust): through the Board link (`bureau-core/src/link.rs`), which re-reads
  the token and certificate and names the failure; a new reason the companion stops or can't sign
  in: a `Status`/`Stopped` of `bureau-runtime`, shown by the programs, never printed by it; how it
  is doing in words is `Standing` (`bureau-core/src/standing.rs`), and a command a text names comes
  from `bureau-core/src/command.rs`, never written out.

## Build and test

```bash
# Rust companion
cd companion-rs && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo test --workspace -- --include-ignored   # + the tests that need a device or the network, if any; all end-to-end tests use the Rust mock board

# Tray app (its own workspace, companion-rs/app; Windows only, cross-built in WSL, docs/adr/0006-tauri-build.md)
cd companion-rs && cargo fmt --all --check --manifest-path app/Cargo.toml
cargo clippy --manifest-path app/Cargo.toml --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
app/win-build.sh     # Bureau.exe and its test exes in target/win/app/; run each app-*.exe from Windows there

# Firmware host tests (parsers, the hub session, the model, example messages; fuzzing, ASan/UBSan)
firmware/tests/build.sh

# UI simulator (same ui*.c as the firmware) → PPM screenshots
firmware/sim/build.sh
firmware/sim/build/sim out.ppm en [state] [view]     # states, views, env vars: top of firmware/sim/scenarios.txt
firmware/sim/sweep.sh            # renders every scenario; lists those whose pixels differ from renders.sha256
firmware/sim/sweep.sh --bless    # after a UI change you meant: rewrite renders.sha256, commit it with the change

# Firmware (needs ESP-IDF v6.1; built with 6.1.1)
cd firmware && idf.py set-target esp32s3 && idf.py build && idf.py size
```

CI adds `--locked` to clippy and the tests, so commit a changed `Cargo.lock`. Its Windows job also
installs, updates and uninstalls with the real setup (`companion-rs/installer/test/run.ps1`).

On Windows run cargo in WSL: antivirus blocks cargo's build-script exes.

Or run CI's Linux checks in Docker, from Git Bash, WSL, Linux or macOS (`docker/dev.Dockerfile`:
Ubuntu 24.04 like CI, the Rust toolchain from `rust-toolchain.toml`; the firmware in CI's pinned
ESP-IDF image). `scripts/docker.sh` with no arguments lists its commands: `host-tests`, `sim
[sweep args]`, `ui`, `companion`, `firmware` (into `firmware/build-docker/`), `firmware-signed`,
`ci` (all of them), `shell`, `run CMD`. It builds in a volume (a Windows mount is ~10x slower) and
copies the outputs back where the native scripts put them (sweep images, `renders.sha256` after
`--bless`, the firmware image).
Flashing, the tray app's Windows tests and device tests stay on the host.

The firmware's version is `MAJOR.MINOR.BUILD`: `BUREAU_VERSION` in `firmware/CMakeLists.txt`
by hand, the build number from the commit (`firmware/version.cmake`). Nothing to bump per
change; `-DBUREAU_BUILD=N` for a test image.

CI (`.github/workflows/ci.yml`) runs by itself for every pull request and every push to
`main`, testing only the half whose files changed (`protocol/`, `PROTOCOL.md` or the workflow:
both halves; the Windows companion job also checks and tests the tray app, natively with MSVC); a
change to docs alone starts nothing. The signed-update firmware profile is built only for a push
to `main` or by hand with `signed`, not for pull requests. GitHub's runners are free only while the repository is public, so run
the checks above first. To test a branch that has no pull request, start it by hand with the
half that changed:
`gh api -X POST repos/Georgeos-Development-Good-Morning/Bureau/actions/workflows/ci.yml/dispatches -f ref=<branch> -f 'inputs[firmware]=false' -f 'inputs[companion_rs]=true'`
(inputs: `companion_rs` (off unless set), `firmware`, `signed`; `signed` builds that profile on any
branch, but only `main` signs it). `.github/workflows/audit.yml` runs `cargo deny check advisories`
on both Cargo.lock files every Monday (and by hand); each workspace's `deny.toml` checks advisories
only. Dependabot proposes action and cargo version updates against `dev` (security updates go to `main`). Jobs that fail within seconds with no
steps were refused by the account's billing, not by the code: say so, don't retry.

On a network that blocks `dl.espressif.com` / the component registry, install
the IDF Python env with `idf_tools.py install-python-env --no-constraints`,
export with `IDF_PYTHON_CHECK_CONSTRAINTS=no`, and point `lvgl/lvgl` and
`espressif/mdns` (and `espressif/cjson`) at local clones with `override_path` in a scratch copy of
`main/idf_component.yml` (do not commit that).

Never flash hardware, touch eFuses, publish releases or push to other branches
without explicit approval.

No trailers: commit messages carry no `Co-Authored-By` or other attribution line, and pull request
descriptions no "Generated with" line.

## Hardware constraints (Waveshare ESP32-S3-Touch-LCD-7, docs/BOARD.md)

- 800×480 RGB565 panel, single frame buffer, ~39 Hz; GT911 touch; CH422G I/O expander.
- 16 MB flash (ESP32-S3N16R8, two 7 MB OTA slots in `partitions.csv`), 8 MB PSRAM.
- No clock chip, audio, backlight dimming or battery sense: `board_caps()` reports only
  `BOARD_CAP_SD`. Keep UI for the other caps hidden behind them (`BUREAU_CAPS=all` in the sim).
- `idf.py size` always shows the 16 KB IRAM row at 100%: overflow IRAM code spills into
  DIRAM. The real internal-RAM budget is DIRAM (151,390 B used / 190,370 B free static, ESP-IDF 6.1.1, 2026-12-18). Avoid new `IRAM_ATTR`
  code; it costs DIRAM. (`CONFIG_ESP_WIFI_RX_IRAM_OPT=n` gives ~10 KB of that; not yet measured on hardware.)
- LVGL heap lives in PSRAM (`lv_mem_psram.c`).
- Software rendering only: no blur, no per-frame full-screen redraws, avoid transform-scale
  animations, keep gradients small and static, prefer reusing objects to rebuilding.
- NVS is 24 KB: coalesce writes, never write on every UI event: something new kept in flash is one
  more `saver_add` (`saver.h`; when it is due is `pending_save.h`), never a task or timer of its
  own. A restart the firmware makes itself calls `ui_save_all()` (`saver_flush_all()`) first.

## Protocol conventions

- Envelope `{"v":1,"type":...,"data":{...}}`; unknown types and fields are ignored.
- New fields must be optional and backward compatible; bump `v` only for breaking changes.
- Every incoming message is validated in a pure `hub_parse_*()` with host tests:
  finite numbers clamped, strings via `hub_utf8_copy()`, JSON depth ≤ 16.
- When changing the protocol: update PROTOCOL.md, an example message in `protocol/fixtures/`,
  firmware parser + tests, companion, mock board, and compatibility tests together.
- The board can only *name* configured things in `action`; the companion looks the id up
  in its own config. Never execute anything supplied by the board.

## UI guidelines

- All colours, fonts, spacing, radii and durations come from the design system
  (`ui_theme.*`) and shared components (`ui_comp.*`). Pages do not define their own styles.
- Themes change tokens only, never duplicate screens.
- Body text ≥ 18 px, captions ≥ 15 px, touch targets ≥ 48 px.
- Unknown → "—" with the stale/unavailable style. Never show unavailable data as 0.
  Requested-but-unconfirmed device states must look pending, not done.
- The UI is English only (French was removed 2026-11-27); write strings as plain literals.
- Respect the Animations setting. A wake-up touch must not activate a control.
- UI changes are not done until rendered in the simulator and inspected (minimal caps, offline, empty and extreme data).
  `firmware/sim/sweep.sh` names every scenario whose pixels changed (open `build/sweep/<name>.ppm`);
  a refactor changes none. A new view or state gets a line in `scenarios.txt`.

## Security requirements

- No secrets in logs, commits or screenshots (token, Wi-Fi password, API keys, calendar URLs).
- Default/empty token disables sign-in and OTA.
- Origin must match Host for browser-reachable endpoints (shopping API, WebSocket).
- The companion reaches the board directly, never through the system's proxy (`reqwest` `no_proxy()`):
  `hello`, `pair` and the update's header carry the token.
- The board is trusted by pinning its own certificate (`companion-rs/crates/bureau-core/src/tls.rs`, ADR 0003):
  once saved, every connection is `wss://`/`https://` trusting that certificate alone, never a
  fallback to plaintext. The one place a certificate is read unverified is
  `peek::peek_certificate()` (`bureau-core/src/peek.rs`) at pairing, before anything is sent, for the person to compare its
  fingerprint; nothing else may relax a TLS context.
- No TLS verification bypasses. No shell with any externally influenced string.
  (One documented exception: `bureau claude-statusline --then` runs the user's own
  status-line command, copied from their `~/.claude/settings.json`, through a shell —
  exactly as Claude Code itself would.)
- Port 80 serves the shopping page only (`PLAIN_*` false in `hub_routes.c`; `test_routes.c` pins
  it). Known open trade-offs (the plaintext shopping page, trust on first use at pairing, unsigned
  developer images) are listed in `docs/ENGINEERING_STATUS.md`.

## Agent skills

### Issue tracker

GitHub Issues on Georgeos-Development-Good-Morning/Bureau via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role vocabulary (needs-triage, needs-info, ready-for-agent, ready-for-human, wontfix). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: root `GLOSSARY.md` + `docs/adr/` (created lazily). See `docs/agents/domain.md`.
