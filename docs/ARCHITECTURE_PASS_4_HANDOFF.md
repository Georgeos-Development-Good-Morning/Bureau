# Architecture pass 4: done, board tests left

Stopped on 2026-12-05 with every branch unfinished; finished, reviewed and merged into `dev` on
2026-12-11. What each step does is in docs/ENGINEERING_STATUS.md (one entry per step, newest
first). Nothing is flashed or installed yet: the board tests below are what is left.

| # | Step | Merged | Review |
|---|------|--------|--------|
| 5 | Board slots: every text limit in `bureau-core/src/board_slots.rs`; the id rule refuses C0, DEL and C1 | `dc00955` | Antigravity |
| 1 | Simulator scenarios (`firmware/sim/scenarios.txt`) and the render sweep (`sweep.sh`, `renders.sha256`) | `0a90046` | Antigravity |
| 6 | The web server's socket table, pure and tested (`hub_sockets.c`); diagnostics in `diag.c` | `022b4a8` | Antigravity |
| 3 | Integration reports: each integration says why it is absent; `bureau doctor` prints them | `68abf9e` | Claude |
| 4 | One companion update module; release signing out of the shipped programs | `02e54be` | Claude (fable, security) |
| 2 | The light view: how a light reads, as pure rules (`ui_light_view.c`) | `00954b3` | Claude |
| 7 | The Claude tracker split into sessions, usage and store (`claude_tracker/`) | `835c152` | Claude |

Verified on the merged `dev`: Rust fmt, clippy `-D warnings`, every workspace test, the tray
app's clippy for x86_64-pc-windows-gnu; the firmware host tests; the 408 simulator scenarios
equal `renders.sha256` and the ASan sweep is clean; `idf.py build`. Steps 2 and 6 add no
internal RAM (DIRAM 159,350 B, as before them).

## Board tests (to do)

**Companion** (steps 3, 4, 5, 7). Build the installer from `dev` in WSL with
`companion-rs/installer/build.sh` (it now also refuses to build if a shipped program would carry
the release-signing code). Quit Bureau.exe, install the new build and start it; Trend Micro may
need its exceptions again. Then:

- `bureau doctor` with your real config: every integration has a line (Lights, Claude, Transit,
  GitHub, Countdowns, Uptime, Shortcuts, Media), and the facts match what you have set up;
- the tray's update check, and "skip this version";
- your lights and shortcuts still work (the id rule is stricter: an id with a control character
  is now left out, which no hand-written config should have);
- Claude sessions and plan usage still show on the board (step 7 moved that code).

**Firmware** (steps 2 and 6, and pass 3, which was never flashed). Flash only when you choose
(`bureau update` over Wi-Fi or `idf.py flash` over USB). Then:

- connecting, reconnecting, and one companion taking over from another;
- a socket that never signs in is closed after its deadline (5 s);
- tapping a light and a group; a light that doesn't respond ("No response"); dragging a level
  ("Setting 50 %…"); All off;
- pass 2's three owed board checks can go in the same session.
