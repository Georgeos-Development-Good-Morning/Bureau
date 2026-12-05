# Architecture pass 4: handoff

Stopped on 2026-12-05, at your request, before any branch finished. This file says what each
branch is for, how far it got, and what is left. Nothing is merged into `dev`, pushed or flashed.

- The review this came from (candidates, before/after diagrams):
  `%TEMP%\architecture-review-20261205-pass4.html`. It may be gone after a temp cleanup; this
  file repeats what matters.
- Every branch starts at `dev` = `3fc73eb` (after pass 3).
- Commits whose message starts with **`WIP:`** hold work the agent had written but not yet
  committed when it was stopped. **No test run on that work is confirmed.** Treat them as drafts:
  build, test and review before trusting them.
- Each branch still has its worktree under `C:\Users\GeorgeVogas\.t3\worktrees\Bureau\`, listed
  by `git worktree list`. You can carry on there, or check the branch out anywhere.

## Status at a glance

| # | Branch | Head | Committed before the stop | WIP commit | Tests |
|---|--------|------|---------------------------|-----------|-------|
| 1 | `refactor/sim-scenarios` | `bdcd05c` | Scenario table, sweep, `--asan`, `BUREAU_DATE`, rail geometry from `ui_settings.c` | CI, AGENTS.md, glossary | Not confirmed |
| 2 | `refactor/light-view` | `300f69c` | Nothing | All of it | Not confirmed |
| 6 | `refactor/hub-sockets` | `24e474b` | Pure socket table plus host tests | `hub_server.c` uses it; `diag.c`; ADR 0001 note | Not confirmed |
| 3 | `refactor/integration-reports` | `9ac13dc` | Nothing | All of it (21 files) | Not confirmed |
| 4 | `refactor/companion-update` | `4b12391` | Companion update module, signing out of the library, tray uses it | Glossary and status | Not confirmed |
| 5 | `refactor/board-slots` | `e664906` | All of it, docs included | None | Not confirmed (looked complete) |
| 7 | `refactor/claude-tracker-split` | `aad4de1` | Built on board-slots | The split itself (`claude_tracker/` submodules) | Not confirmed |

Suggested order to finish: **5 → 7 → 1 → 6 → 2 → 3 → 4**, from most finished to least.

## Decisions already made (don't reopen without reason)

- **#1:** the scenario table is `firmware/sim/scenarios.txt`. One sweep script writes and checks a
  committed `renders.sha256`. `BUREAU_DATE` freezes the day and `BUREAU_CLOCK=9:41` the hour.
  `asan_sweep.sh` reads the same table.
- **#2:** a pure `ui_light_view.c` (no LVGL) with a host test. The before/after render sweep must
  be byte-identical, so the wording does not change.
- **#3:** opening an integration returns a report as well as the integration: the state is on,
  off (not configured) or unavailable on this computer, with lines saying why. The assembly
  collects the reports and `doctor` prints them. The tray gets the data but no new UI.
- **#4:** one companion update module owns the skip state, the check and the install verdict. The
  state files keep their names and formats on disk (`update-state.json`, `updates-state.json`).
  Release signing moves out of the shipped library; only verification stays in it.
- **#5:** one `bureau-core` board slots module (`board_slots.rs`) owns every text limit. The
  companion's ID rule now rejects **all** control characters: C0, DEL and C1 (U+0080–009F). The
  mock board stays independent and keeps mirroring the firmware.
- **#6:** a pure `hub_sockets.c` with the clock and the shutdown passed in. Diagnostics move out
  of `hub_server.c` (into `diag.c`).
- **#7:** an internal split only. `Tracker`'s interface does not change.

## Per branch: what it is for and what is left

### 1. `refactor/sim-scenarios`: simulator scenarios as one named table
- **Problem:** about 50 `getenv` calls in `sim.c`, explained only in its header comment. Every
  pass rebuilt the render sweep by hand. Baselines went stale because the date wasn't frozen.
  `sim.c` copied geometry from `ui_settings.c`.
- **Left:**
  - Check the WIP commit (the `ci.yml` change, AGENTS.md, glossary).
  - Run the sweep twice to prove renders are deterministic, then bless `renders.sha256`.
  - Confirm `firmware/tests/build.sh` passes.
  - Decide whether CI runs the sweep, only if it is cheap and deterministic on Linux.
  - Add the docs/ENGINEERING_STATUS.md entry if it is missing.

### 2. `refactor/light-view`: how a light reads on the board, as pure rules
- **Problem:** captions such as "Setting 50 %…" and "N not responding", and the group-tap rule,
  live inside LVGL code in `ui_lights.c` (`card_show`, `request`, `group_all_on`), so nothing
  tests them.
- **Draft content:** `ui_light_view.c/.h`, `tests/test_light_view.c`, edits to `ui_lights.c` and
  `ui_home.c`, and the three build lists.
- **Left:**
  - Build it, and run the host tests under ASan/UBSan.
  - Render the Lights and Home views before (on `dev`) and after, on the same day, and confirm
    the sha256 sums match.
  - Check the DIRAM cost.
  - Add the status entry.

### 6. `refactor/hub-sockets`: the socket table out of `hub_server.c`
- **Problem:** the rules that stop a reused socket number from closing the wrong connection
  (`conn_gen`) and the per-socket deadlines sat in the untestable server code.
- **Committed:** the pure module plus host tests.
- **WIP:** `hub_server.c` uses the module, `diag.c/.h` holds the diagnostics, and `debug_web.c`
  and `ota_ask.c` are updated.
- **Left:**
  - Run the host tests.
  - Run `idf.py build` and `idf.py size`; compare DIRAM with the baseline in AGENTS.md
    (157,830 B used).
  - Check `firmware/sim/build.sh` if the sim compiles any moved code.

### 3. `refactor/integration-reports`: each integration says why it is absent
- **Problem:** `open()` returns `None` with no reason, so `doctor.rs` works out each
  integration's decision again (`lights_lines` and `claude_lines` repeat `cfg!(windows)` and
  `Unsupported`, and `claude_lines` builds a throwaway Tracker).
- **WIP content:** every `integration/*.rs`, `assemble.rs`, `doctor.rs`, the runtime's HTTP
  adapters, and the tests.
- **Left:**
  - Get the three cargo checks green.
  - Compare `doctor` output before and after with a test config.
  - Remove the tests that only mirror the old derivations.
  - Check that the tray app still builds.

### 4. `refactor/companion-update`: one companion update module (**security-sensitive**)
- **Problem:** the skipped-version lookup is copied in the CLI and the tray, there are two state
  readers, the install decision exists only in the CLI, and the release-signing code ships in
  the library.
- **Committed:** `companion_update.rs`, `update_state.rs` and `release_signing.rs`; the CLI and
  the tray (`update_check.rs`) use them.
- **Left:**
  - Get the three cargo checks green.
  - Check the tray app with clippy for the gnu target. The agent was running
    `cargo clippy --manifest-path app/src-tauri/Cargo.toml --target x86_64-pc-windows-gnu`
    when it was stopped.
  - Check that `board_info.rs` (which also reads `"skipped"`) uses the module.
  - Fable security review: signature verification must not weaken.

### 5. `refactor/board-slots`: the board's slot limits in one module (**security-relevant**)
- **Problem:** about eight constants were copied by hand from the firmware, and the ID rule had
  drifted (`shortcuts.rs:104` used `is_control`; `lights.rs` only checked below 0x20 and 0x7F).
- **Committed:** `board_slots.rs`; providers and the CLI use it; a full-slots example message is
  checked by both halves; PROTOCOL, GLOSSARY, AGENTS and status updated.
- **Left:**
  - Run the cargo checks and the firmware host tests.
  - List every place where the stricter ID rule changes behaviour.
  - Fable security review.

### 7. `refactor/claude-tracker-split`: split agent sessions from plan usage (on top of #5)
- **WIP:** `claude_tracker/{sessions,usage,store}.rs`. It is unclear whether `claude_tracker.rs`
  was already slimmed or whether code is duplicated; check this first.
- **Left:**
  - Finish the split with the public interface unchanged and tests moved beside their code.
  - Run the cargo checks.
- **Note:** this one was rated Speculative. It is fine to drop it.

## How to check each half

```bash
# Rust (in WSL only: Trend Micro blocks cargo on Windows)
cd companion-rs && CARGO_TARGET_DIR=$HOME/bureau-target cargo fmt --all --check \
  && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
# Any run that starts the companion: BUREAU_KEYRING_SERVICE=bureau-test-x and a temp
# BUREAU_CONFIG_DIR, or it reads your real secrets from the keychain.

# Firmware host tests (WSL, CRLF stripped)
wsl -e bash -c "cd /mnt/c/<checkout>/firmware/tests && sed 's/\r$//' build.sh | bash -s"
# Simulator (WSL): same pattern in firmware/sim. A new worktree needs build/lvgl symlinked
# and build/liblvgl.a copied from the main checkout, and the same for tests/build/cJSON.
```

## After the code is done

1. **Reviews:** a code review on every branch, and a fable security review on #4 and #5. Check
   each finding against the code before fixing it; push back where a finding is wrong; fix one
   at a time and re-run the checks after each.
2. **Merge into `dev`** one branch at a time, only with your OK. Expect conflicts in two pairs:
   - #2 and #6 both edit `CMakeLists.txt`, `tests/build.sh` and `sim/build.sh`.
   - #3 and #5 both edit `bureau-providers/src/lights.rs`.
3. **Board tests** (you offered to help):
   - **Companion** (#3, #4, #5). Build the installer from `dev` in WSL with
     `companion-rs/installer/build.sh`. Quit Bureau.exe on your PC, install the new build and
     start it, then check:
     - `bureau doctor` with your real config;
     - the tray's update check and "skip this version";
     - your lights and shortcuts still work under the stricter ID rule.

     Trend Micro may need its exceptions again.
   - **Firmware** (#2, #6, and pass 3, which was never flashed). Flash only with your explicit
     OK. Then check:
     - connecting, reconnecting and one companion taking over from another;
     - a socket that never signs in is closed after its deadline;
     - tapping a light and a group, a light that doesn't respond, and "Setting 50 %…".

     Pass 2's three owed board checks can go in the same session.
