# AGENTS.md — working on Bureau

Short rules for anyone (human or agent) changing this repository. The
repository is the source of truth; `PROTOCOL.md` is the wire contract;
`docs/ENGINEERING_STATUS.md` tracks what is done, known bugs and baselines.

## Architecture

```
PC companion (Python, uv)  ── WebSocket v1, JSON + RGB565 binary ──>  board (ESP32-S3, ESP-IDF 6.1, LVGL 9.2)
  companion/src/bureau/                                                firmware/main/
    app.py        session: handshake, receive loop, reconnect           hub_server.c    web server: sockets, send queue (esp_http_server)
    feeds.py      one Feed per outbound message, and the FeedRunner     hub_session.c   who is signed in, what each frame does
    cover.py      album cover state (retries, size for the signal)      hub_proto.c     parsers and checks (pure hub_parse_*)
    providers/    OS-specific stats/media (windows, macos, linux)       hub_messages.c  one row per message type: parse, then store
      common/     integrations (github, stm, calendar, uptime, lights)  ui_model.c      what the computer sent (g_ui); no LVGL
    art.py        album art → RGB565 + accent colour                    ui*.c           LVGL UI (design system + pages; registry in ui_nav.c)
    tools/mock_board.py  protocol-level fake board (CHECKS per type)    net.c           Wi-Fi + mDNS (_bureau._tcp)
                                                                        ota.c, ota_ask.c  HTTP OTA with rollback; the "Allow?" question
                                                                        shopping*.c     list stored in NVS + phone web page
                                                                        weather.c       board-side Open-Meteo fetch
protocol/fixtures/  example messages read by every half's tests and the simulator

PC companion, Rust (companion-rs/, replacing companion/ by milestone M4)
  crates/bureau-core/        protocol, config, keychain, TLS pin, link, session, reconnect, feeds
  crates/bureau-providers/   OS readings through each OS's own API (Windows in M0), the sources, and
                             one integration per kind (integration/: feeds, capabilities, the
                             action handler with its throttle) and the router of actions
  crates/bureau-runtime/     the Runtime: the companion lock, the reconnect loop, the assembly (a
                             list of integrations), the internet doors; reports its status
  crates/bureau-cli/         the `bureau` binary (`bureau run` = Runtime + Ctrl-C + stderr)
  crates/bureau-mock-board/  the fake board (binary + lib): its own CHECKS per message type, written
                             from PROTOCOL.md, `--tls`, update endpoints, /debug pages; no bureau-core
```

- The board owns: shopping list, weather, settings, clock. These work with the PC off.
- The companion owns everything that needs the PC or heavy parsing (STM feed, GitHub, calendars).
- Capabilities in `hello` decide which widgets/pages exist. Missing capability → hidden, never zero.

Where a change goes (words as in `GLOSSARY.md`; decisions in `docs/adr/`):

- A new message: PROTOCOL.md, an example in `protocol/fixtures/<type>/`, its `hub_parse_*`
  (`hub_proto.c`), its `ui_set_*` and `UI_PC_*` row (`ui_model.c`), a row in `hub_messages.c`,
  a Feed (`feeds.py`, and in `companion-rs`: the feed in its source's module, offered by its
  integration) and a check in `mock_board.CHECKS` (and in
  `companion-rs/crates/bureau-mock-board/src/checks.rs`, until the Python one is deleted).
