# Engineering status

Last updated 2026-11-25. Nothing below has been run on a physical board unless it
says so; "verified" means host tests, the LVGL simulator or an ESP-IDF build.

## Completed

**Security and reliability (firmware)**
- JSON nesting depth bounded before parsing (an unauthenticated client could overflow
  the server task's stack and reboot the board).
- Default/empty token disables sign-in and OTA (now enforced: before, `change-me` still
  signed in). Constant-time token compare, 1 s lockout after a wrong token or pairing code.
- Pairing (`pair.c`, `bureau pair`): the board shows a 6-digit code (Settings > Computer,
  or by itself when nothing can sign in); a right code gets a fresh 32-byte token from the
  hardware RNG, stored in NVS (≤ 4 computers, Unpair in Settings) and in the OS keychain.
  Code only while on screen, 2 min, single use, 5 wrong codes → burned + 60 s lock.
  The menuconfig token keeps working. Protocol: `pair` / `paired`, errors `bad_code`,
  `pair_closed`, `pair_locked`.
- DNS rebinding: every shopping request, and every browser WebSocket handshake, must carry
  a Host of `<hostname>.local`, `<hostname>` or the board's IP (421 otherwise);
  `/update` refuses any request with an `Origin` header.
- Signed OTA updates as an **opt-in** profile (`firmware/sdkconfig.signed`: RSA-3072,
  no Secure Boot, no eFuses; build unsigned, sign with `tools/signing.sh` or the
  `firmware-signed` CI job when a `BUREAU_SIGNING_KEY` secret exists). Shipped defaults stay
  unsigned. See docs/SECURITY.md.
- On-screen Wi-Fi: up to 5 saved networks (`wifi_store.c`, NVS, never logged), tried in
  range by last success then RSSI, menuconfig network last; set-up screen (scan, keyboard,
  connecting/failure states) from Settings > Wi-Fi and by itself after 30 s without a network.
- Companion `bureau autostart --enable/--disable/--status` (LaunchAgent / HKCU Run with
  pythonw / systemd user unit; no admin). A tray icon is future work.
- OTA: Bureau project-name check, streamed erase, stall abort, image confirmed only after
  Wi-Fi + server up for 30 s (rollback enabled).
- Origin must match Host for shopping POSTs and the WebSocket handshake; shopping API
  rate-limited; NVS writes coalesced (≤ 1 per 3 s, skipped when unchanged).
- Every parser is a pure `hub_parse_*()`: finite-number clamping, UTF-8-safe truncation,
  control characters stripped. Wi-Fi reconnect backoff.

**Companion**
- Calendar feeds were never fetched on machines up < 30 min (monotonic-clock bug) — fixed.
- Every loop isolated; providers run in bounded worker threads with backoff; one failing
  integration can't block stats/heartbeat or end the process.
- Secrets redacted from logs and `bureau doctor`; unavailable stats sent as null;
  download size caps; media re-sent after reconnect.
- New optional `media.accent` (`#RRGGBB` from album art), parsed by the board.
- Protocol additions (all optional): seek and volume (`can_seek`, `can_volume`, `volume`;
  the board shows a request as pending until confirmed), `action_result` for shortcuts and
  media controls ("Started" / "Failed · reason"), site `state` separating "check failed"
  from "down", and `art_max` so covers arrive at 352 px and are drawn 1:1 on Music.

**Claude Code integration**
- Hooks + status line → `bureau claude-hook` / `claude-statusline` → private spool folder
  → companion tracker → `claude` message. Only session id prefix, project folder name,
  tool name and rate-limit numbers leave Claude Code; never prompts, tool input or replies.
- Board: Claude page (usage rings, up to 4 sessions), attention dot, Home status line and
  tile while a session needs approval or is waiting, one toast per new permission request,
  a line on Standby. Plan usage shows "—" unless Claude Code reports it (Pro/Max only).

**UI redesign**
- Design system: `ui_theme` (tokens, Midnight/Aurora/Frost themes), `ui_comp` (shared
  components), `ui_nav` (dock, All apps sheet, headers, attention dots), one file per page.
- Bento Home; capability-aware dock (offline shows only apps that work without the PC);
  Standby (`ui_ambient.c`: digital/analog faces, night variant, tap exits without
  activating controls); System with load-reactive gauges and Performance mode; Music
  tinted by the artwork accent; Lights/Shortcuts/Shopping/Transit/Agenda/GitHub/Settings
  redesigned with empty, stale, offline and error states.
- Honest device state: light requests show pending → confirmed / "No response" (5 s) /
  "Sent" for unverifiable integrations. Shortcuts say "Sent", never "Done".

**UI architecture and memory (firmware)**
- Lazy pages: only Home (and the dock and "All apps" sheet) is built at boot; every other
  page is built the first time it is opened and kept. Pages draw everything from `g_ui` when
  built and get `event` calls only while built; state they must keep current while unbuilt
  (light request timeouts, transit data age, GitHub wait timer, "ever saw a Claude session",
  the media-result toast) lives behind a new `model` hook that sees every event and never
  touches objects. A theme / language rebuild builds only Home and the open page.
  Boot object count 1,085 → 232 (simulator, everything connected).
- Accent colour fade goes around the colour wheel (`ui_mix_hue`, integer HSL, shortest
  hue path) instead of through grey: orange → blue keeps ≥ 67 % saturation mid-fade
  (was 7 %), red → green ≥ 50 % (was 25 %).
- Pure, host-tested layout module `ui_layout.c` (Home's tile selection / priority / widths,
  the balanced 1–6 grid). Shared components promoted to `ui_comp`: status chip with dot
  (`ui_chip_*`), brightness fill slider (`ui_fill_slider*`), request tracker with timeouts
  (`ui_req_*`, used by Lights and Shortcuts), scroll pile (`ui_scroller`, `ui_scroll_pile`);
  the page-local copies are gone. Verified pixel-identical on 83 simulator renders.
- Battery groundwork: `board_power_get()` (`board_power.c`, "not present" on the 4.3B);
  Home shows level / charging right of the dock only when a battery is reported
  (simulator: `BUREAU_BATTERY=57,charging`). The 4.3B backlight is on/off only (docs/HARDWARE.md).

## Test results (2026-11-25, this container)

| Check | Result |
|---|---|
| `companion: uv run pytest -q` | 136 passed |
| `firmware/tests/build.sh` (ASan/UBSan, fuzzing) | 1,935,415 hub + 227,030 security + 66 shopping + 139,629 layout checks pass |
| `firmware/sim/build.sh` (incl. `test_shopping`) | builds with `-Wall -Wextra`, tests pass |
| ASan simulator sweep: 14 views × {all, offline, bare}, FR; 83-render reference set | clean |
| ASan random sweep (`BUREAU_SEQ`: 1,100 runs of random page orders, theme / language switches with some pages built, offline / online, taps) | clean |
| Pixel diff before/after the UI refactor + lazy pages (83 renders, `compare -metric AE`) | 0 px (the battery render differs on purpose) |
| ESP-IDF v5.5 `idf.py build` (esp32s3) | 0 warnings |

## Performance baselines (static, from `idf.py size`)

| Build | Image | DIRAM used / free |
|---|---|---|
| Before this work (f0b8463) | 1,622,923 B | 133,231 / 208,529 |
| Before lazy pages (10c7685) | 1,724,495 B | 147,487 / 194,273 |
| Now | 1,726,599 B (+2 KB) | 147,503 / 194,257 |

OTA slot is 7 MB, so ~76% headroom. LVGL object counts (simulator, everything connected):
232 on screen at boot (Home 146 + dock/sheet; was 1,085 with every page built), 1,087 with
every page opened. Per page: System 62 (112 in Performance mode), Music 50, Shortcuts 74,
Lights 97, Shopping 68 (192 with 40 items), Transit 123, Agenda 116, GitHub 74, Claude 88,
Settings 101, Standby 24–47 (top layer, only while shown). Offline boot: 227.

Not measured (needs hardware): frame time of page/sheet transitions, touch latency,
heap/PSRAM at runtime, largest free block, task stack high-water marks, boot and
reconnect time, Wi-Fi throughput with `CONFIG_ESP_WIFI_RX_IRAM_OPT=n`.

## Known issues and technical debt

- No transport encryption: the token travels in clear in `hello`, `paired` and the OTA header.
  The opt-in signed-update profile stops a sniffed token from installing foreign firmware;
  it is off by default and untested on hardware (docs/SECURITY.md lists the bench test).
- Physical access: NVS (Wi-Fi passwords, tokens) is not encrypted; no Secure Boot.
- Hidden-SSID networks can't be added on screen (only via the menuconfig network).
  The keyboard is QWERTY with digits on the first layer (no AZERTY layout).
- Wi-Fi auto-connect, pairing over a real socket and the set-up screens on the panel are
  verified in host tests / simulator only.
- Calendar URLs stored in plain text in `config.toml` (mode 600, warning if readable).
- Standby idle delay fixed at 2 min.
- Pages, once opened, stay built until the next theme / language change (no idle eviction).
  Worst case is the old all-built count (~1,090 objects).
- The battery indicator and the lazy first-open of a page are unmeasured on hardware
  (first-open build time on the ESP32-S3 is a few LVGL object creations, not profiled).

## Architectural decisions

- Hybrid of the three concepts in `firmware/sim/concepts/`: Concept B's bento + dock,
  Concept A's typographic restraint as the default theme, Concept C's load-reactive gauges.
- Themes swap tokens and rebuild pages from the shared model (`g_ui`); pages never hold
  colours or strings across a rebuild.
- Artwork colour extraction happens on the companion, not the ESP32.

## Remaining hardware validation

Display performance and tearing during transitions, touch accuracy and gesture conflicts
(sliders vs page swipes), Standby/sleep/wake behaviour, OTA update + rollback end to end,
long-running heap stability, Wi-Fi reconnection after router restart, night-mode legibility.
