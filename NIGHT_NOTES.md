# Night notes — 2026-11-30 → 12-01

## Questions for you

**Nothing blocking.** Decisions only you can make (I did none of these):

1. **Flash the new firmware?** Built and tested, not on the board. See "Start here".
2. **Push** `night/integration` (and/or the feature branches), then transfer the repo.
3. **170 bus stop:** which cross streets? (117 is set up; the 170 is not.)

## Start here (morning)

Everything is merged and green on **`night/integration`** (worktree
`C:\Users\GeorgeVogas\Projects\Bureau\.claude\worktrees\integration`, based on `main`):

| Check | Result |
|---|---|
| Companion tests | **581 passed**, 17 skipped, 1 xpassed |
| Firmware host tests (WSL, ASan/UBSan, fuzz) | **all pass**: hub 2.40M checks, security 377k, ota_consent 39, settings 19, model 494, session 286, fixtures 52 files/943 checks, layout, perf, shopping, weather |
| `idf.py build` (ESP-IDF 6.1.1) | **passes**; `bureau.bin` 0x1c2c20 bytes, 75 % of the app slot free; DIRAM 43.7 % used (192 KB free) |
| Simulator renders inspected | Agents (mixed, tokens, chart, extreme, none), Music (plain, lyrics, long + volume, Frost), update dialog (GitHub, older/Frost), Settings, Settings > Computer, Home (all/offline/bare), Transit |
| `bureau doctor` with your real config | runs; capabilities include `transit` |

To try it:

```powershell
cd C:\Users\GeorgeVogas\Projects\Bureau
git log --oneline main..night/integration      # what's in it
git push origin night/integration               # when you're happy (I didn't push)
# firmware image: .claude\worktrees\integration\firmware\build\bureau.bin
cd .claude\worktrees\integration\companion
uv run bureau update ..\firmware\build\bureau.bin   # needs your OK; see warning below
```

**Firmware warning:** flash the *integration* image, not a single feature branch's image
(settings-bit numbering, see Decisions). After it is on the board, **every later
`bureau update` needs a tap on Allow on the board** (Settings > Computer > Confirm updates
here turns that off).

**Companion:** your running companion is still the main checkout on `feat/transit-app` —
untouched tonight. To switch to everything, merge `night/integration` into the branch you run
from (or check it out in the main checkout), then restart the companion.

## What's finished (on `night/integration`)

| Feature | Branch | Notes |
|---|---|---|
| Transit app source (117 at O'Brien/Salaberry, mornings) | `feat/transit-app` | live in your running companion already |
| 1. Token totals + 7-day chart | `feat/agents-extras` | "Tokens" pill on the Agents page; reads `~/.claude/projects` counts only; `[claude] token_stats = false` turns it off |
| 2. Pace forecast | same | "Runs out ~10:32" / "Lasts until reset" under each bar |
| 3. Quieter done alerts | same | `[claude] done_delay_s` (30); cleared when the session's terminal is in front |
| 4. Show on PC | same | "Show" button per session, board names only the session id |
| 5. Debug pages | `feat/board-debug` | `/debug/screenshot`, `/debug/perf`; Settings > Computer > Debug pages (off); `bureau screenshot`, `bureau perf` |
| 6. Installer + tray + companion self-update | `feat/windows-installer` | `bureau tray`, `bureau self-update [--check]`, `companion/release/` (PyInstaller + Inno Setup) |
| 7. Allow on the board + GitHub firmware updates | `feat/allow-and-queue` | `bureau check-update`; offline queue: nothing was actually lost (documented) |
| 8. Synced lyrics (opt-in) | `feat/lyrics` | `[media] lyrics = true` |

## What broke / not verified

- **Nothing failing** on the integration branch.
- Fixed tonight: my own transit-find syntax error (earlier), a `-Werror=format-truncation` in
  the pace caption (A), two merge leftovers in the UI (see log).
- **Not verified (needs you or the board):**
  - Setup `.exe`: Inno Setup isn't installed → `winget install JRSoftware.InnoSetup`, then
    `companion\release\build.ps1`. The PyInstaller part built and `bureau-cli.exe doctor` ran.
  - The tray app (`Bureau.exe`) never launched from an agent (Access denied) — try it by hand.
  - On the board: screenshot pixel order, 768 KB screenshot vs. WebSocket, the Allow dialog's
    800 ms wake guard, raising a terminal window that's behind another app, several tabs in one
    Windows Terminal.
  - Auto update end to end: no GitHub release exists yet (`release-draft.yml` makes a draft;
    not run). Unsigned images are refused by a signed-profile board (message is clear).
  - Old companion → new board update waits up to 60 s inside `/update` (holds the web server).

## Decisions I made (and why)

- **Integration in a separate worktree**, so the companion you're running wasn't touched.
- **One firmware build on the merged branch** instead of trusting per-branch builds (4 parallel
  builds starved the machine; the merged image is the one that matters).
- **Settings bit clash:** B (`SET_DEBUG`) and D (`SET_CONFIRM_UPDATES`) both took bit 31, the last
  of the single `uint32_t` in NVS. Confirm updates keeps 31 (security, default on); Debug pages is
  bit 32 in a new NVS key `set_bits2`. Old firmware reads only `set_bits` → rollback-safe.
  An automated security review flagged "bit reinterpretation fail-open"; not applicable because no
  firmware that saved bit 31 ever ran on a device (`main` has 31 bits; branch images never flashed).
- **One repo constant:** `updates.RELEASES_REPO` (firmware) is now also used by `selfupdate.py`.
  Repo move = one line, or `[updates] repo = "org/Bureau"` in config.toml.
- **UI fixes after inspecting renders:** 4 px above "WEEKLY LIMITS" (pace caption touched it); the
  "Run bureau pair" note moved back under PAIRED COMPUTERS.
- Kept both draft-release workflows (C's installer job in `ci.yml`, D's `release-draft.yml`); they
  could be combined into one release job later — your call when you set up Blacksmith.
- Stopped agent A after it finished (its leftover background build kept waking it).

## After the repo transfer (to do)

`git remote set-url origin …`; `RELEASES_REPO` in `companion/src/bureau/updates.py`; links to
`gvogas/Bureau` in README/docs/AGENTS.md (incl. the `gh api …/dispatches` line) and
`docs/agents/issue-tracker.md`; `runs-on:` lines in `.github/workflows/*.yml` for Blacksmith
(Windows installer job may need to stay on GitHub runners if Blacksmith has no Windows).

## Branches

`night/integration` (everything) ← `feat/transit-app`, `feat/agents-extras`, `feat/board-debug`,
`feat/windows-installer`, `feat/allow-and-queue`, `feat/lyrics`. None pushed. Agent worktrees are
under `.claude/worktrees/` (can be removed with `git worktree remove` once you've pushed).

## Log

- Evening: `feat/transit-app` committed (deps upgrade + Transit app source). 117 configured.
- Merged in order transit, C, B, A, A-fix, E, D; conflicts were additive except the settings bit.
  Tests after each merge: 498 → 534 → 550 → 581 companion; host tests all green each time.
- Firmware build of the merged image passed; renders inspected; two UI fixes; rebuilt, retested.
- Installed the `archify` / `archify-pr` skills (your request). Note: archify is "proactive" by
  default (may make explainer pages unasked); `[archify explainer: on-demand]` in
  `~\.claude\CLAUDE.md` limits it to requests. Its finalize step checks for updates online.