- A new integration (Rust): `bureau-providers/src/integration/<kind>.rs` with
  `open(config, outside) -> Option<Self>` and `impl Integration` (its feeds with their
  refreshers, capabilities beyond them, the handler of its `ActionKind` with its own throttle on
  a `lane::Lane`), and one line in the list of `Assembly::with` (`bureau-runtime/src/assemble.rs`,
  in `hello`'s order). Its handler looks the board's id up in the companion's own config or state
  and refuses any other; a kind with no handler is "not supported" by the router.
- A new page: its `ui_<page>.c` with a descriptor (switch, capabilities, dock rank), a
  `UI_TAB_*`, a line in `PAGES[]` (`ui_nav.c`), and the three build source lists.
- A new switch in Settings: one row in `SETTINGS_LIST` (`settings.h`, append only: saved bits are
  positional) and its place in `section_build` (`ui_settings.c`); a test pins older positions.
- A rule about who is signed in: `hub_session.c` with a test in `tests/test_session.c`, never
  `hub_server.c`. A new kind of light: a `LightKind` in `lights.py`.
- Reaching the board (Rust): through the Board link (`bureau-core/src/link.rs`), which re-reads
  the token and certificate and names the failure; a new reason the companion stops or can't sign
  in: a `Status`/`Stopped` of `bureau-runtime`, shown by the programs, never printed by it.

## Build and test

```bash
# Companion
cd companion && uv sync && uv run pytest -q && uv run bureau doctor

# Rust companion
cd companion-rs && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cargo test --workspace -- --include-ignored   # + the parity test of the Rust and Python mock boards (needs uv; goes with Python)

# Firmware host tests (parsers, the hub session, the model, example messages; fuzzing, ASan/UBSan)
firmware/tests/build.sh

# UI simulator (same ui*.c as the firmware) → PPM screenshots
firmware/sim/build.sh
firmware/sim/build/sim out.ppm en [state] [tab]      # see sim.c header for states/env vars

# Firmware (needs ESP-IDF v6.1; built with 6.1.1)
cd firmware && idf.py set-target esp32s3 && idf.py build && idf.py size
```

The Python companion takes bug fixes only; new companion features go in `companion-rs/` (ADR 0005).
On Windows run cargo in WSL: antivirus blocks cargo's build-script exes.

The firmware's version is `MAJOR.MINOR.BUILD`: `BUREAU_VERSION` in `firmware/CMakeLists.txt`
by hand, the build number from the commit (`firmware/version.cmake`). Nothing to bump per
change; `-DBUREAU_BUILD=N` for a test image.

CI (`.github/workflows/ci.yml`) runs by itself for every pull request and every push to
`main`, testing only the half whose files changed (`protocol/` or the workflow: all three halves); a
change to docs alone starts nothing. The repository's Actions minutes are counted, so run
the checks above first. To test a branch that has no pull request, start it by hand with the
half that changed:
`gh api -X POST repos/Georgeos-Development-Good-Morning/Bureau/actions/workflows/ci.yml/dispatches -f ref=<branch> -f 'inputs[companion]=false'`
(inputs: `companion`, `companion_rs` (off unless set), `firmware`, `signed`, `macos`; `signed` builds that profile on any
branch, but only `main` signs it). Jobs that fail within seconds with no
steps were refused by the account's billing, not by the code: say so, don't retry.

On a network that blocks `dl.espressif.com` / the component registry, install
the IDF Python env with `idf_tools.py install-python-env --no-constraints`,
export with `IDF_PYTHON_CHECK_CONSTRAINTS=no`, and point `lvgl/lvgl` and
`espressif/mdns` (and `espressif/cjson`) at local clones with `override_path` in a scratch copy of
`main/idf_component.yml` (do not commit that).

Never flash hardware, touch eFuses, publish releases or push to other branches
without explicit approval.

## Hardware constraints (Waveshare ESP32-S3-Touch-LCD-7, docs/BOARD.md)

- 800×480 RGB565 panel, single frame buffer, ~39 Hz; GT911 touch; CH422G I/O expander.
- 16 MB flash (ESP32-S3N16R8, two 7 MB OTA slots in `partitions.csv`), 8 MB PSRAM.
- No clock chip, audio, backlight dimming or battery sense: `board_caps()` reports only
  `BOARD_CAP_SD`. Keep UI for the other caps hidden behind them (`BUREAU_CAPS=all` in the sim).
- `idf.py size` always shows the 16 KB IRAM row at 100%: overflow IRAM code spills into
  DIRAM. The real internal-RAM budget is DIRAM (157,830 B used / 183,930 B free static, ESP-IDF 6.1.1, 2026-12-05). Avoid new `IRAM_ATTR`
  code; it costs DIRAM. (`CONFIG_ESP_WIFI_RX_IRAM_OPT=n` would free ~10 KB, unmeasured on hardware.)
- LVGL heap lives in PSRAM (`lv_mem_psram.c`).
- Software rendering only: no blur, no per-frame full-screen redraws, avoid transform-scale
  animations, keep gradients small and static, prefer reusing objects to rebuilding.
- NVS is 24 KB: coalesce writes, never write on every UI event.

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

## Security requirements

- No secrets in logs, commits or screenshots (token, Wi-Fi password, API keys, calendar URLs).
- Default/empty token disables sign-in and OTA.
- Origin must match Host for browser-reachable endpoints (shopping API, WebSocket).
- The companion reaches the board directly, never through the system's proxy (`proxy=None`,
  an opener without proxies): `hello`, `pair` and the update's header carry the token.
- The board is trusted by pinning its own certificate (`companion/src/bureau/tls.py` and `companion-rs/crates/bureau-core/src/tls.rs`, ADR 0003):
  once saved, every connection is `wss://`/`https://` trusting that certificate alone, never a
  fallback to plaintext. The one place a certificate is read unverified is
  `tls.peek_certificate()` at pairing, before anything is sent, for the person to compare its
  fingerprint; nothing else may relax a TLS context.
- No TLS verification bypasses. No `shell=True` with any externally influenced string.
  (One documented exception: `bureau claude-statusline --then` runs the user's own
  status-line command, copied from their `~/.claude/settings.json`, through a shell —
  exactly as Claude Code itself would.)
- Known open trade-offs (port 80 still plaintext for companions paired before TLS, trust on
  first use at pairing, unsigned developer images) are listed in `docs/ENGINEERING_STATUS.md`.

## Agent skills

### Issue tracker

GitHub Issues on Georgeos-Development-Good-Morning/Bureau via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Default five-role vocabulary (needs-triage, needs-info, ready-for-agent, ready-for-human, wontfix). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: root `GLOSSARY.md` + `docs/adr/` (created lazily). See `docs/agents/domain.md`.
