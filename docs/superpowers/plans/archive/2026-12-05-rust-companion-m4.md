# Rust companion M4: Windows parity, then remove Python

Spec: `docs/superpowers/specs/2026-12-03-rust-companion-design.md`, section "M4". Done when every
Python subcommand and feed has a Rust equivalent on Windows or a recorded decision to drop it,
`git ls-files '*.py'` is empty, and CI no longer installs Python except inside the ESP-IDF jobs.

The user's config (2026-12-05) uses shortcuts, lights (five Govee LAN lights and one Govee
Bluetooth strip, H6102), GitHub, Claude and the Transit app. Lyrics, countdowns, files and STM are
not configured, but are ported for parity.

## Decisions taken while planning

- Order by what the user feels first: the Bluetooth strip (a regression since the Rust app was
  installed on 2026-12-04), then commands, then feeds nobody here uses, then the mock board, then
  deletion. Deletion is a separate final commit.
- Bluetooth through WinRT (`Windows.Devices.Bluetooth`, GATT) with the `windows` crate, not a
  wrapper crate (the user's rule: each OS's own API). macOS/Linux Bluetooth moves to M2/M3.
- Commands the tray app already covers are recorded as covered, not ported as CLI commands:
  `autostart` (tray setting), `set-*-key` (settings window's secret door), `tray` (Bureau.exe).
  `init` is ported (a CLI user without the tray needs it).
- The Rust mock board keeps hand-written CHECKS from PROTOCOL.md (never the companion's serde
  types) and must agree with the Python one on every fixture before the Python one goes.
- Tests that need a live device (Bluetooth strip, the board) are `#[ignore]` and read-only, or
  described for the user's next test run; no agent sends commands to real lights or the board.

## Steps

1. **Govee Bluetooth** (`bureau-providers/src/govee_ble.rs` + `windows/ble.rs`): port
   `companion/src/bureau/providers/common/govee_ble.py` (packet format, keep-alive, on/off,
   brightness, colour, `via: "bluetooth"`, the "held by the Govee app / out of range" link states,
   reconnect and backoff) as a `LightKind` replacing `Unsupported::govee_ble`. Pure packet and
   state code tested without hardware; one `#[ignore]` read-only scan test.
2. **Board debug commands**: `screenshot` and `perf` (`debug.py`) against the board's debug
   endpoints over the pinned TLS client; tested against the mock board's endpoints.
3. **Setup commands**: `claude-setup` (`claude_setup.py`: edits `~/.claude/settings.json` safely,
   idempotent, backup), `omp-setup`, `transit-find`, `govee-scan` (`govee_setup.py`), `init`.
   Every file edit tested on temp homes; nothing touches the real `~/.claude` in tests.
4. **`doctor` warnings** (issue #10): two companions on this machine, last `diag` below -67 dBm,
   multicast leaving through a VPN adapter while Govee lights are configured.
5. **Feeds**: lyrics (`[media] lyrics`), countdowns, files — same messages as PROTOCOL.md, same
   timing rules as `feeds.py`; mock-board e2e for each.
6. **Rust mock board** (`bureau-mock-board` crate or binary): same CHECKS per message type as
   `tools/mock_board.py`, `--tls`, update endpoints; the Rust e2e tests switch to it; a test runs
   both mock boards over every fixture and requires the same verdicts.
7. **Remove Python**: delete `companion/`, the Python CI job (keep Python only inside ESP-IDF jobs),
   update AGENTS.md, README, docs, ADR 0005, GLOSSARY.md; record each Python subcommand's Rust
   equivalent or drop decision in `docs/ENGINEERING_STATUS.md`.
8. **Verify**: fmt, clippy (linux + windows-gnu), all tests, e2e against the Rust mock board,
   firmware host tests (fixtures still read), a Fable security review of the file-editing
   commands and the Bluetooth code; a fresh installer for the user's test run.
