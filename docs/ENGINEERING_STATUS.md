# Engineering status

Last updated 2026-12-25. Nothing below has been run on a physical board unless it or
"Board session (2026-12-24)" says so; "verified" means host tests, the LVGL simulator or an ESP-IDF build. Entries are
newest first; the branches they name are merged and deleted.

## Board session (2026-12-24, `dev` f41cf8f)

Firmware 0.2.8589 (signed profile) and the companion built from the same commit, on the real board. Read
from its USB log and the companion's log, or seen by the owner ("owner").

Passed:

- **Signed updates.** On 0.2.8447, after Allow: an unsigned image and one signed with another key got `400 not
  signed with this board's key`; no restart. The right key was accepted.
- **The update to 0.2.8589:** on trial, then kept; still paired on the first boot; a setting and a shopping
  item kept. The question names the computer, the version and the signature check (owner).
- **Rollback (#5)**, with images made to fail 10 s after the start. A crash: the old firmware ran again 1 s later.
  A screen task that spins: the task watchdog restarted it after 32 s. A screen task that waits for ever: `ota.c`
  restarted it at 120 s. The companion was back 8 to 12 s after each.
- **Kept:** two good images, "firmware confirmed" 31 s after the start; a step back with `--force`, shown as older (owner).
- **Saving:** a power cut about 5 s after a setting and a shopping edit (owner); a shopping item added between "update
  written" and the restart. `saver` leaves 2,268 to 2,380 of its 4,096 bytes unused.
- **Pairing:** Unpair signs the computer out at once; "Make new identity" (key in 318 ms) forgets every computer and
  keeps the shopping list, settings and Wi-Fi; the companion refuses the new certificate until paired again.
- **Lights:** a LAN light and a Bluetooth one flashed for an agent and went back to their colour and to off (owner).
- **"Sleep with the computer":** the board follows the monitor; the touch that wakes it presses nothing (owner).
- Pages, lights, groups, shuffle and repeat, the mic key, a speed test, the shopping page on a phone, the Lights
  page of the settings window (owner). Port 80 serves the shopping page only.
- **Windows:** the installer over 0.4.0 (settings, keys, pairing and autostart kept), a second companion refused, the
  tray app's 63 tests.
- **The overnight run (#4):** 14 h from 21:31 on 2026-12-24, a `diag` a minute and the USB log. No restart, no watchdog,
  error or warning line. Free internal RAM was level (about 114.5 KB; the least ever free 48.5 KB, the largest block 47.1 KB);
  free PSRAM fell by about 12 KB of 5.5 MB in small steps over three hours of the morning, then stayed level. The web
  server's stack kept 6.6 KB unused. One drop, at 08:42: the companion had no answer for 40 s and was connected again 7 s
  later; the board's uptime ran on. Its cause isn't known.

Found (1 and 2 fixed on 2026-12-25 with host tests, not yet tried on the board; the others not fixed):

1. `pair` gave up after 5 s (`PEEK_LIMIT`), a limit that covered the name lookup too: `bureau.local` took up to 2.9 s and TLS
   0.8 to 1.9 s. One try failed that way.
   It now has the 10 s of every other connection to the board (`CONNECT_TIMEOUT`).
2. `update` failed after Allow with "No such host is known": the name was looked up again for the upload.
   `BoardHttp` now falls back to the address the board last answered from; the pinned certificate is checked as before.
3. After the light groups were saved in the window, one LAN light was "not found on the network" for 45 s and
   switching its group off timed out.
4. The restart after an update read `wdt` twice (from 0.2.8447, and from a test image) and was a software one
   the other times. The USB port dropped about 1 s after Wi-Fi stopped: `esp_restart()` may hang while shutting down.
5. ESP-IDF's Wi-Fi driver writes the network's name to the USB log.
6. A repository that has moved (HTTP 301) marks the whole GitHub feed as failing; lights outside the Govee key's
   account mark the whole lights feed so.
7. In the overnight run the companion's readings timed out and recovered, mostly from 06:45 on: network throughput 378
   times, the internet check 42. The computer was at 97 to 100 % CPU when it was measured, after the run, so a busy computer
   is the likely cause; the load during the run wasn't recorded.

Not tested:

- The router restarted, and a power cut of both (#12); joining from the set-up screen, a hidden network, AZERTY (#13).
- An update kept with the screen dark: the board only went dark after the confirmation.
- Idle-off, Standby and night mode on the panel (#6); bytes a minute while dark (#7); page eviction and "just this night" (#14);
  touch accuracy and frame times (#11); midnight with Weather or the agenda open.
- The wake-up touch on the Allow question and on an agent's alert; the shopping page left open over a restart, with a full
  list, and with the board unplugged; Wi-Fi receive code in flash against IRAM.
- What the panel showed at midnight in the overnight run (the board ran on; nobody looked at the date).

## Architecture review 7, the board (2026-12-24, `refactor/pass7-firmware`)

Host tests (ASan/UBSan), the simulator sweep and an ESP-IDF build; nothing here has met the board.

- **Wi-Fi view** (`ui_wifi_view.c`): Home's hint, Settings' Wi-Fi and About, setup and the self-test
  read one set of bars and words (-77 dBm and below is weak). About in the simulator now shows the address.
- **Every "All apps" line from its own page's view**; Home's caption reads "Shopping · N to buy" and
  its agent tile's detail is the Claude view's ("Bash · for 6 s"). Transit says "Normal service" only
  when all four lines are normal. The Agents line keeps its order: "Needs you", then "N working", then
  "Your turn".
- **Agenda view** (`ui_agenda_view.c`): the Agenda page, Home's tile and the "All apps" line agree.
- **Small leaks**: the "Allow?" button arms through `ui_press_guard`; one `ui_time_text`; "the clock is
  set" is `ui_clock_of()` everywhere.
- **One saver** (`saver.c`) behind the four Pending saves (settings, shopping list, saved Wi-Fi networks,
  the pairing book's removals): one task, stack 4096 B in internal RAM, priority 2, replacing the shopping
  list's task, the settings' LVGL timer, the pairing book's retry task and the net task's Wi-Fi retry.
  NVS keys and blob layouts are unchanged. The settings are now written by the saver, not the UI task.
  If the task cannot be made at boot (logged, asked for again every 5 s), the settings and the shopping
  list are written at each edit and the Wi-Fi list at once, as before; a refused pairing removal waits
  for `ui_save_all()`. With no saver at all (no memory for its locks) each owner writes itself. A
  double failure before a restart names the settings first, as before. The task logs, once, how much
  of its stack the first write left.

Board checks owed:
- [ ] Change a setting, add and tick shopping items, forget a Wi-Fi network, unpair a computer; restart
      from Settings: all four kept.
- [ ] The same, then a power cut ~5 s after the last edit: all four kept (shopping is due 3 s after the
      first edit, settings 2 s after the last, Wi-Fi at once and retried from 1 s).
- [ ] An update over Wi-Fi right after an edit: the restart saves first; the board comes back with it.
- [ ] An hour of use with edits: no watchdog, no "saver" error in the log.
- [ ] After the first write the log says `saver: stack: N of 4096 bytes never used`: N above ~1000
      (else raise `SAVER_STACK`).
- [ ] Home, Settings → About/Wi-Fi, setup's bars and the self-test show the same signal words.

## Architecture review 7, companion half (2026-12-24, branch `refactor/pass7-companion`)

The companion's tests, fmt and clippy; nothing here has met the board.

- **Claude's alerts flash the lights with no board signed in.** `Tracker::poll` hands back its
  `Alerts` (each once) and the integration's upkeep gives them to the flash; before, only the feed's
  `after` took them, so with no board a permission request went stale unflashed and the usage
  alert was marked done without a flash. `AlertSink` and the public `take_*` functions are gone.
- **Bluetooth lights flash.** A flash is ordinary taps now, for every kind: `LightKind::restorable`
  says what a light is to be put back to, `light_state::Borrow` decides the put-back taps (and
  what a tap meanwhile changes), and the LAN kind says its put-back twice, `RESEND_GAP` apart,
  unless the light was tapped in between. The lights are flashed and put back in parallel, so a
  Bluetooth write (seconds) holds up no other light. `Restore`, `colour_state`/`switch`/`show`
  and `Shared::asked` are gone. Board check owed: a Bluetooth light in `flash_lights` turns
  orange for a permission request and comes back to its colour (and off, if it was off), and a
  LAN light at the same time is not held up by it.
- **Review fixes (fable) to the two above.** The flash starts the lights itself (`FlashLights::new`;
  start is idempotent), so with no board the lights have been heard and can be flashed; before,
  only the lights feed started them and the headline case flashed nothing. The LAN put-back's
  second send repeats the first's commands instead of planning again (which woke the light it
  had just turned off). A board tap during a put-back wins: the borrow is kept until the put-back
  ends and each step checks it; a Bluetooth put-back is one exchange under the light's turn. A
  flash tap that failed is put back too, a failed put-back is tried once more (`PUT_BACK_RETRY`)
  and logged as a warning, and a light still not put back keeps its borrow for the next flash,
  which so puts back its own colour, not orange. Bluetooth flash taps wait at most
  `FLASH_EXCHANGE` (3 s) for the radio, so a board tap isn't starved. Lyrics report a failed
  lookup only while the track playing still waits for its lyrics, logged at info again. Smaller:
  `review` refuses lists longer than any layout before building from them; a Save while a
  group's rename is still being reviewed saves the name typed; a review error keeps what was
  drawn (with nothing drawn, a Try again); `bureau probe` says TLS and WebSocket are up before
  the sign-in again (`BoardLink::look_then`), so a failed `hello` still tells that much.
- **One retry cycle for web sources** (`web::Tries`, with `web::Failure`): try when due, settle
  what came of it with no lock held across the request. Transit, STM, the calendars, GitHub (its
  rate limit is a hold the cycle keeps, past any success), lyrics and Govee's scene lists all use
  it. Fixed by it: a refused Govee key was asked again every 10 minutes and the Status page showed
  nothing (now it stops and the lights feed says why); lyrics failures never reached the Status
  page; the calendars never said when the next try was. `Policy.backoff` is gone: the four feeds
  that set it always read Ok, so its branch never ran.
- **One look at the board** (`BoardLink::look`): connect, `hello` with `yield`, close, within a
  time given, for `bureau probe` and an update's checks; the companion names itself with one `Who`
  everywhere (pairing included). Fixed by it: an update's looks said the OS as Rust names it
  (`windows`) instead of `os_name()`. `ota::board_firmware` (no caller left) is gone, and the mock
  board's update test takes the grant by the rule `bureau update` follows (`Asked::grant`).
- **The board's last report is typed** (`board_info::BoardReport`): read from `board-diag.json`
  and asked by name (firmware, age, a fresh signal, "30 s ago"), by `doctor`, the Status page,
  the cover, `board-info` and `check-update`. Fixed by it: `doctor` warned of a weak signal from a
  report hours old (a report older than `STALE_S` now says nothing of the signal), and it wrote
  ages its own way; `debug` kept its own `kib`.
- **The tray app's layout editor asks the companion** (`light_layout::review`, the read-only
  `review_light_layout` command): the page keeps the draft and draws the review (board order,
  what reaches the board, why a field or a save is refused, a stale layout). Deleted from
  `app.js`: `MAX_ID_BYTES`/`MAX_NAME_BYTES`/`MAX_MEMBERS`, `idProblem`, `nameProblem`,
  `normalizeLayout`, `onBoard`, `idFromName` and the stale sentence (now `light_layout::STALE_NOTE`,
  also the save's refusal). A new group's id from a name no longer goes through NFKD: accented
  Latin letters are folded by a table, others become dashes. Check owed on Windows: `app-*.exe`
  from `app/win-build.sh` (web_page and the lib's tests don't start in WSL), and the Lights page
  in `Bureau.exe`: reorder, hide, a group's name refused while typed, a new group's id made from
  its name, an empty group refused at save, the stale line after a hand edit.
- **The skipped version lives in `companion_update`**: `update_state.rs` (a key/value file with
  one file, one key and one caller) is folded into it; `update-state.json`'s name, format, 16 KiB
  cap and foreign keys are kept, and its tests moved with it.
- **`Config.rest` is private**: the layout (`Config::light_layout`), the shortcut entries
  (`shortcut_entries`), which sections are written (`sections`, `has_section`) and the Claude
  folders (`ClaudeConfig::from_config(&Config, dir)`) are asked of the config; `light_layout::of_rest`
  and `lights::lights` are crate-only. No behaviour change.
- **A feed's round is one call** (`Feed::round(&Round) -> Result<Reading, String>`): `Round` says
  whether the screen is lit and why the reading must go again (`Again::Asked` for an action's
  refresh, `Again::Forgot` for the board's `forgot`); `Reading` carries the message, the frames
  after it, the next wait, the trouble and the Status page's detail. Gone from the trait: `screen`,
  `read`, `after`, `pace`, `trouble`, `resend`, `forgot` (14 methods to 8: name, label, policy,
  capabilities, begin, round, sent, remembered, end); from `MediaFeed`: `lit` and `held_back`;
  from core: `telemetry::describe` (the media feed says "Playing") and `standing::feed_label`
  (each feed's `label`). A refresh and a `forgot` are now told to the next round, which starts
  at once as before; a failed round keeps the feed's last pace. The runner calls four hooks
  under `caught` (begin, sent, remembered, end) instead of nine.

## Fixes from the review of `main...dev` (2026-12-24)

Host tests, the simulator (no render changed), an ESP-IDF build and the companion's tests; nothing here has met
the board. Behaviour is meant to be as it was, but for the command names.

- **Every text names the command that exists** on this computer: `claude-setup`, `omp-setup`, `govee-scan`,
  `pair` and `doctor` still wrote `bureau ...` by hand where the installed program is `bureau-cli`. A test reads the sources for it.
- **Bluetooth lights keep their state in `light_state::Light`** and take their turns from its `Turns`, as the
  LAN lights do; the second copy of those rules in `govee_ble.rs` is gone. Board check owed: tap a Bluetooth light twice quickly.
- **The tap ledger is asked by light id** (`ui_taps.h`); only its repaint masks are by place. Lights, GitHub,
  shortcuts and Agents hold a press through one `ui_held.c`.
- One keyed map (`per_key.rs`) under the feeds' and the lights' turns; `Lyrics::look` is one question instead of two.
- PROTOCOL.md says what a reinstalled version comes to and what a countdown's `date` is for.

## Fixes from the security and reliability review (2026-12-24)

Not flashed, no real Windows install. Checked with host tests, the simulator, an ESP-IDF build and the
real setup under Wine (a locked app, a staged program lost, a full disk, an interrupted setup).

1. **config.toml stays private on Windows** (`atomic.rs`, `private.rs`): each save made a file with the
   folder's permissions. Files `atomic::write` replaces are now created with the owner-only DACL.
2. **A new identity can't bring back old pairings** (`pair_store.c`, `tls_identity.c`): see
   [SECURITY.md](SECURITY.md). Firmware older than this doesn't know the binding: an identity it renews
   makes the next upgrade forget the computers paired since.
3. **Storage that won't mount is not erased by itself** (`main.c`): a trial image rolls back, any other
   shows a screen with "Erase saved data", which asks first.
4. **A press belongs to the computer it began with** (`ui_new_session`): held items and answers still
   awaited are dropped at each sign-in, so it can't start the same id on another computer.
5. **The update question claims no origin** (`ui.c`): it shows the name the sender gives, as such, and
   whether this build checks signatures. `X-Bureau-Source` is ignored.
6. **The setup replaces all files or none** (`installer/replace_file.nsh`).
7. **A failed save is reported with no saver too** (`save_all.c`): the direct writes are tried again
   before a restart, which is refused when settings or the shopping list still can't be saved.
8. **Calendar retries happen when they say** (`countdowns.rs`): the next reading follows the earliest one
   due, not always ten minutes.

## Fixes from the whole-repository review (2026-12-22)

Bugs older than pass 6, on top of it. Host tests, the simulator, ESP-IDF builds and CI's Windows runner;
nothing here has met the board or a person's own Windows.

**Installer and tray app**

- **`bureau-cli self-update` could not replace itself.** It waits for the setup, which can't overwrite a
  running program: exit 6 every time. A program in use is now moved aside (`<name>.<n>.old`) and
  the new one put in its place; the next setup or the uninstaller deletes it (all files together
  since 2026-12-24, below). The fix is in
  the setup, so an installed 0.4.x can update itself to the first release that has it. CI's Windows job installs, updates from the
  installed program and uninstalls with the real setup (`installer/test/run.ps1`).
- **Uninstalling takes Bureau out of Claude Code's and omp's settings**, whose hooks would otherwise call a
  program that is gone on every prompt. `claude-setup` and `omp-setup` no longer read `config.toml`, so a
  damaged one can't stop it, and the uninstaller says so when either refuses.
- **A folder picked by hand on the folder page** is held to the rules `/DIR=` was.
- **Quit could hang the tray app**: a status change waited for the main thread while the main thread
  waited for the companion to end. The drawing is handed over now, never waited for.

**Board**

- **Taps act on what was under the finger as it went down**: Agents' Show, GitHub tiles and pull requests,
  shortcuts, the dock, the shopping list, Home's status line (the lights did already). Scenarios
  `*-gone`, `press-status-changed`.
- **An update over HTTPS** gave up at the first 12 s pause: esp-tls reports a receive that timed out as
  `ESP_TLS_ERR_SSL_WANT_READ`, not httpd's timeout code. Board check owed: an upload at a weak signal.
- **Another computer signing in** clears what the last one sent, also when the board never saw that one
  go, and its pages wait anew. **A session's first `diag`** is due at once also on the last session's socket number.
- **A frame that fails half-way** closes its socket. **Settings** repaints on the UI task, not on
  the net task's 4 KB stack, when the Wi-Fi changes.
- **The charts** leave the seconds without a computer empty instead of joining what is either side.

**Companion**

- **Calendars**: an alarm's own title no longer replaces its event's; `UNTIL`, `COUNT` and `INTERVAL` of
  a yearly event count; a page that is no calendar (a sign-in page with a 200) is a failure and
  the events stay; a name whose lookup failed is never looked up again by the HTTP client, unjudged.
- **Media position** moves on from when the player said it (browsers say it only on play, pause, seek).
- **The microphone key** no longer says "muted" when one of the two default microphones would not open.
- **GitHub**: one failed hourly read no longer hides the Actions minutes for an hour (the last number stays
  6 hours, within its month, and a new month is asked about at once); saving repositories in the window keeps those it never showed.
- **A replaced companion** whose send fails reads what the board said first, and waits its turn.
- **A panic's text** is in neither the window nor the log, which says only that it happened (the tray app's
  log also says where).
- The mock board checks every text's length that PROTOCOL.md gives; CI tests every push to `main`
  and builds with `--locked`.

## Architecture pass 6, fixes from the review of its pull request (2026-12-22)

Bugs the pass itself brought in, on top of both halves below. Host tests, the simulator and the
builds only; nothing here has met the board.

- **STM buses no longer look old between two metro readings.** `age_s` was the older of the two
  parts, and the metro status is read every 5 minutes: buses read that minute turned grey for about
  half of the time. It is the buses' age now; the metro alone counts once its status is late.
- **Transit app buses no longer look old between two rationed calls.** The board greys from 150 s and
  the calls are at least 180 s apart. `age_s` is sent once a call is late (failing, refused, budget
  spent, outside the hours), or past ten minutes: without `hours` the calls can be half an hour apart.
- **`forgot` is not lost when it can't be queued** (`hub_port_send` says so): it goes with the next
  message.
- **Lyrics come again after a `forgot`.** They answered it before `media` did, and the board drops
  lyrics that come before their track; the media feed now asks for them once `media` has gone.
- **GitHub's ages grow** in the message sent again after a `forgot` (`GithubFeed::remembered`).
- **`bureau update`**: when the look before the install fails, the board may have run the same
  version, so only a trial seen to end, or the old version seen before the restart, counts as kept
  (`Why::NotSeenBefore`).
- **A Wi-Fi list the flash refuses no longer refuses an update** or "Make new identity":
  `net_flush()` only logs, as `pair_flush()` does. (Replaces what the section below says of
  `ui_save_all()` naming it.)
- **Lights:** a level dragged while its light leaves the list no longer stays on the card of the
  light that took its place. Scenario `lights-drag-light-gone`.

Board checks owed: with the two halves' below.

## Architecture pass 6, firmware half (2026-12-18, branch refactor/pass6)

Ten commits (A and B share one) and this entry, on top of the contract commit 9b5fc5e (`PROTOCOL.md`, `protocol/fixtures/`). Verified by
host tests, the simulator and an ESP-IDF 6.1.1 build; nothing run on the board.

- **Protocol, board side.** `welcome` always carries `trial`, and the `busy` refusal (after the
  token check) `firmware` and `trial` (`ota_firmware_on_trial()`); `forgot` goes out after the board
  dropped the computer's data inside one session (`hub_session_dropped`); `transit` takes `age_s`.
  The "blocked agents seen before" list is now cleared by a new session number, not by the drop.
- **Top layer** (`ui_layers.c`, `ui_overlays.c`): one rule table and one registry replace
  `hold_ambient` and the foreground hacks. Stricter than before: Standby opening closes dialogs; the
  set-up auto-pair and Wi-Fi offers no longer open over update progress or the "Allow?" question.
- **Alert policy and press rule** (`ui_alert.c`, `ui_press.c`): one rule for chime / wake / pop-up;
  one grace-and-release rule shared by the dialogs and the "Needs you" buttons (a finger that slides
  off no longer fires).
- **Tap ledger by light id**: a list that changes under a finger moves the tap with its light.
- **Computer view** (`ui_computer_view.c`): Home, System and Performance paint one reading; the disk
  warms at 85 % and goes hot at 95 % on every page; Performance's "Last seen" pill now ages.
- **Summary** (`ui_summary.c`): lights on, websites down and the agents tile asked once. A light
  that cannot say (Apple Home) is no longer in "N of M on"; Home's caption is "Lights" (or "Lights ·
  N not responding") when none can say, never "0 on".
- **Weather view** (`ui_weather_view.c`): today's entry is found by date (new fields `date` on the
  forecast, its hours and days; `uv`, `rain_mm`, sunrise and sunset per day), so after midnight the
  new day shows, or "—"; the hourly strip starts at the latest entry not after now. Countdown days
  come from the event's date (new `year`) when the clock is set, else the sent `days`.
- **Pending values** (`ui_pending.c`): seek, volume, shuffle, repeat; a refusal ends only the ask
  it names (before, an older refusal dropped a newer ask).
- **Saved Wi-Fi list is the fourth Pending save** (`wifi_save_*` in `wifi_store.c`, glue in
  `net.c`): written at once, a failed write retried by the net task, `ui_save_all()` writes it and
  names it. `net_forget()` now forgets in memory first and returns false if the flash refused (the
  write still retries).

Checks, 2026-12-18 (Docker, Ubuntu 24.04): `scripts/docker.sh host-tests` green (new: summary 23,
weather_view 89, pending 21, wifi_save 38, computer_view 34, alert 16, press 13, layers 62 checks);
`scripts/docker.sh sim` 506 renders (509 after the review fixes), every change looked at and blessed with its commit (the lights
header after H, 21 renders); `scripts/docker.sh ui` (ASan/UBSan sweep) 506 renders, 0 failed, 0 changed; `scripts/docker.sh
firmware` builds without warnings: image 0.2.8452, **DIRAM 151,390 B used / 190,370 free** (2026-12-17: 160,598 /
181,162, before `CONFIG_ESP_WIFI_RX_IRAM_OPT=n`, which alone freed 10,360 B when measured on 2026-12-11), Flash Code 1,313,608 (+24,624), total image
1,921,650 B (+29,360) in the 7 MB slot. These are host-measured builds, not board readings.

Review fixes (2026-12-19, on the merge of both halves): the net task is woken (`EV_SAVE`) when a
write of the Wi-Fi list fails outside it, and a wait it was woken from goes on to its end (a
backoff is not cut short; `wifi_save_wait_ms` is the pure part); the board's date turning (or its
clock becoming set) makes `ui.c` ask weather and agenda once (`date_check`), with `midnight-*`
scenarios (`BUREAU_SEQ=nextday`); the layer rules for Standby's blocked row, rank and touches are
now asked by the firmware (every root of a layer but the toast is made clickable in
`ui_layer_adopt`; the sweep did not change). Re-run 2026-12-19: host-tests green (wifi_save 42
checks), `ui` 509 renders 0 failed, 0 changed, firmware build clean: image 0.2.8453, DIRAM
151,390 B used / 190,370 free (unchanged), Flash Code 1,313,784, total image 1,921,826 B.

Board checks owed: a `bureau update` and the trial it reports; `forgot` after a Wi-Fi blip with the
companion still connected; the Wi-Fi list write retry (make the flash refuse a write: a full
NVS, then forget a network and watch `board-diag.json`); Home's lights caption with an Apple Home
light; the Weather page and the agenda at midnight with them open; a failed Wi-Fi write while connected is retried within a minute; a Wi-Fi forget and join on the real set-up screen
(`net.c`'s locks changed: a join and a forget now write through `save_list_locked`).

## Architecture pass 6, companion half (2026-12-19, branch `refactor/pass6`)

Ten commits on top of the contract commit 9b5fc5e (`forgot`, `trial`, `age_s`); the firmware half is
in the section above. Host tests only: nothing here has met the board.

- **`forgot`** (`Feed::forgot`, `Signals`): every feed sends its current message again; the cover
  is sent again; internet sources are not asked again. End to end in `board_forgot.rs`.
- **Update fate** (`bureau-core/src/update_fate.rs`): kept, on trial, gone back, installed, unknown,
  decided in one place; `bureau update` follows the board and exits 0 only for kept or installed.
  Mock board: `--ota-ending kept|crashes|vanishes|no-wifi`, `--ota-away`, `--ota-trial` (replace
  `--ota-rollback`). The README and docs no longer say the board rolls back by itself in 30 s:
  it stays on trial until a restart, and without Wi-Fi nothing restarts it.
- **Agent events** are read for the companion's whole life (`Integration::upkeep`), by one age rule
  (`claude::MAX_AGE_S`, 8 h; a silent session expires after 30 min).
- **Standing** (`bureau-core/src/standing.rs`, `command.rs`): the tray, the window and the texts follow
  one description of how the companion is doing and name one set of commands.
- **Source failure** (`Feed::trouble`) is reported beside the reading it keeps; transit and STM send
  `age_s`.
- **`[media]`, `[countdowns]`** have section readers; their notes reach `bureau doctor`, read once.
- **Known light state** (`light_state.rs`) is shared by the Govee LAN and Bluetooth kinds: one tap at
  a time, a reading older than a tap is dropped, off then colour or brightness lights the light, a
  flash puts back a tap made just before it, and what was only asked is never reported as heard.
  Packet rate is as before (one `turn` before a colour when the light is not known on).
- **`forgot` costs the internet nothing, in one place** (`Policy::internet`, `Feed::remembered`): the
  runner answers it for a feed that asks the internet by sending the last message again, aged from
  the source's memory (transit and STM departures counted down, countdowns for today), never by a
  read. The uptime feed's own 50 s hold is gone. `board_forgot.rs` counts STM and GitHub requests
  across three forgots: none.
- **A reinstall of the version already running** (`update_fate`, `Following::new(expected, before)`):
  `bureau update` looks at the board once before asking, and for the same version only a trial seen
  to end (on trial, then not, the board never away between) is Kept; otherwise Unknown with its
  own sentence. Not excluded: a restart faster than two looks that leaves no `Absent` in between
  (the `hello` carries no uptime). After an `Absent`, what was seen before no longer gives the
  reason: silence for good is "didn't come back".
- **The tray's face** (`lifecycle.rs`) is written and judged under one lock and what the tray is told
  ends with the newest state, so a pause cannot be followed by "Connected".
- **Tests no longer race the clock:** the follow-an-update tests set the board's first state at the
  install, and the diag-writer test uses a 2 s gap and waits for the last report. (Paused tokio time
  was not used: these tests run over real sockets, where the clock would jump past real IO.)
- **Redirects** (`bureau-runtime/src/redirects.rs`): the calendar and uptime doors share one rule.
  Only change: the uptime door now keeps the given host's addresses on later hops (it asked again
  before), which is the calendar's rule; nothing is loosened.
- **Lyrics** already in the cache show during a backoff or while another lookup runs (`Lyrics::cached`);
  the network lookup is still one at a time.
- **Microphone** has its own module and door (`mic.rs`, `Microphones`), off `ShortcutRunner`; the
  Windows adapter only lists, reads and sets.

Checks: `cargo fmt`, `clippy -D warnings` and `cargo test --workspace` in WSL (see the final run
below), clippy for the whole workspace and the tray app for `x86_64-pc-windows-gnu`, the tray app's
Windows test exes run from Windows (app-unit 46, replies 5, web_page 6, pause_real 1), and
`scripts/docker.sh companion` (fmt, clippy, 1432 tests, none failed). Owed: the tray window test on
a desktop, and
the real-board checks for `forgot`, the trial/kept report and the Govee commands.

## Wi-Fi receive code in flash (2026-12-11, merged into main 2026-12-18, board check owed)

`CONFIG_ESP_WIFI_RX_IRAM_OPT=n` in `sdkconfig.defaults` moves the Wi-Fi driver's receive path
from IRAM to flash. ESP-IDF 6.1.1 build on 2026-12-11, against dev of that day: DIRAM 159,350 B
used / 182,410 free → **148,990 / 192,770 (−10,360 B)**; Flash Code 1,278,972 → 1,288,984
(+10,012); total image 1,892,798 → 1,892,290. Not rebuilt since the merge. Not run on the board.
Receiving now runs from flash through the cache, which the RGB panel's PSRAM traffic also uses, so
measure on the board with and without it: `bureau update` time for the same image, the time a
248 KB cover takes, and drops in `board-diag.json` over an hour at the usual signal
(-65…-70 dBm). Keep it only if none is noticeably worse; to undo, remove the line.

## Baseline (2026-12-12)

`idf.py size`, ESP-IDF 6.1.1, `dev` with every fix branch merged: DIRAM 159,638 B used /
182,122 free; Flash Code 1,281,072 B; total image 1,895,330 B (7 MB OTA slot). The 16 KB IRAM row
always reads 100 % (AGENTS.md). Earlier sizes are in git history; entries below give only what a
change added.

## Board tests owed (2026-12-12)

Everything merged into `dev` since the last flash (architecture passes 3 and 4, the 2026-12-11/12
fixes) has run only in host tests, the simulator and ESP-IDF builds. These need the physical
board (what the session of 2026-12-24 settled is in its entry at the top):

- Sleep, Standby and wake on the real panel: a wake-up touch activates nothing, an alert lights a
  dark screen, night-mode legibility (#6).
- OTA rollback end to end (#5), and why the restart after a Wi-Fi OTA reports `reset_reason`
  "wdt" rather than "software" (seen 2026-11-28 and 2026-11-29).
- Overnight run (#4): passed on 2026-12-24/25, see the entry at the top; the "poweron" reset of 2026-11-28 is
  still unexplained and wasn't seen again.
- Touch accuracy, frame times and tearing during transitions (#11).
- Wi-Fi recovery after a router restart (#12).
- Plaintext off on port 80: a companion paired before TLS gets `403` there and must pair again;
  a socket that never signs in (or trickles a TLS handshake) is closed after 5 s.
- The shopping page on Android Chrome and iOS Safari with that 5 s deadline (a poll racing the
  board closing an idle preconnected socket shows the error banner).
- What `bureau update` says when the board refuses an upload mid-way (the close may arrive as a
  reset).
- From the firmware fixes of 2026-12-11: `diag` freeing stacks from the right server task, the
  shopping list saved before an update's restart, "Make new identity" erasing first.
- Wi-Fi throughput with and without `CONFIG_ESP_WIFI_RX_IRAM_OPT=n` (in `main` since 2026-12-18; what to
  measure: "Wi-Fi receive code in flash" above).
- The signed-update profile on hardware (docs/SECURITY.md, "Verified so far", lists the bench
  test).
- The dark screen (#7, "The companion is told when the screen is dark" below): bytes a minute while
  dark before and after, and the time from a wake-up touch to the fresh cover.
- The architecture pass 4 checklist (companion installer from `dev`, then firmware), with pass 2's
  three owed checks: [docs/ARCHITECTURE_PASS_4_HANDOFF.md](ARCHITECTURE_PASS_4_HANDOFF.md).

## Monitor sleep, mic key, Internet view, shuffle and repeat, screens (2026-12-17, branch feat/monitor-mute-internet)

Host tests, the simulator (also with ASan) and an ESP-IDF build; nothing here has run on the
board. On Windows the monitor's state and the microphones' mute were read for real; muting, shuffle,
repeat and a speed test were not tried. Some ideas came from Desk Hub and ClawPal; no code or
artwork was taken from ClawPal (GPL).

`idf.py size`: DIRAM 160,598 B used, 181,162 free (+528 over fix/audit-firmware-2); image
1,917,158 B (+13,428).

- **`display`:** with "Sleep with the computer" on (off by default), the board goes dark and wakes
  with the computer's monitor, not only 5 min after the computer goes away.
- **`mic` and `kind = "mic"`:** a key that mutes Windows' default microphones, marked Muted or Live.
- **`internet`** (off until `[internet] enabled = true`): System's Internet view and speed test.
- **Music:** shuffle and repeat beside the buttons, where the player allows them.
- **"Needs you":** an agent that starts waiting fills the screen (Settings > Apps > Agents >
  Full-screen alerts, on by default). Its buttons ignore a press in its first 0.6 s.
- **All apps** says one thing about each app; the plan bars on Agents mark an even pace; System's
  temperatures are larger and its captions clear the gauges.
- Known: `hide_and_show_go_through_the_handlers_write_allowance` can fail on Windows when its 20
  writes take over 4 s (real clock); it predates this branch.

Board checks owed:

1. The monitor off and on: the board follows within a few seconds; the computer asleep keeps it
   dark; a touch still wakes it.
2. The mic key, also after muting in Windows' own settings.
3. Shuffle and repeat with Spotify, and with a browser (no buttons where it doesn't offer them).
4. A speed test: the board stays connected while it runs.
5. The full-screen alert from a dark screen: the touch that wakes it presses nothing.

## The programs as they ship (2026-12-15, branches fix/audit-review-2 and fix/ship-hardening)

Read from the built files (`bureau.bin`, `Bureau.exe`, `bureau-cli.exe`, the installer), not run.

- No secret, personal path, private key or test key in any of them. The Rust programs carry the
  build machine's source paths (panic messages), nothing more.
- The Windows programs have ASLR and DEP. Control Flow Guard is off (the gnu toolchain has none)
  and nothing is Authenticode-signed, so Windows shows an unknown publisher.
- The firmware keeps memory protection on, verifies every certificate, and has no core dump or
  runtime GDB stub. Off since now: TLS 1.2's plain RSA key exchange and renegotiation, mDNS's
  serial console commands.
- `cargo deny check advisories`: no known vulnerability in either Cargo.lock. `serde` 1.0.229 had
  been yanked: 1.0.230 now. The weekly `audit.yml` only starts once it is on `main`.
- **A new firmware on trial is given up** (restart, so the old one returns) when its screen has
  not run for 60 s, from 2 minutes after the start: a UI waiting on a lock starves no core, so the
  task watchdog doesn't see it. `ota_trial_failed`, `test_ota_check.c`.

Board checks owed: weather still loads and the companion still connects (the TLS options); and
the trial of an update, below.

## Audit fixes, firmware, second batch (2026-12-15, branch fix/audit-firmware-2)

Host tests, the simulator and ESP-IDF builds only; nothing here has run on the board.
`idf.py size`: DIRAM 160,070 B used, 181,690 free (+16 over 86b4c2a); image 1,903,730 B (+2,036).

- **Fixed: an update whose screen hangs was kept.** A new firmware is confirmed only once LVGL's
  timers have also run in the last 5 s (`ota_confirm_ok`, `test_ota_check.c`); they run with the
  screen dark too (read in the code, not seen on the board). "Not yet" rolls nothing back by
  itself: the next restart does.
- **The task watchdog restarts the board only while a firmware is on trial**, after 30 s
  (`ota_trial_begin`), and that restart rolls back. It watches both idle tasks, so it catches a
  task that spins, not one that is blocked: `ota_trial_failed` (section above) restarts for that. Confirmed firmware keeps ESP-IDF's 5 s watchdog, which only logs
  (`CONFIG_ESP_TASK_WDT_PANIC` off): nobody has measured the longest busy stretch on the board (an
  update's flash writes, TLS handshakes, building a page), and a wrong guess would restart a
  healthy board.
- **Fixed: ages and the idle time started again after 49.7 days**, which also lit the screen.
  Every age on the 32-bit clock goes through `ui_age.h` and stops at 30 days.
- **Fixed: unknown shown as known.** Sites that all failed to be checked (Home, "0 up"), a
  countdown without a date (Agenda, day 0) are dashes; a release tag that is no version reads
  "Version unknown", not "Up to date".
- **Fixed: a scene tapped on Home went round the list of taps**, so a double tap sent it twice. It
  says "Sent", and a second tap within 2.5 s does nothing, there and on Lights. "Sent" on Lights
  also drew a box for a sign its font lacks.
- **Fixed:** the shopping peek cut inside a UTF-8 character; `ui_setup_wifi_show()` (the
  simulator's only) left the pairing code's screen without closing it. `ui_nav.c` lost two unused
  parameters. PROTOCOL.md states the media title and artist limit (95 bytes).
- **One source each** for the ESP-IDF image (`firmware/tools/idf-image.txt`) and the build number
  (`version.cmake`, given `-DBUREAU_COMMIT_TIME`). The signer's packages stay copied in the
  workflows, whose signing job has no checkout; `scripts/check-pins.sh`, run by the host tests,
  fails when the copies differ. `docker/dev.Dockerfile` pins rustup-init by version and SHA-256.
  The image, `scripts/docker.sh` and the workflows have not been run since.

**Stack protector: measured, not enabled.** The same commit, ESP-IDF 6.1.1:

| `CONFIG_COMPILER_STACK_CHECK_MODE_` | DIRAM used | IRAM row | Flash code | Image |
|---|---|---|---|---|
| `NONE` (today) | 160,070 B | 16,384 B (full) | 1,286,772 B | 1,903,730 B |
| `NORM` | 160,670 B (+600) | 16,384 B (full) | 1,303,112 B (+16,340) | 1,920,658 B (+16,928) |
| `STRONG` | 163,974 B (+3,904) | 16,384 B (full) | 1,340,252 B (+53,480) | 1,961,102 B (+57,372) |

Recommended: `NORM`, once check 4 below passes. It guards the functions with a character buffer of
8 bytes or more, which is where text from the network is copied, for 600 B of DIRAM. `STRONG`
guards every function with a local array or a local whose address is taken, for 6.5 times as much.
Both fit. Each guarded call also takes a little more stack and time, which these figures don't show.

Board checks owed:

1. An update from this firmware to a newer one is confirmed ("firmware confirmed" in the log, about
   30 s after Wi-Fi is back), once with the screen lit and once with it dark.
2. A test image whose LVGL task spins restarts after about 30 s and the old firmware comes back; one
   whose LVGL task is blocked does so after about 2 minutes.
3. Whether the 5 s watchdog ever logs in normal use (an update's upload, several TLS handshakes at
   once, the heaviest pages). If it never does, the panic can be turned on for good.
4. Frame time and the tasks' free stack (`diag`) with `NORM` against without, before it is enabled.

## Audit fixes, firmware (2026-12-15, branch fix/audit-firmware)

Host tests, the simulator and an ESP-IDF build only; nothing here has run on the board.
`idf.py size`: DIRAM 160,054 B used, 181,706 free (+176 over pass 5); image 1,901,358 B.

- **Fixed: after a power cut the board could wait for ever on its own set-up screen.** A router
  slower than `BUREAU_WIFI_SETUP_AFTER_S` (30 s) made the board open Wi-Fi set-up, which stopped
  its tries. They now go on behind a set-up screen nobody touches; a touch pauses them until 60 s
  after the last one. A screen the board opened closes when one connects, unless it is in use or past its list. The
  one offer is used only if the screen really opened, and a network forgotten during a round no
  longer makes it try the wrong one. Rules and tests: `wifi_plan.c`, `test_wifi_plan.c`.
- **Fixed: an unpaired computer whose removal the flash refused came back after a restart.** The
  pairing book tries the save again (2 s, then up to once a minute, on a task that exists only
  meanwhile) and before a restart, which a failure doesn't refuse: that could block a repairing
  update.
- **Fixed: memory, video memory or disk in use that the computer can't read showed 0**; it is a
  dash, on Home and System. The "peak" under the network chart goes with its numbers.
- **Fixed: the phone's shopping page cleared a text the board had not added.** A refusal has a
  status (400, 409, 413, 429: PROTOCOL.md), and the page keeps the text and says why. Item ids
  start at a random number each start, so a page left open can't change another item.
- A network name that isn't UTF-8 is drawn readable, and joined by its raw bytes. A token header
  too long to be a token pauses its sender like any wrong one.
- A kind of data without its event fails `test_model.c`; a switch without its row in Settings
  fails the simulator (`ui_settings_unplaced()`).
- Not changed: an SNTP start on every new address (ESP-IDF's `esp_netif_sntp_start()` stops and
  starts again, with no error), and `tls_identity.c`'s own save (two values, one commit).

Board checks owed:

1. Router and board off, then on together with the router slower than 30 s: set-up opens by
   itself, then closes by itself once the network is back.
2. The same, touching the set-up screen meanwhile: it stays open and its list holds still; left
   alone for a minute, the board connects and the list closes.
3. A saved network forgotten while the board is looking for one; a join typed during a round.
4. With the pairing code on the screen when the 30 s are up: set-up is offered afterwards.
5. On a real phone (Android Chrome, iOS Safari): an add to a full list, many fast taps, the board
   unplugged. The message shows and the text stays.
6. A phone page left open over a board restart: ticking an old row changes nothing.
7. "Make new identity" and an update still restart normally (they also try the pairing save
   once more).

## Audit fixes, companion half, second batch (2026-12-15, branch fix/audit-companion-2)

Not run against the board, GitHub or a light, and no installer was run: Linux tests and the Windows
cross-checks only.

- **Moving over from the Python companion removed (2026-12-15).** No computer runs it any more, so
  `bureau-cli migrate` and `rollback`, the installer's step for it, the copy kept for a way back and
  the tray app's cleanup of that copy are gone (last in 0a18f84). What closing the running app and
  the shortcut need is in `bureau-core/src/installed.rs`. Config, pairing, keychain entries, saved
  state and autostart are read as before.
- **Feeds.** A read that hangs is waited for, never joined by another, also across reconnects; a
  hook that panics is caught. Media, Bluetooth and volume calls have deadlines.
- **Files.** An unreadable Transit budget skips the round instead of counting the month as spent;
  `board-info.json` is written at most every 5 s; two programs saving keychain entries at once lose
  none; a token from before pinning is tied to a certificate only once the board accepts it.
- **Lights.** A tap made while the lights flash stands. A light's address must be on the home
  network. Two quick toggles of a Bluetooth light undo each other.
- **Calendars.** Every redirect is judged by the addresses it resolves to (docs/SECURITY.md).
- **Bounds.** Covers up to 16 Mpx, a large one decoded at most every 3 s (no cover meanwhile), an
  album's cover once; 400 lyric lines a track and a 2 MB cache (a bigger file starts again empty);
  20,000 stop times; STM data dated in the future is refused.
- **Agents.** A session waiting for the person goes once its own process has ended (Windows, and
  once two hook events have told that process apart); otherwise it still stays 8 hours.
  `omp-setup --remove` clears the spool when Claude Code's hooks are gone too.
- **Settings window and messages.** Saved fields show what was saved; a config.toml error names the
  line and never shows its content.

## Audit fixes, companion half (2026-12-15, branch fix/audit-companion)

Not run against the board, GitHub or a light: Linux tests and the tray app's Windows cross-check
only (its own tests, `lifecycle.rs` among them, run in CI or from Windows).

- **Firmware offers dropped.** The settings window, example config and README promised them; nothing
  made them. `updates.firmware`, `interval_h`, `companion` and `signing_pubkey` are no longer
  documented; a config that has them still loads. `bureau check-update` stays. The verified
  download (`updates::download_image`, `VerifiedImage`, the remembered "Not now") had no caller and
  was last in 988a5e3, for whoever builds the offer. `firmware_signature.rs` is kept, with no
  caller but its tests.
- **Agent sessions.** One that waits for the person (permission, question, next prompt) stays 8
  hours, any other 30 minutes. `claude-setup --remove` no longer stops omp's reports.
- **Settings window.** The Board page keeps what is being typed and saves host and port together;
  a load error shows on every page; saving one key keeps the others typed.
- **`self-update`** clears the staging folders earlier updates left (a day old, its own only) and
  explains a refused install folder (exit code 4).
- **Fixed:** a pause during a restart was undone; the first toggle of a Bluetooth light that was on
  turned it on again; a yearly 29 February was a year off on 1 March; GitHub's secondary rate limit
  went unnoticed (its text was dropped with the body of the 403).
- **Texts** named commands that never existed in Rust (`set-token`, `set-github-token`...). A test
  in `bureau-cli/src/main.rs` checks every `bureau <command>` the sources name.
- `[board] port` is no longer read. Dead code removed (GitHub's CI-only reading, STM's language,
  the `tauri-gnu` spike but its findings).

## Architecture pass 5, firmware (2026-12-15, merged into dev 2026-12-15)

Host tests, the simulator and an ESP-IDF build only; nothing here has run on the board.
`idf.py size`: DIRAM 159,798 B used before (257ef98), 159,878 after (+80); image +992 B.

### 5. Wi-Fi plan

- `wifi_plan.c` (pure) chooses every attempt, for the automatic rounds and the joins from the
  set-up screen; `net.c` is the radio. The net task's stack now holds one copy of a password, not
  two, wiped after each attempt. No password typed still means the saved one, never an open
  network in its place.
- **Fixed: a join from the set-up screen did not count as "has connected".** If that screen had
  been opened by hand before the board offered it, one failed round days later (a router
  restarting) put set-up over the page. Test: `test_offer` in `tests/test_wifi_plan.c`.
- Board checks owed: start-up with the saved network; a join from the set-up screen with a typed
  password and with the saved one; the router restarted (reconnects by itself, no set-up screen);
  the first-run offer with no saved network.

### 4. Pending save

- `pending_save.c` (pure) says when an edit is due in flash and what a write's result means; the
  settings (`ui.c`) and the shopping list use it. The list's storage moved out of `shopping_web.c`
  into `shop_store.c`, which `tests/test_shop_store.c` runs over a stub flash, clock and task.
- **Fixed: a shopping save that failed was not tried again until the next edit.** It now is, after
  3 s, then 6, 12 ... 60 s. The settings, already tried again every 2 s, back off the same way.
- **Fixed: after a failed commit the board still trusted its copy of what flash held**, so going
  back to the earlier list was skipped as "already saved" while flash could hold the other one.
- `ui_save_all()` replaces the paired flushes before a restart (the update, twice, and "Make new
  identity"). It tries both even when the first fails, and names what could not be saved.
- Board checks owed: a setting and a shopping item changed just before an update's restart, and
  before "Make new identity", are there afterwards.

### 3. GitHub view

- `ui_github_view.c` (pure): what the page shows at all, the totals, the tiles, the CI words, the
  firmware comparison, and the one rule for a failing repository.
- **Fixed: a failure in repository five or six never alerted on Home.** The alert read the older
  `ci` list (four repositories, any branch's last run); it now asks the same rule as the page: the
  default branch, of all six. So a failing feature branch alone no longer alerts. From a
  companion that sends no repositories the list still counts.
- **Fixed: a total that left out an unreadable repository looked complete.** PRs and issues show
  "3+" (a dash when the known part is 0), CI "0 of 2 known", and not in green. Scenario
  `github-repos-partial`, example message `github/repos-partial.json`.

### 2. Transit view

- `ui_transit_view.c` (pure) answers for the Transit page, Home, Standby and the alert line: the
  soonest bus, the words for its minutes, what is out of date, the metro lines' names and alerts.
  The arrival tick is the model's (`transit_tick`).
- **Fixed: Home showed old bus times as if they were live.** From 150 s (`UI_TRANSIT_STALE_S`) the
  minutes go grey and the line under them says "3 min old", also when nothing is sent (Home's tick).
  Scenarios `home-transit-old*`.

### 1. Pairing book

- `pair_book.c` holds every rule about who may sign in (code, revocations, replacing, failed saves,
  epoch) behind a save callback; `pair.c` keeps the lock, random numbers, TLS-ready check, NVS and
  logging. Before, those rules were compiled out of the host tests, the tests checked a token
  comparison the board didn't use, and `test_session.c` had a third copy: it now runs the real book.
- The saved list's layout is unchanged, and pinned by a static assertion.
- Owed on the board: after the update, a computer paired before still signs in; pair one, unpair it.

## Architecture pass 5, companion half (2026-12-15, merged into dev 2026-12-15)

Not run against the board: Linux tests and the tray app's Windows cross-check only. What the board
is sent has not changed (the lights' JSON is pinned by tests that passed on the old code first).
Newest first:

- **Tray commands.** `Ctx::new` builds what the window's commands need, the same for the app and the
  tests; its gates and caches are private, and the two 30 s keychain caches are one `Expiring`.
- **`FakeReleases`** (bureau-core's `testing` feature) replaces six hand-built fake GitHubs in the
  update tests. `installer/build.sh` now also refuses a shipped program with `testing` on.
- **One HTTP exchange** behind the GitHub, services and calendar doors (`http_exchange.rs`). Each
  door keeps its allow-list, redirect policy and error words. The client is private there, and the
  TLS allow-list counts `HttpExchange` in every file that holds one. The calendar door can now also
  be asked from a plain thread, like the others.
- **Reconnect module.** Fixed: after a credentials failure, the same other companion found on the
  board again was logged as old news (at debug level).
- **Typed light readings**, one freshness rule and one writer of the board's JSON (lights, groups).
- **Section readers for `[[shortcuts]]` and `[claude]`.** Fixed: the settings window listed
  shortcuts the board never gets (20 against 14 for one file). It now shows why each is left out,
  and `bureau doctor` says so too, naming the shortcut and never its target. A bad `flash_on` or
  `flash_lights` gets a note.
- **`govee-scan --add`** recognises a light already set up whatever way its address is written, and
  over the other link. Its limit is the board's 6 cards, not 6 `[[lights]]`: grouped and hidden
  lights take no card of their own.
- **Lights layout.** Fixed: a light hidden on the board while the window saved its layout was shown
  again. The check that the layout is still the one the window loaded is now inside the config edit.

## Token totals in the Rust companion (2026-12-14, branch feat/token-totals)

`[claude] token_stats` did nothing since the Python companion went: `claude_tracker/tokens.rs` is
`claude_tokens.py` ported. `claude` carries `tokens` again, so the Agents page shows its Tokens pill.

- Read on a thread of its own, every 30 s, from where the last read stopped. The first read covers
  a week of transcripts (350 MB on the owner's PC); nothing is sent until it is done, because half
  a total would be a wrong number. Later reads only list the folder (37 ms there).
- A response is written about twice, in resumed sessions' files too: counted once, by its message
  and request ids. On the owner's PC the week's totals equal an independent count of the same files.
- `bureau doctor` says where the transcripts are, without reading them.

## The companion is told when the screen is dark (2026-12-14, branch feat/screen-dark, #7)

Not on the board yet: host tests, the simulator and the mock board only.

- **Board:** `screen {"on"}` on each sleep and wake (`ui.c` → `hub_session_set_screen`), and
  `welcome.screen.on`. Queued under the display lock and only for a session whose `welcome` is
  queued: the sign-in waits for that lock, and a companion that hears `screen` first drops the
  connection. Repeated with each `diag`, because a frame that can't be queued is lost silently.
- **Companion:** `Policy::dark` is a feed's slowest pace while the screen is dark (`stats`, `media`:
  2 s); such a feed, and no other, runs at once on waking, so a wake never spends a Transit or
  GitHub request. The media feed keeps the latest cover until then. Boards that don't say are
  treated as lit.
- **Charts:** one `stats` message is one sample of "the last minute", so the board counts one that
  comes about 2 s after the last as two (`ui_set_stats`).
- `bureau-mock-board --dark-for N` starts dark; `feeds_mock_board.rs` runs the real feeds
  against it.

## Small board fixes (2026-12-15, branch feat/small-ux, #14)

- **Morning summary hours:** Settings > Screen & clock > "From" 6, 7 or 8 and "Until" 9 to 12
  (`SETN_MORNING_START`, `SETN_MORNING_END`; 6 to 10 until changed). The night face still wins.
- **Do not disturb over a restart:** the moon button's "just this night" is saved with the hour it
  ends (`dnd_hold` in NVS, one write per tap) and put back once the clock is set.
- **Unused pages are freed:** a page not opened for 10 minutes is deleted (`ui_nav_evict`, one a
  second; Home stays) and built again when opened. Simulator, every page opened, then 12 minutes
  on Home: 1,640 objects before, 257 after. Every page opened again looks as it did, and
  AddressSanitizer is quiet.
- Owed on the board: memory before and after, and how long a page takes to open again.

## Set-up screen: hidden networks, AZERTY, a doubled key (2026-12-15, branch feat/setup-hidden-azerty, #13)

- **Hidden networks:** "Hidden network" at the end of the Wi-Fi list asks for the name, then the
  password (empty: the saved one if there is one, else an open network, so an open network with a
  saved name cannot replace it: `wifi_join_uses_saved`). `net.c` already tries saved networks a scan
  does not show, and without a scan the password decides the weakest security accepted (WPA2 from
  8 characters). When no network answers, "Try again" goes back to the name.
- **AZERTY:** a key on each on-screen keyboard (Wi-Fi and shopping) switches the letters; kept as
  `SET_AZERTY` (position 33, off: QWERTY).
- **Fixed: a password's sixth character was typed twice.** Five characters are a valid (WEP)
  password, six are not, so Connect went off while the finger was still on the key; LVGL 9.2 resets
  every touch when any object is disabled, and the key counted as pressed again. `ui_enable()` now
  uses LVGL's disabled state only for the object under the finger. Scenario `setup-wifi-typed`.
- Checked in the simulator, with real taps. Owed on the board: joining a hidden network.

## Board session and companion fixes (2026-12-14, merged into dev 2026-12-14)

`dev` f9909c5 was installed on the board over Wi-Fi (0.2.8310) with the companion built from it.
Seen on the real board: the update went through and the restart reported `software` (not `wdt`);
port 80 serves only the shopping page (`/ws`, `/update*`, `/debug/*` get `403`); idle and trickled
connections on 80 and 443 (a trickled ClientHello too) closed after 5.2-5.5 s; the companion
reconnected 10 s after a restart. The other checks under "Board tests owed" are still owed.

1. **Doctor's Claude lines** read `claude-state.json` as well as the spool, which a running
   companion empties at once (it always said "last event: none", 0 sessions).
2. **Plan usage from T3 Code's logs** (`claude_tracker/t3.rs`): T3 draws no status line. Checked on
   the owner's PC. The log is T3's own format, not a documented one; the weekly limit for one model
   has no name there and is not read.
3. **Installer: locked files** (`installer/replace_file.nsh`): Claude Code's hooks keep
   `bureau-cli.exe` running, and a silent install (self-update too) skipped it without a word, leaving
   the old one. Program files are retried for about 10 s (since 2026-12-24 as one set, put back
   whole when one fails); still locked:
   exit 6, and an update starts the installed app again. Run on the owner's PC with the
   real setup (`/S /UPDATE=1`): file locked for 5 s, it waited and installed (exit 0); locked past
   the limit, exit 6 after 12.5 s and Bureau started again.

## Firmware security fixes (2026-12-11, merged into dev 2026-12-12)

Not flashed. Verified: firmware host tests (`firmware/tests/build.sh`, exit 0; new `test_ota_check` 75 checks, `test_sockets` 297, routes 74/56), simulator sweep (408 renders, 0 changed) and ASan sweep (408, 0 failed), the Rust workspace (fmt, clippy `-D warnings`, 1,261 tests, 0 failed), ESP-IDF 6.1.1 build (exit 0, no warnings in `main/`). Not verified: anything on a board (a trickling peer, a refused port-80 companion, an update).

1. **Every socket on a deadline** (`hub_server.c`, `hub_sockets.c`). esp_http_server's `SO_RCVTIMEO` restarts with each byte (`httpd_parse.c` `read_block`), so a peer trickling a request line, header or frame held a server's one task for as long as it liked; `lru_purge_enable` can't help, it only runs at the next accept. Now `on_open` gives every socket on both listeners `PREAUTH_TIMEOUT_US` (5 s); the 250 ms timer shuts it (lwIP wakes the blocked recv). Signing in clears it as before (`hub_server_trust_socket`: a hello, or now any `/update*`/`/debug/*` request past the gate, `hub_route_after_gate`). On :443 the handshake runs before `on_open` (`https_server.c` `httpd_ssl_open`; `tls_handshake_timeout_ms` is only checked between handshake steps, and a trickled ClientHello stays inside one): the timer reads the listener's sockets (`httpd_get_client_list`, which lists a socket from accept) and `hub_sockets_handshakes` shuts one unregistered for 5 s; `on_close` restarts the clock of its number under the table's mutex (a failed handshake's `close_fn` runs before httpd closes the fd). Tests in `test_sockets.c`.
2. **Unsigned replies close** (`hub_server.c`): the shopping page's replies carry `Connection: close` and are closed after (`httpd_sess_trigger_close`: httpd ignores the header itself); refusals, an unknown path (own 404 handler) and a plain GET on `/ws` say so and return `ESP_FAIL` (closed).
3. **OTA decisions pure** (`ota_check.c/.h`, new): `ota_admit_decide` (on trial / no slot / size), `ota_grant_path` and `ota_downgrade_ok` (the grant), `ota_image_check` (project, approved version, no downgrade), `ota_digest_check`, `ota_retry_wait_s`. `ota.c` asserts the description offsets against ESP-IDF's structs at build time. Table tests in `test_ota_check.c`. **Bug fixed:** `refuse_unconfirmed` (esp_ota_begin refused, firmware on trial) answered `ESP_OK`, so httpd read the rest of the upload (up to 7 MB) on a trusted socket; it now closes like every refusal.
4. **Plaintext off** (`hub_routes.c`): `PLAIN_WS`, `PLAIN_UPDATE`, `PLAIN_DEBUG` false (WSS plan phase 6). Port 80 serves the shopping page only and answers `/ws`, `/update*`, `/debug/*` with `403` naming https and `bureau pair` (`hub_route_plain_refusal`), then closes. `test_routes.c` pins it (port 80: 3 routes with shopping, 0 without; :443: 6). Port 80's `max_uri_handlers` is at least 1. The Rust companion needs no change: it refuses a saved plaintext record ("pair again") and never connects `ws://`. The mock board serves one port (no separate port 80); only its `--pair-code` help text changed.
- **Size**: +256 B of DIRAM (the handshake table, 16 × 16 B in `.bss`), +1.3 KB of flash code.
- **Races considered:** the timer reads the TLS server's socket list without httpd's lock; a number
  closed and reused between that read and the mutex is safe because every httpd close calls
  `on_close`, which drops the number's clock under the mutex, so a reused number starts a new 5 s
  and a shutdown always hits the socket that was timed (still open: httpd closes it after
  `on_close`). Not reachable today: on :443 an `on_open` failure (table full, 16 slots vs 11
  sockets) is ignored by esp_https_server, and `on_close` would then not close that fd.

- **After review (fable, security):** the shopping command's refusals (too long, 429) and a
  body on `/update/request` close at once (`ESP_FAIL`) instead of leaving httpd to drain a body;
  SECURITY.md and PROTOCOL.md give the real worst case on 443 (~15 s: handshake, upgrade,
  `hello`); a peer-chosen URI is logged cut to 64 bytes; `hub_sockets.h` has `#pragma once` again.
  The board checks this leaves are in "Board tests owed" at the top.

## Firmware signature check, Claude and ambient views, 16-bit simulator (2026-12-12, merged into dev 2026-12-12)

Not flashed. Verified: the Rust workspace (fmt, clippy `-D warnings`, 1,267 tests, 0 failed) and the
tray app (fmt, clippy for `x86_64-pc-windows-gnu`); firmware host tests (`firmware/tests/build.sh`,
exit 0); simulator sweep (408 renders, 0 changed) and ASan sweep (408, 0 failed); ESP-IDF 6.1.1
build (no DIRAM added, +372 B of flash code).

1. **The companion checks the signature of firmware from GitHub** (`bureau-core/src/firmware_signature.rs`,
   `updates::download_image`): ESP-IDF's Secure Boot V2 RSA block (magic, version, CRC-32, image
   digest, RSA-3072 key, RSA-PSS SHA-256 with `ring`) against a key pinned at build time, the SHA-256
   of its DER SubjectPublicKeyInfo from `BUREAU_SIGNING_PUBKEY_SHA256` (the same digest the release
   workflows check the signing key against). Without the pin nothing is downloaded. Images picked
   from disk are unchanged. Tests: two images signed by `espsecure` with throwaway keys (private
   halves discarded), refused when an image byte, the signature, the CRC or the key is changed,
   the block is missing or cut short. **Not wired to anything yet:** the Rust companion has no
   background firmware offer, so `download_image` was removed on 2026-12-15 (last in 988a5e3; the
   signature check itself is kept).
   **To do (owner):** set the repository variable, and build shipped companions with the same value
   in the environment (docs/SECURITY.md, "The companion checks images from GitHub").
2. **Claude and ambient views** (`ui_claude_view.c/.h`, `ui_ambient_view.c/.h`, GLOSSARY.md): the
   Agents page's and Standby's decisions without LVGL; the pages paint them. Table tests
   `tests/test_claude_view.c` (202 checks) and `tests/test_ambient_view.c` (138), ASan/UBSan.
   `ui_wx_kind/text/temperature` moved to `ui_text.c`; `UI_USAGE_WARN/HOT` to `ui_claude_view.h`;
   `UI_TRANSIT_STALE_S` to `ui_model.h`. No render changed.
3. **16-bit simulator** (`sim/build.sh --depth 16`, `sim/sweep.sh --depth 16`): LVGL at
   `LV_COLOR_DEPTH 16` (RGB565, as the panel) into `build/sim16` / `build/sim16_asan`, its own
   `liblvgl16.a`. No `renders16.sha256` is committed: without one the sweep renders and fails only
   on crashes or sanitizer reports; `--bless` writes it if wanted. The default (32 bit,
   `renders.sha256`) is unchanged.

## Protocol gaps: board messages and full slots (2026-12-11, merged into dev 2026-12-12)

Test-side and companion changes only; `firmware/main` is untouched (no ESP-IDF build needed, nothing to flash). Verified: firmware host tests (`firmware/tests/build.sh`, exit 0: session 328 → 658 checks, fixtures 79 → 80 files, 1,944 → 1,981 checks), the Rust workspace (fmt, clippy `-D warnings`, 1,261 → 1,271 tests, 0 failed), simulator sweep (408 renders, 0 changed: no example the simulator draws changed) and ASan sweep (408 renders, 0 failed).

1. **What the board sends has example messages**: `protocol/fixtures/board/<type>/` for `welcome`, `paired`, `error` (all ten codes, `replaced`/`busy` with `by`, one `by` of exactly 31 bytes), `action` (each kind) and `diag` (every field; only the ones always sent). Checked three ways: `firmware/tests/test_session.c` `test_board_fixtures` builds each with the board's own senders through the scenario that sends it and compares it whole (`cJSON_Compare`); `bureau-core/tests/board_fixtures.rs` puts each through the companion's parser (`classify_reply`, the new pure `pairing::read_pair_reply`, `parse_action`, `clean_diag`) and gets every field back; the mock board has `BOARD_CHECKS` (written from PROTOCOL.md, still no bureau-core) and `tests/board_fixtures.rs` checks the examples with them, that every error code has one, and that what the mock board sends in a session passes them and has the shape of an example. The mock board no longer adds `message` to `bad_token` (the firmware never sends it).
2. **Presence test for slots**: `bureau-core/tests/board_slots.rs` `every_text_field_in_the_examples_has_a_slot` fails for any string in a companion→board example that is neither a slot row nor in `NOT_SLOTS` (fixed words, dates, colours, the echoed action id). Gaps it found, now slots in `board_slots.rs` with a value of exactly that length in `full-slots.json`, checked by `test_fixtures.c` too: `COUNTDOWN_TITLE` 63 (new `countdowns/full-slots.json`), `TRANSIT_LINE_ID` 3, `TRANSIT_LINE_TEXT` 255, `AGENT_TOKEN_MODEL` 15, `GITHUB_REPO_ID` 7, `GITHUB_PR_ID` 15, `SCENE_ID` 7.
3. **Companion fits them**: countdown titles to 63 bytes (were 60 characters: up to 240 bytes), a metro line's `id`/`text` in `transit::line_json` (text was 120 characters: up to 480 bytes), a pull request whose `<repo>:<number>` id would pass 15 bytes is left out (the board would drop it). Token totals are not ported to Rust yet, so `AGENT_TOKEN_MODEL` has no producer. `bureau pair` explains `pair_storage` and `tls_required` instead of a generic refusal.
- Seen once under load, not from this change: `integration::lights::tests::hide_and_show_go_through_the_handlers_write_allowance` got 18 writes inside its one-second allowance (timing-dependent); it passed on the rerun.

## Firmware fixes from review (2026-12-11, merged into dev 2026-12-12)

Not flashed. Verified: firmware host tests (`firmware/tests/build.sh`, exit 0), simulator sweep (408 renders, 0 changed: no render moved), ASan sweep (408 renders, 0 failed), the Rust workspace (fmt, clippy `-D warnings`, 1,257 tests, 0 failed), ESP-IDF 6.1.1 build after review (below).

1. **Claude session id kept only whole** (`hub_proto.c` `hub_parse_claude`): the id is named back in `show:<id>`, so it goes through `id_copy` like a light's; one that can't be kept byte for byte is cleared with `can_show`, the row stays. Tests in `test_hub.c` (8 bytes kept, 9 dropped, a control byte dropped, no id → no Show); `claude/full-slots.json`'s id checked by both halves, new slot `board_slots::AGENT_SESSION_ID` (8), used by `claude::session_id8`/`is_session_id`.
2. **Shopping list saved before a restart**: `shop_store_flush()` (`shopping.h`, `shopping_web.c`) writes a save still held back (~3 s); the update (`ota.c`) and "Make new identity" (`ui_settings.c`) call it beside `ui_settings_flush()`. The save task now writes under its lock (no race with a flush; its 1.9 KB static copy is gone). Not host-testable (NVS, FreeRTOS); the sim stubs it.
3. **Media text cut at a character** (`ui_model.c` `ui_set_media`): `hub_utf8_copy` into the model's 96 B, not `snprintf`. `g_ui` is in internal RAM, so the buffer stays 96 and the companion's `MEDIA_TEXT` is now 95 (was the parser's 159). `media/full-slots.json` checked by `test_fixtures.c` and `tests/board_slots.rs`; a cut-inside-"é" test in `test_model.c`. (`test_actions` and `test_agents` now link `hub_proto.c`.)
4. **`httpd_stack_free` from the right task** (`hub_server.c` `diag_timer_cb`): `diag_work` runs on the server owning the signed-in client's socket (HTTPS for a paired companion), as `hub_server_revalidate` does. Needs a board to see.
5. **New identity** (revised 2026-12-24). The board saves the revocation of every paired
   computer before erasing its key. The saved list is bound to the full certificate fingerprint.
   Storage failure and recovery are covered by `firmware/tests/test_pair_store.c`.
6. **Settings saves coalesced** (`ui.c`, `ui_settings.c`): sliders, minute choices, the theme and do not disturb call `ui_settings_save_soon()` (the switches' 2 s delay) instead of saving on every release; `ui_settings_save_now()` is gone; restarts still call `ui_settings_flush()`.
7. **JSON depth never below 0** (`hub_proto.c` `hub_json_depth_ok`): a close with nothing open refuses the frame (`]]]][[[[…` hid four levels). Tests in `test_hub.c`.
8. **Theme tokens** (`ui_theme.h/.c`): `UI_R_THUMB`, `UI_R_ART`, `UI_RING_W`/`UI_RING_PAD`, `UI_DUR_TOGGLE`, `UI_DUR_REVEAL`, `UI_DUR_DOTS`/`UI_DUR_DOTS_STEP`, and per theme `toggle_off`, `slider_off`, `knob`, `knob_line` (Frost's literals in `ui_comp.c`). Used in `ui_home.c`, `ui_music.c`, `ui_github.c`, `ui_lights.c`, `ui_claude.c`, `ui_comp.c`. Same values: renders byte-identical. Still literal, not in the review's list: pulse periods in `ui_agenda.c` (600) and `ui_github.c` (700), `ui_lights.c` 120 ms stagger, `ui_music.c` 220/420 ms, the setup cursor's 500 ms, the transit chip's radius 8 on Home.
9. **Touch targets**: the agenda's site pill and GitHub's CI rows take no tap (`ui_box` removes `LV_OBJ_FLAG_CLICKABLE`, no event callback), so nothing to enlarge; left as they are.
10. **Route table per build option**: `tests/test_routes.c`, built with `CONFIG_BUREAU_SHOPPING` on (sim sdkconfig) and off (`tests/stub_noshop/`): every row names a handler of that build, every handler of that build has a row. `HANDLERS[]` itself needs ESP-IDF's `esp_http_server` and can't be built on the host, so `register_routes()` now refuses (and logs) a row whose slot is empty instead of calling through NULL.
11. **Montserrat 16, 20, 48 off** (`sdkconfig.defaults`): nothing references them (`ui_theme.c` uses 14/24/32 for symbols, as `sim/lv_conf.h`). An existing `firmware/sdkconfig` keeps them until regenerated (`idf.py reconfigure` after deleting it, or menuconfig).
- **After review (fable):** the save task copies the pending list under `s_save_lock` and writes
  under its own `s_write_lock` (an edit never waits for a flash write while holding the display
  lock); the update saves settings and the list once more right before `esp_restart()` (edits in
  its last second); `diag_timer_cb` reads the signed-in socket without `session_lock` (the
  esp_timer task must not wait behind a server task); a failed direct save (no save task) makes
  `shop_store_flush()` report false; the identity toast names the shopping list when that failed;
  PROTOCOL.md says a session `id` is kept only whole.
- **Size** (ESP-IDF 6.1.1, after review): +32 B of DIRAM, +396 B of flash code. Fonts 16/20/48
  off changed nothing: the linker already dropped them. Host tests, sim sweep (408, 0 changed) and ASan sweep (408, 0
  failed) re-run after review.

## Companion runtime fixes (2026-12-11, merged into dev 2026-12-12)

Review findings in the Rust companion. Not run against a board.

- **No `panic = "abort"` in the tray** (`app/Cargo.toml`): it made every `catch_unwind` safety net (feeds, poller, lanes, runner, runtime) end the whole tray. `run()` (`app/src-tauri/src/lib.rs`) installs a panic hook that writes the panic's location and thread (never its message, which can carry outside text) to `bureau-tray.log`, then runs the default hook.
- **A slow send is not silence** (`bureau-core/src/session.rs`): nothing is read while a frame goes out, so a 45 s cover could be followed at once by "no answer from the board for 40 s". Each send now moves `last_heard` on by however long it took (not to "now": a ping enters the socket buffer at once even when the board is hung, so the dead-board test still ends at exactly 40 s), and the select is `biased` with the board's frames read before the silence limit. Test: `a_slow_big_send_does_not_count_as_silence` (a sink that takes 45 s for a 248 KB frame; fails on the old code with `Lost("no answer…")`).
- **Feeds are ended, not just aborted**: when a session ends, its feeds get `FEEDS_END_GRACE` (1 s) to see the channel close and run each feed's `end()` before their task is aborted. A feed whose read is still running after that second is aborted without `end()` (as before): ending it later from a task of its own could pause the poller the next session's feed has just resumed, since pollers outlive sessions. A `FeedSet` with no feeds now waits for the channel to close instead of forever. Test: `the_feeds_are_ended_when_the_session_ends` (fails on the old code: `end()` ran 0 times).
- **Blocking I/O off the async threads**: the board's `diag` is written on a blocking thread (`bureau-providers/src/handler.rs`, the sink is now an `Arc`; test checks it runs off the session's thread); `selfupdate::install` hashes and stages the installer (up to 300 MB) in `spawn_blocking`, the launch stays async (`stage` + `start`); the runner reads the token and certificate once per attempt on a blocking thread (`BoardLink::read_credentials`, then `connect_as`; `connect()` reads off-thread too), and "paired" comes from that read. Test: `credentials_for_async_code_are_read_off_the_async_thread` (one read, on another thread).
- **Tray Pause/Resume** (`app/src-tauri/src/tray.rs`, `commands.rs`): the menu item ran `Companion::start()` on the UI thread (a resume joins the old runtime, up to ~3 s) and skipped the window's pause gate; it now runs `Ctx::toggle_paused` (through `set_paused` and its gate) on a blocking thread. `Gate::enter` returns a guard that leaves on drop (a panic or a cancelled update check no longer leaves the gate shut). Tests: `the_tray_toggle_pauses_and_resumes_through_the_same_gate`, `a_gate_left_by_a_panic_lets_the_next_run_in`.
- **Govee port after a restart** (`bureau-providers/src/govee.rs`): the old listener holds 4002 until its next 500 ms read timeout. When the first bind finds the port in use, a thread asks again up to 5 times 250 ms apart (`start()` stays non-blocking; the warning no longer mentions the Python companion). Test: `the_status_port_is_asked_for_again_while_a_previous_listener_lets_go`.
- **One TLS provider**: `bureau_core::tls::provider()` is used by `github_http` too. Both lockfiles now lock rustls 0.23.48; that release deprecates `ring::default_provider` (no post-quantum groups) and offers no other way to build a ring provider (its parts are private), so the deprecation is allowed in that one function. The mock board keeps its own call with the same allow, because it deliberately has no bureau-core dependency. Ring stays; no aws-lc.
- Checked in WSL: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (1,261 passed, 0 failed); tray: `cargo fmt --check`, `cargo clippy --locked --target x86_64-pc-windows-gnu --all-targets -- -D warnings` with no warnings, and its 44 unit tests run on Windows (with `WebView2Loader.dll` next to the test exe).

## CI and repository settings (2026-12-11, merged into dev 2026-12-12)

Not run in CI before the merge (no run was started from the branch); the YAML parses and `cargo deny` was run locally.

- **Tray app in CI**: the Windows `companion-rs` job now runs `cargo fmt`, `clippy -D warnings` and `cargo test` on `companion-rs/app` (MSVC, natively; locally it is still cross-built for gnu). First time its tests (`app/src-tauri/tests`, including `tray_window.rs`, which starts the real exe) run on a CI runner.
- **Cargo cache**: `Swatinem/rust-cache` v2.9.3 on both `companion-rs` jobs (Windows also caches `app/target`) and on `firmware-host-tests`.
- **Signed profile**: `firmware-signed` runs only for a push to `main` that changes the firmware, or by hand with `signed`; pull requests no longer build it (~5 min each).
- **Path filters**: `PROTOCOL.md` runs both halves, like `protocol/`.
- **Signing key pin**: the Draft release workflow refuses to sign without `BUREAU_SIGNING_PUBKEY_SHA256` (still unset in the repository: set it before the next release, docs/SECURITY.md); main's CI warns instead.
- **Pins**: the two remaining `actions/upload-artifact` v4 pins are now v7, like the rest.
- **Dependabot**: cargo updates for both workspaces (minor/patch grouped, weekly) and action updates, all against `dev`.
- **Advisories**: new weekly `audit.yml` (`cargo deny check advisories`, cargo-deny 0.22.2 via `EmbarkStudios/cargo-deny-action` v2.1.5) with an advisories-only `deny.toml` per workspace. It failed at first: `serde_json` 1.0.154 had RUSTSEC-2026-0649, -0650 and -0659; both lockfiles are now on 1.0.157 (`5cf2d20`). `serde`/`serde_core`/`serde_derive` 1.0.229 are yanked (a warning, still so).
- **.gitignore**: `.archify/`, `/companion/`. **.gitattributes**: `* text=auto eol=lf` and binary types; the index was already LF, so renormalizing changes no file.

## The Claude tracker, split (2026-12-11, merged into dev 2026-12-11)

`bureau-core/src/claude_tracker.rs` (2,529 lines) is now the folder `claude_tracker/`. This is a pure move: `Tracker`'s interface, every public item and path (`bureau_core::claude_tracker::{Tracker, ClaudeConfig, Focus, NoFocus, State, Claude, ClaudeFeed, AlertSink, Forecast, forecast, …}`), behaviour, log wording and the state file's format are unchanged.

- **`mod.rs`**: the public surface (constants, `Focus`/`NoFocus`, `ClaudeConfig`, the `Tracker` struct with `new`/`start`/`payload`/`update`/`resend`/`doctor`, `Claude`, `ClaudeFeed`), with the end-to-end tests (payload order, resend, private spool, "Show on PC", config, capability, feed, doctor).
- **`sessions.rs`**: `State`, `Session`, reading a spool file, and `Tracker`'s `drain`/`apply`/`expire`, which session needs you (alerts, the terminal in front, `show_target`), with their tests.
- **`usage.rs`**: pace (`pace_of`), `Forecast`/`forecast`, the readings history and the usage alert, with their tests.
- **`store.rs`**: the state file: `load_state`/`save_state` and the row converters (`session_from_state`/`session_to_state`, `state_pids`, `window_ok`/`window_value`, used only there), with the restart tests.
- **`test_support.rs`** (tests only): `FakeFocus` and the helpers the tests share.
- Tests: bureau-core 540 before (507 unit + 33 integration; 47 tracker tests), 540 after, all 47 tracker tests kept unchanged. Checked: fmt, clippy `-D warnings`, `cargo test --workspace` (WSL).

## The light view (2026-12-05, merged into dev 2026-12-11)

Step 2 of the fourth architecture pass.

- **Light view** (`firmware/main/ui_light_view.c/.h`, GLOSSARY.md "Light view"; no LVGL): from a light in
  the model and its tap ledger entry it answers how the light reads: the caption ("Setting 50 %…",
  "Searching…", "Unverifiable", "1 not responding", "1 of 2 on", "On · 80 %") and its tone, the
  control (bar, power button with its "Turn on / Turn off / Switch", On and Off, or the hint when
  away), the warning dot, whether it offers colours and scenes, the bar's level, and which On / Off
  button stands out. Also what a tap asks (`ui_light_tap`: ask, explain, or let the On / Off
  buttons decide), the group rule (`ui_light_group_rule`: a group is never toggled), what "All
  off" asks of each light, the explaining toast's words, the Lights header ("2 of 3 on · 1 not
  responding") and the Edit sheet's rows ("Hiding…", "No response", the reason).
- `ui_lights.c` (cards, header, Edit sheet, colour sheet's checks) and `ui_home.c` (light chips,
  their caption, a chip's tap) only paint its answer and turn tones into theme colours. No static
  RAM added (the answer lives on the caller's stack; its strings are literals in flash).
- **No behaviour change, verified (2026-12-11):** the 408 renders of `firmware/sim/scenarios.txt`
  (52 of them lights) are byte-identical from `dev`'s simulator and this branch's. Host tests pass
  under ASan/UBSan (light view: 237 checks, with four cases added in review). `idf.py size`: no DIRAM
  added; flash code 504 B smaller.
- Tests: `firmware/tests/test_light_view.c` (a table of light + tap -> caption / tone / control,
  then hints, looks, the bar, On / Off, the tap and group rules, All off, the header and the Edit
  rows), in `tests/build.sh` with ASan/UBSan.

## Rust companion: one Companion update module (2026-12-05, merged into dev 2026-12-11)

Step 4 of the fourth architecture pass.

- **Companion update** (`bureau-core/src/companion_update.rs`, GLOSSARY.md "Companion update"): `skipped(dir)` / `skip(dir, version)`; `CompanionUpdate { get, repo, token, dir, current }` with `check()` (the newest Release carrying the installer, strictly newer than `current`, not the skipped version; was `selfupdate::check`'s five arguments plus a copied `load_state(..).get("skipped")` in the CLI and the tray) and `install(offer, &Installer { exe, tmp, key, launch })` (`selfupdate::install`, unchanged, every check kept); `verdict(Facts { installed, publisher_key, elevated }) -> Verdict` (`Offer`, `NotInstalled`, `NoPublisherKey`, `Elevated`, in that ladder order, with `reason()` in the words the CLI printed and `is_failure()` for the exit code; was inline in `bureau-cli/src/self_update.rs`). `Facts::of(&installer)` reads the marker, the compiled-in key and the elevation. `bureau self-update` and the tray only render these; the tray still only looks (no install UI).
- **One state reader** (`bureau-core/src/update_state.rs`, folded into `companion_update`
  by architecture review 7): `read(dir, name)` / `set(dir, name, key, value)` with the one 16 KiB cap, for `update-state.json` (skipped) and `updates-state.json` (declined, `updates::declined`). File names and formats on disk unchanged.
- **Signing out of the shipped library:** `generate_key` and `sign_release` moved from `selfupdate.rs` to `bureau-core/src/release_signing.rs` behind the `release-signing` feature, enabled only by dev-dependencies (bureau-core's own, so `cargo run -p bureau-core --example release_sign` works as before, and bureau-cli's for its tests); the `bureau` binary and the tray carry only the verifier. The installer-name rule is one function, `selfupdate::usable_installer_name`, used by signing, `verify_manifest` and `install`.
- `bureau check-update` and `bureau self-update` make the GitHub door one way (`GithubHttp::web()`, error printed once in `github_door`); the tray uses `GithubHttp::web()` too.
- Tests: the check, skip and ladder in `companion_update`; the state files in `update_state`; the CLI's tests keep the words, the release page filter, the yes/no question and the exit codes (the ladder is driven through `Facts`, not the real OS). Removed CLI tests whose policy is now covered in core: skipped version, not installed, no key (now one table over the three refusals).
- **Behaviour changes:** none intended. The tray reads the skipped version inside the check (a capped file of a few bytes) rather than on its blocking thread with the config.
- Checked (2026-12-11): fmt, clippy `-D warnings`, `cargo test --workspace` (WSL); the tray app's
  clippy for x86_64-pc-windows-gnu. Security review (fable): nothing serious; signature checks,
  version comparison and downloads unchanged. On its advice the `release_sign` example requires
  `release-signing`, and `installer/build.sh` refuses to build if a shipped program's normal
  dependencies switch the feature on (`cargo tree -e features,normal`).
- Left (pre-existing, low): a skip matches the version string (`0.4` vs `0.4.0`); a signed
  pre-release re-marked as a release would be offered; the installer is held in memory.

## Integration reports (2026-12-10, merged into dev 2026-12-11)

Step 3 of the fourth architecture pass.

- Each integration's `report(config, outside)` reads and decides, building and starting nothing:
  on, not configured, or unavailable on this computer, with lines saying what it does or why
  not, and the warnings its section readers left. `open` starts from it and returns it with the
  live integration. The assembly keeps the reports (`Running::integrations` for the tray app,
  no new UI) and `bureau doctor` prints them instead of working each decision out again.
- `doctor` now also reports Transit, GitHub, Countdowns, Uptime and Shortcuts (it was silent on
  them); the lines it printed before say the same. Compared before/after on Linux with a test
  config.
- `doctor` makes the config folder absolute first: opening the OS's providers moves a Windows
  process's working folder to the system's (found in review).
- Verified: fmt, clippy, every workspace test; the tray app's clippy for x86_64-pc-windows-gnu.
- Left as is: the lights decision still exists in two forms (`lights::reach` for the report,
  each kind's `claim` for the running list; they agree today, and a test compares them on two
  configs); `doctor` prints all at once after the readings' and media's waits.

## The web server's socket table, pure and tested (2026-12-05, merged into dev 2026-12-11)

Step 6 of the fourth architecture pass.

- **Moved, no behaviour change:** the 16-slot table of {fd, listener, connection generation,
  receive deadline} left `hub_server.c` for `hub_sockets.c` (pure: no ESP-IDF, no lock, time
  passed in). `hub_server.c` keeps the mutex and calls `shutdown()` itself, with the mutex held,
  when `hub_sockets_may_shut()` says the generation is still current or `hub_sockets_expire()`
  names a socket past its deadline; `on_close` asks `hub_sockets_forget()` whether the socket was
  ever its. Same size in RAM, no `IRAM_ATTR`.
- **Moved:** `hub_server_collect_diag()` is `diag_collect()` in `diag.c` (beside `perf.c`, which
  stays pure); `diag_work` and GET /debug/perf call it, the numbers are the same.
  `ota_ask.c` now includes `hub_proto.h` itself (it came through `hub_server.h`).
- **Tests:** `tests/test_sockets.c`: a recycled fd is not shut down by a stale generation (same
  or other listener), generation 0 and a NULL owner never shut anything, deadlines due at the
  deadline and named again until the close, cleared on sign-in and gone with the close, a full
  table refuses without disturbing what it holds, closes of sockets never registered,
  and a generation never 0 when the counter wraps (found in review).
- **Verified (2026-12-11):** firmware host tests; `idf.py build` with no warnings in `main/`;
  `idf.py size`: no DIRAM added (flash code +336 B).

## Simulator scenarios and the render sweep (2026-12-11, merged into dev 2026-12-11)

Step 1 of the fourth architecture pass.

- `firmware/sim/scenarios.txt`: every simulator render as one named line (name, state, view,
  `VAR=value`s), with the states, views and settings explained at its top (was ~50 `getenv`s
  explained only in `sim.c`'s header). 408 scenarios.
- `firmware/sim/sweep.sh` renders them all in parallel under a clean environment and compares
  each image's sha256 with the committed `renders.sha256`; `--bless` rewrites it, `--only`
  narrows, `--sim` takes another binary (a "before" copy), `--asan` runs the sanitizer build
  instead (`asan_sweep.sh` is now a wrapper). `BUREAU_DATE` (new) and `BUREAU_CLOCK` freeze the
  day and the hour, so renders are the same on any day.
- The settings rail's geometry comes from `ui_settings.c` (`ui_internal.h`) instead of a copy in
  `sim.c`; the firmware's behaviour and RAM are unchanged.
- CI's `ui` job runs the sweep after the ASan sweep.
- Verified: two sweeps identical and equal to `renders.sha256`; the ASan sweep clean (408
  renders); `firmware/tests/build.sh` passes. Review fixes (Antigravity): `--only --bless` could
  skip writing the file and still say it had; `--sim` outside `build/` couldn't find the example
  messages; settings could glob; `BUREAU_CLOCK` could land an hour off on a DST day.
- Used for step 2 (light view): 408 renders before and after, byte-identical.

## Rust companion: the board's slots in one module (2026-12-05, merged into dev 2026-12-11)

Step 5 of the fourth architecture pass.

- **`bureau-core/src/board_slots.rs`** (GLOSSARY.md "Board slot"): every text limit the companion fills, named after what the board stores (`ID`, `LIGHT_NAME`, `SCENE_NAME`, `SHORTCUT_LABEL`, `MEDIA_TEXT`, `LYRIC_LINE`, `AGENT_PROJECT`/`DETAIL`/`NAME`/`MODEL_LABEL`, `GITHUB_*`, `TRANSIT_ROUTE`/`LABEL`, `SITE_NAME`, `ACTION_ERROR`) and the light tolerances (`COLOR_TOLERANCE`, `KELVIN_TOLERANCE`, the board's `TAP_RGB_TOL`/`TAP_CT_TOL`); `takes_id` (can the board name this id back), `fit` and `fit_printable` (cut at a whole character). The constants that were re-declared in lights, light layout, shortcuts, Claude, the Claude tracker, actions, the providers' lights, Govee, media, lyrics, GitHub, transit, uptime and `govee_setup` are gone. The mock board keeps its own copy (it must not trust what it checks).
- **Cross-check**: `protocol/fixtures/<type>/full-slots.json` for lights, config, claude, github, transit, uptime, lyrics and action_result, each string exactly at its limit. `firmware/tests/test_fixtures.c` (`check_full_slots`) checks the board keeps each whole and that its buffer is that size; `bureau-core/tests/board_slots.rs` checks each equals the module's limit.
- **Behaviour changes:** the id rule now refuses every control character, C1 (U+0080–U+009F) included, everywhere: a `[[lights]]` id or a `[[light_groups]]` id with one is left out / refused, and so is one named in a layout edit from the board (before: only C0 and DEL; shortcuts already refused C1). PROTOCOL.md says what "control characters" means. A model label read back from the Claude state file is cut to 15 bytes (was 31; PROTOCOL.md and the board's `model_label[16]` say 15).
- Not changed, noted: ~~the parser keeps 159 bytes of a track's title (`HUB_MEDIA_TEXT_LEN`) but the model stores 95 (`UI_TITLE_LEN`, by `snprintf`, which can cut inside a character), so `media` has no full-slots example; the companion still sends 159~~ (fixed 2026-12-11, firmware fixes from review: the model copies with `hub_utf8_copy`, `MEDIA_TEXT` is 95, `media/full-slots.json` checks both halves). Light card names are sent whole (the board cuts them; `all` is cut here). The firmware's `id_copy` keeps a `\n` in an id and lets C1 through (PROTOCOL.md says so; the companion and the mock board refuse both). Still outside the module: `countdowns` cuts its titles at 60 characters, not bytes (the board keeps 63 bytes), and transit lines and token model names have no slot or full-slots example yet. `COMPUTER_NAME` was added after review.
- Checked: fmt, clippy `-D warnings`, `cargo test --workspace` (WSL), `firmware/tests/build.sh` (WSL).

## Rust companion: one integration per kind, a router of actions (2026-12-05, merged into dev 2026-12-05)

Step C of the third architecture pass.

- **Integrations** (`bureau-providers/src/integration/`, GLOSSARY.md "Integration"): stats, media (with lyrics), lights, Claude (with the flash lights), transit, GitHub, countdowns, uptime, shortcuts. Each has `open(config, outside) -> Option<Self>` (`Outside`: the config folder, secrets by name, the internet doors `Internet`, the OS's providers `Os`) and the one interface `Integration`: its feeds with their refreshers, capabilities beyond its feeds, the handler of its `ActionKind`, a config message. They live in bureau-providers because the sources, their section readers and the `WebGet` port are there; bureau-runtime keeps the real doors (`web_http`, `calendar_http`, `uptime_http`) and the list (`Assembly::with`, in `hello`'s order). The per-source functions of `assemble.rs` and its `with_parts` wiring tests are gone; each integration's module tests config → none / capabilities / feed / handler, and the handler's throttle and refusals.
- **Router** (`dispatch::Router`): an action's kind → the handler its integration registered; a kind with no handler is "not supported". `lane::Lane` is the one helper for "one blocking worker per lane, a time limit, refuse while stuck" every handler uses. Throttles, unchanged in numbers and words: shortcuts `RateLimiter` (1 s gap, 5 in 10 s) and one lane; media one lane; agent and GitHub one a second (governor) and one lane each; lights 5-tap burst then 10 a second per light, a lane per entry plus one for hide/show and one for unknown ids, and the hide/show write allowance (16, then one a second), now all in `LightsHandler` (`Lights` asks the caller's `may_write` only when a write would happen; its edit lock stays, as correctness, not a throttle). Each handler now has its own log budget (was one for all).
- **Refreshers**: made by the integration and handed to each session's `FeedSet` with the feed's spec (`FeedSet::with_refreshers`); `FeedSet::refresher(name)` is gone.
- **Behaviour changes:** "open PR" works wherever GitHub is configured and the OS can open a page (its own `UrlOpener`, the same `ShellExecuteW`), no longer through the shortcut runner; without an opener it is "not supported" before the once-a-second allowance is spent. An action of a kind nothing here handles is answered "not supported" (before: `shortcut` without a runner and `agent` without `[claude]` and `github` without `[github]` said "unknown id", and with no runner, lights or Claude at all no answer came). Media controls work wherever a media provider exists, runner or not. Lyrics' HTTPS door is built only when there is `media` for them to follow. Capabilities in `hello` are unchanged: `assemble/tests.rs` holds a table recorded from the old assembly (15 configs x secrets x player x runner) and the new one must match it.
- Checked: fmt, clippy `-D warnings`, `cargo test --workspace` (WSL); the tray app with clippy for windows-gnu. Not run: a real board, the Windows-only tests.

## Rust companion: the Runtime and the Board link (2026-12-05, merged into dev 2026-12-05)

Step B of the third architecture pass.

- **Runtime** (`crates/bureau-runtime`, new): `start(dir, config, cancel) -> Running`. It owns the one-companion lock (the only place that decides "already running"), the reconnect loop (was `bureau-cli/src/run.rs`), the assembly and the internet doors (`web_http`, `github_http`, `calendar_http`, `uptime_http`, and the secrets audit with them). `Running` reports a `Status` (connecting, signed in, busy, can't sign in because of a `LinkError`, retrying, stopped because of a `Stopped`), the session's telemetry for the Status page (no longer a process global; the lights' states come from the lights' own readings), and how it ended. `bureau run` is the Runtime plus Ctrl-C and stderr; the tray app depends on bureau-runtime, not bureau-cli, and shows the Runtime's reason when the companion stops or can't start. A cancel aborts the session's task and waits for it before the lock is released and "stopped" said.
- **Board link** (`bureau-core/src/link.rs`): `BoardLink::new(dir, &board).at(host, port)` hands out a WebSocket (`connect`) or the board's HTTPS client (`http`), re-reading the token and certificate each time, with one failure type `LinkError` and its `Remedy` (pair, wait, retry, fix). run, probe, update, screenshot, perf, board-info and the app's "paired?" all use it; `HttpError` is gone.
- **One internet GET port** (`bureau-core/src/web.rs`, `WebGet`, re-exported by providers): the release lookups (`releases`, `selfupdate`, `updates`) use it instead of their own `Get`; `GithubHttp` implements it with its rules unchanged (the token only to `https://api.github.com`, dropped on a host change, 5 redirects, size caps).
- **Behaviour changes:** the tray shows why the companion stopped (the Runtime's words, not "see bureau-tray.log"); with both a held lock and a broken config.toml the tray now reports the config error, not Blocked; "token changed" is decided after a connection succeeds; `board_firmware`'s errors use the Board link's words (e.g. "no answer to hello within 5 s" for "no welcome"); a light whose reading has an unknown `link` shows as found, not "unknown".
- Checked: fmt, clippy `-D warnings`, `cargo test --workspace` (WSL), six Runtime tests against the Rust mock board; the tray app with clippy for windows-gnu. Not run: the tray app's window, the Windows-only app tests, a real board.

## Rust companion: one config module and one secrets module (2026-12-05, merged into dev 2026-12-05)

Step A of the third architecture pass.

- **Secrets** (`bureau-core/src/secrets.rs`, `Secrets` behind the `CredentialStore` seam, environment injected): value, saved, source (variable / keychain target / missing, which doctor prints) and save, serialised. Variables beat the keychain everywhere and are trimmed; a blank one is not set. The four copies of that rule are gone (CLI `secret()`, `credentials::load`, doctor, the tray app's `secret_saved`); the app's 30 s cache wraps `Secrets::saved`. The GitHub token is read for every release check whether or not `[github]` exists (docs/SECURITY.md says why).
- **Config** (`bureau-core/src/config/`): one section reader per section (`github`, `transit`, `updates`, `sites`; `[[lights]]` stays in `lights.rs`), TOML in, typed value and notes out, no I/O and no secrets. Providers build their configs from these (`GithubConfig::from_section`, `TransitAppConfig::from_section`, `StmConfig::from_section`, `Site`); the settings window's views, doctor (new `Config` lines for the notes), the update commands and the assembly read the same sections. `config::edit::edit` is the one write path for the settings window, the board's hide/show, the Lights layout and `govee-scan --add`: lock, capped and link-refusing read, change, the whole result read again, refused if it doesn't load or reads worse (a note the file didn't have), atomic replace.
- **Drift fixed (behaviour now the companion's, shown the same in the window):** `updates.firmware = 0.0` or `[]` is off in the settings window too; GitHub repository names are 1-100 characters a side with no `..` in the window, the feed and the release checks (`releases.rs` had a third copy), and a name with spaces around it is left out of the window as the feed always did; the window's Transit label is the source that will run (the Transit app needs its key saved and stops, else STM needs its key and the metro or a stop), and its stops are that source's; "is this light usable" is `lights::check`, which each light kind's `claim`, doctor (a Govee `ip` that is not an address now reads "not usable") and the window (`problem` on each light) all call.
- **Not moved:** `[countdowns]` and `[media] lyrics` readers stay in providers (no drift; countdowns would pull `jiff` into core); `[claude]` and `[[shortcuts]]` already lived in core. `Config::rest` is still public for the readers that take the raw table.
- Checked: fmt, clippy `-D warnings`, `cargo test --workspace` (WSL); the tray app with clippy for windows-gnu. Not run: the tray app's window, a real keychain.
## Wire types out of ui.h (2026-12-05, merged into dev 2026-12-05)

- **Moved, no behaviour change:** the data each message carries (`ui_stats_t` ... `ui_shortcut_t`,
  `CAP_*`, `UI_ACT_*`, `UI_CI_*` and the other enums and size macros) left `ui.h` for
  `ui_types.h`, which has no UI in it. `ui.h` includes it and keeps the UI commands (`ui_set_*`,
  `ui_init`, `UI_TAB_*`, ...), so its includers are unchanged. `hub_proto.h`, `weather.h`,
  `ui_model.h`, `ui_taps.h` and `ui_actions.h` include `ui_types.h`: the parsers (`hub_proto.c`,
  `weather_parse`), the tap and action ledgers no longer see `ui.h`. Files that call or define UI
  commands include `ui.h` themselves: `ui_model.c` (it defines the model's `ui_set_*`),
  `ui_agents.c` (`UI_TAB_*`), `weather.c`'s fetching task (`ui_set_weather`) and four tests.
- Checked: host tests; `gcc -MM` shows `ui.h` only under `ui_model.c` of the parser/model files;
  simulator renders (24: 12 views x states all/offline, `BUREAU_CLOCK=9:41`) base a2643f9 against the
  branch, all identical; `idf.py build` clean. Not flashed.

## The action ledger (2026-12-05, merged into dev 2026-12-05)

- **Moved:** every action but a light's is sent through `ui_actions_send()` (`ui_actions.c`, pure,
  the model's clock), which records it until the `action_result` with the same kind and id settles
  it (done / refused) or its wait runs out; each kind's wait, how long an outcome is kept, what a
  new send replaces and whether it goes out offline are one table. Pages only draw it
  (`ui_actions_find`) or react to `ui_actions_answer()` on `UI_EV_RESULT`; none reads `g_ui.result`.
  Shortcuts' two `ui_req_t` per key (and `ui_req_*` in `ui_comp`), the Agents page's
  `s_show_*` / `SHOW_WAIT_MS` and GitHub's unmatched toast are gone. The tap ledger stays beside it.
  The pending seek / volume stay in `ui_model.c` (settled by `media`, not by an answer); a refused
  seek or volume still ends them there whatever the ledger says, so they behave exactly as before.
- **Changed on purpose:** GitHub toasts only the answer to a pull request it asked to open (by id),
  waits 12 s (past the companion's own 10 s limit), and hears it built or not (page `model` hook).
- **Kept as it was:** a second tap on a shortcut restarts its wait (its first answer counts for it);
  one agent "Show" at a time, a new one forgets the other's answer; every media answer is heard
  (each refusal toasts), with a 12 s wait so the companion's "timed out" still shows.
- **Small differences, not reachable in normal use:** an answer for a media action the board never
  sent, older than 12 s, or pushed out of the 16 slots (16 unanswered sends) is no longer toasted;
  the "Show" wait survives a rebuild (theme change) instead of being dropped with its answer; a
  second "Show" clears the first row's "..." at once instead of on the next 1 s tick.
- **Tests:** `tests/test_actions.c` (160 checks): per kind send → pending, its answer settles,
  another id / kind / a light is ignored, refusal with reason, timeout and late answer, two in
  flight per kind's rule, offline ("Not sent"), shortcut outcome times, full ledger, clock wrap.
- Checked: host tests; simulator sweep base 7882520 against the branch, 197 renders (16 views x
  10 states and 37 action cases: shortcut taps / answers / late / offline / double, agent Show,
  Music seek / play / refusals, GitHub pull requests, lights refusals), 194 identical; the 3 that
  differ are the GitHub answer now toasted (`ok`, `fail`) and a media refusal for an action never
  sent no longer toasted. Not flashed.

## Screen state behind a seam (2026-12-05, merged into dev 2026-12-05)

- **Moved, no behaviour change:** the rules for do not disturb (the night schedule and the moon
  button's override until the night starts or ends), focus sessions, screen sleep (sleep with the
  computer, off at night, idle-off, the 60 s wake hold, the update screen and the "Allow?" question
  keeping it lit), when Standby opens, the backlight level and whether an alert may light the
  screen are in `ui_screen.c` (pure: time and settings passed in, memory in a `ui_screen_t` that
  `ui.c` holds). `ui.c`'s `sleep_cb`, `dnd_check`, focus functions and `bl_wanted` only gather
  inputs and apply the result (wake catcher, render pause, backlight, Standby, toast and chime).
  `g_ui.dnd`, `dnd_override`, `focus_on`, `focus_end` left the model; pages ask
  `ui_dnd_active()` / `ui_focus_active()`.
- **Tests:** `tests/test_screen.c` (89 checks): night schedule with the override, modes, focus
  sessions (rounding, clamping, clock wrap, ending under Standby), wake hold, idle-off, held
  overlays, update and "Allow?", sleep with the computer (also across the clock's wrap), Standby
  opening, backlight in each case, alerts.
- **Kept as it was (noted, not changed):** a screen woken by a rule going away (the computer
  coming back, the night ending) opens Standby on the next tick when the idle time is past its
  minutes; "held" (performance mode, set-up) keeps idle-off away but not off at night or sleep
  with the computer.
- Checked: host tests, a simulator render sweep (212 renders: every view x 10 states plus do not
  disturb, Standby, idle-off, brightness, off at night, sleep with the computer, update, "Allow?"
  and Claude alert cases, `BUREAU_CLOCK=9:41`/`23:30`) base 2724b4a against the branch, all
  identical. Not flashed.
## Rust companion M4 step 7: the Python companion removed (2026-12-05, merged into dev 2026-12-05)

`companion/` (the Python companion, version 0.1.0), `companion-rs/tools/golden/record.py` and the parity test `bureau-mock-board/tests/parity.rs` are deleted; `git ls-files '*.py'` is empty. Python remains only inside the ESP-IDF CI jobs and firmware signing (`firmware/tools/signing.sh`), and as inline `python3 -c` JSON filters in two WSL helper scripts (`companion-rs/app/win-build.sh`, `companion-rs/scripts/win-test.sh`).

**Inventory (every Python subcommand and feed against Rust, Windows):**

| Python | Rust | Note |
|---|---|---|
| `run`, `init`, `pair`, `doctor`, `board-info`, `update`, `check-update`, `screenshot`, `perf`, `transit-find`, `govee-scan`, `claude-setup`, `omp-setup`, `claude-hook`, `claude-statusline`, `self-update` | same `bureau-cli` subcommands | `pair --plaintext` dropped on purpose (Rust requires the pinned TLS certificate, ADR 0003); `screenshot` is always PNG (no BMP fallback) |
| `tray` | `Bureau.exe` (Tauri tray app) | |
| `autostart` | tray setting "Start at login" and the installer's login item | no CLI command |
| `set-token`, `set-stm-key`, `set-transit-key`, `set-github-token`, `set-govee-key` | settings window secret door; `BUREAU_*` environment variables | same keychain entries |
| feeds stats, media, lyrics, transit (STM and Transit app), github, countdowns, uptime, lights (Govee LAN, BLE, cloud scenes), claude (and omp) | `impl Feed` in `bureau-core`/`bureau-providers` | Govee cloud scenes were the one gap, ported first |
| Apple Home lights, macOS and Linux providers | none yet | M2 and M3 (ADR 0005); there is no supported companion for macOS or Linux until then (accepted) |
| Inno Setup installer, PyInstaller | NSIS installer (`companion-rs/installer`) | the installer migrates an installed Python app (`migrate check/apply/cleanup`, `rollback`); kept |
| Python mock board | `bureau-mock-board` | the parity test (Python and Rust boards agreeing over a corpus) passed before it was deleted; `tests/fixtures.rs` is the twin of `test_fixtures.py` and keeps `TOLERATED` |

**Decisions.**
- Golden recordings (`companion-rs/tests/golden/`) stay as frozen data, recorded from the Python companion 0.1.0; they cannot be re-recorded, and a test that differs deliberately says so in its own pinned list.
- CI: the Python companion job, its path filter, setup-uv and the `companion` input are gone. The `macos` input only drove the Python companion's macOS matrix, so it went too. The `windows-installer` and `installer-draft` jobs built the PyInstaller/Inno installer; the Rust installer needs NSIS and WSL (`companion-rs/installer/build.sh`) and is built locally, so those jobs and the `installer` and `draft_release` inputs were removed. `release-draft.yml` already only built the firmware. A CI job for the Rust installer is future work.
- `THIRD_PARTY_NOTICES.md` no longer lists the PyInstaller bundle.
- Not run in this step: CI (minutes are counted), anything on a board.

## Rust companion M4 security review fixes (2026-12-05, merged into dev 2026-12-05)

- **Fixed:** `govee-scan --add` ids fit the board's 23 bytes with their `-2` suffix, and a write that `lights()` would leave a new light out of is refused instead of reported as added; the Bluetooth scan folds advertisements by address as they arrive (`merge_heard`, 1024 addresses) so a busy radio can't crowd out a light's named scan response; every config.toml writer (settings, hide/show, layout, `govee-scan --add`) takes an OS file lock `config.toml.lock` beside the file, waits up to 5 s and then says the file is busy; the track's album is clipped and cleaned, and lyric lines read back from the cache are cleaned; the unverified-TLS source guard also walks `app/src-tauri`; the mock board's and `Identity::write`'s temporary files are private and not predictable.
- **Known trade-off (calendar redirects):** the calendar door judges redirect hops by IP literal and `localhost` only; a name that resolves to an internal address is not caught. The uptime door's check needs `build_pinned_client`, which bypasses the system proxy (a proxy would resolve the name itself), and calendar feeds must keep honouring the proxy like the other internet doors, so the check was not copied. A calendar address the person gave is trusted not to send their companion to the router by a DNS trick; the reply is capped and parsed as a calendar, and nothing of ours is sent.

## Rust companion M4, steps 2-4: the commands still missing (2026-12-05, merged into dev 2026-12-05)

- **Ported** (one commit each): `screenshot` and `perf` (`debug.rs`, over `BoardHttp`, so the pinned certificate, no proxy, no redirect; the screenshot is always PNG for a `.png` name, there is no Pillow fallback); `claude-setup [--write] [--remove] [--settings P]` and `omp-setup [--write] [--remove]` (`claude_setup.rs`, `omp_setup.rs`; same merge rules as Python, a backup before every write, atomic replace, refuses a settings.json that is not a JSON object, never follows a linked spool folder; the commands written are the path of the running `bureau-cli`); `transit-find` (`transit_find.rs`, 2 counted calls through `TransitApp::get`); `govee-scan [--add]` (`govee_setup.rs`, `govee::scan_lan`); `init` (`init.rs`, never overwrites); `doctor` warnings and a hooks section (`doctor_warnings.rs`, `bureau_providers::sysinfo`).
- **Covered by the tray app, not ported as CLI commands:** `autostart` (a tray setting), `set-*-key` (`set-token`, `set-stm-key`, `set-transit-key`, `set-github-token`, `set-govee-key`: the settings window's secret door; the keychain entries are the ones Python wrote) and `tray` (`Bureau.exe` is the tray app). `govee-scan --ble` is accepted and says Bluetooth scanning is not in this build yet (M4 step 1 owns it).
- **Doctor warnings (issue #10):** two companions (companion.lock is held and two or more programs named `Bureau.exe`/`bureau.exe`/`bureau` run besides doctor itself; `bureau-cli.exe`, which the hooks start, is not counted), the board's last saved `diag` below -67 dBm (with how long ago it was reported), and multicast leaving through a VPN-looking adapter (Windows: `GetBestInterface` for 239.255.255.250, then the adapter's name and type; Linux: `/proc/net/route`) while a Govee light is configured by device id (a light with an `ip` is never scanned for). Bureau's own scan goes out of each home-network address, so the VPN warning says lights are normally still found and what to do if one is not. Doctor also prints the board's last report (as Python's did) and the Claude Code hooks installed in settings.json. All three decisions are plain functions with tests; the Windows API calls compile (clippy windows-gnu) but were not run here.
- **Differences from Python, on purpose:** the hook commands run `bureau-cli` itself, not `python -P -m bureau` (a Python-style command already in settings.json is recognised and rewritten); `claude-setup` hooks the seven events Python hooks (not `SubagentStop`); JSON integers beyond 64 bits in settings.json are not kept exactly; `govee-scan` needs port 4002 to itself (a running companion holds it, and it says so instead of finding nothing) and ignores answers from outside the home network, like the companion; `init` on an existing config says so; the `omp` extension names its program `PROGRAM` and runs it without a shell.
- Checked: fmt, clippy `-D warnings` (Linux and windows-gnu), `cargo test --workspace`, `cargo test -p bureau-cli -- --include-ignored` (against the Python mock board). Not run: anything against the real board, the real Transit API or the real lights; the Windows-only `sysinfo` calls; `govee-scan` on a real network.

## Rust companion M4: Govee cloud scenes (2026-12-05, merged into dev 2026-12-05)

The last Python feature with no Rust equivalent (found while taking inventory for step 7; the 2026-12-03 spec puts "cloud scenes" in scope).

- **What it does, as `govee_cloud.py` and `lights.py` did:** `bureau-providers/src/govee_cloud.rs` lists a light's DIY scenes then Govee's (`/device/diy-scenes`, `/device/scenes`) and starts one (`/device/control`) through Govee's developer API; the board's `scenes` are the ones named in the light's `scenes = [...]` (any case, in that order) else DIY then Govee's, at most 8. The id the board uses is `s` plus 6 hex digits of sha256 of the instance and the sorted-key JSON of the scene's value: the same ids Python made, stable across refreshes, so an old id names the same scene or none (`unknown id`). A fetcher thread (`govee.rs`) asks for each light set up by device id once its model is known (scan answer or `sku`), at once, again after 6 hours, or after 10 minutes when it failed; a failure keeps the list the board has. A tap says `not configured` with no key, `unknown id` for an id not in the light's list, and Govee's refusal as `too soon` (429), `permission denied` (401/403), `timed out` or `failed`. Bluetooth lights keep their built-in scenes (no cloud, as in Python); a group never offers or runs a scene (`lights.rs`, already so).
- **The key:** `govee-api-key` (keychain) or `BUREAU_GOVEE_KEY`, read only when a Govee light has a `device` id, sent in the `Govee-API-Key` header only, through a new locked web door `Service::Govee` (host `openapi.api.govee.com`, https, no redirect, TLS verified, no other credential header, and no other door accepts that header). The secrets audit now runs a Govee light against a loopback Govee for every scenario (200, 401, 404, 500, redirect, echo), lists and taps a scene, and requires the header to arrive and the key to be nowhere in the log or on the board.
- **Review fixes:** scene names from Govee pass through `printable` (a name of only control characters is skipped) and the board is sent at most 23 bytes of each (a test builds the fullest frame, 6 lights x 8 scenes of 64 emoji characters plus the 16-entry `all`, and requires it under the board's 16 KB text-frame limit); ids and shown names are made once at fetch time; the fetcher thread is named `govee-scenes` and ends quietly if the web door panics at shutdown; the ids are pinned as literals from Python's hash; the door's runtime fallback has its own test.
- **Differences from Python, on purpose:** scene names are matched against the config's `scenes` with `to_lowercase` (Python used `casefold`, which also folds e.g. German ß to ss); the door honours the system proxy, like the other services' doors (Python's `open_http` did not decide this); the key is read only for a light with a device id (Python read it for any Govee light); the door keeps the runtime it was made on, so the fetcher (a plain thread) can use it; a scene reply with an `ensure_ascii`-different JSON in the id hash would differ only for non-ASCII keys, which Govee does not send.
- Checked: fmt, clippy `-D warnings` (Linux and windows-gnu), `cargo test --workspace -- --include-ignored`; the `lights` message with scenes passes the Rust mock board's checks in a session (`feeds_mock_board.rs`). Never run: Govee's real cloud, a real light.

## Rust companion resource pass (2026-12-04, dev)

Measured with `scripts/measure-companion.ps1` on the development PC (release windows-gnu build, the Python mock board over TLS, nothing playing, 10 minutes, per-process CPU time):

| | before | after |
|---|---|---|
| CPU, connected, average after the first minute | 0.36 % | 0.28 % (0.30 % over the whole run) |
| Peak 5 s sample | 2.2 % | 1.2 % |
| CPU from process start to 5 s | 0.41-0.45 s (two runs) | 0.30-0.39 s (two runs) |
| Private memory / threads at the end | 9.1 MB / 30-38 | 12.4 MB / 29-37 |

- Where the time went: per read, a source's cost was network 1.3 ms (the whole interface table), GPU 1.0 ms (a PDH collect of every process's engines, plus the temperature opening the adapter), CPU 0.45 ms. Now network is 0.23 ms (table every 10 s, rows between), GPU's temperature is asked every 5 s and its counter names the adapter, CPU reads the `_Total` instance. Stats stay at 1 s: the board's 5 s offline rule and one-chart-sample-per-message "last minute" need it, and the protocol cannot say which page is shown.
- `media` is sent when something changes (the board counts the position itself), read every 2 s while playing and 3 s while not; positions within 2 s of the board's count are held back, with a resend every 30 s. **Playing was not measured**: nothing can be played harmlessly here, and the mock board cannot report a player. The Windows media read costs about 1 microsecond with nothing playing; with a track it also fetches the cover on a change. The change from one message a second to a few a minute is covered by tests, not by a measurement.
- The GPU probe runs beside connecting (`StatsFeed::settle` before `hello`, at most 2 s). The probe takes about 40 ms in the program; the "5 s start-up burst" the user measured is not reproduced with the mock board (about 0.4 s), so what else is in it (GitHub, Transit, the Claude tracker, the lights scan) needs a measurement with those configured.
- Pollers stop while the board is not connected (`Feed::end`, `Poller::pause`); a resumed stats feed reads once and waits 300 ms first so rates are not averaged over the pause.
- **EcoQoS is off.** `save_power()` exists but `bureau run` does not call it: on this hybrid CPU it made the process's CPU time about six times larger (start-up 0.4 s to 2.4 s; a 5-minute run 0.30 % to 1.06 %), because the same work runs on a slow core. The budget is CPU seconds, so it stays off; see `windows/power.rs`.
- Remaining cost is about 2-3 ms of CPU a second, mostly the GPU's counter collect and the wake-ups of the per-source threads; below 0.5 % without music is met, with music is unmeasured.

## Rust companion stage D: lights, Claude, Transit, STM, GitHub, uptime, secrets audit (2026-12-04, dev)

- What it built, one task per commit: **D1** the `[[lights]]` model, the `light` action and the `lights` feed (`LightKind` trait; Python's config and answers); **D2** Govee LAN (multicast scan from every home-network address, status listener, unicast control on 4003); **D3** the Claude tracker, `claude-hook`, `claude-statusline [--then]` and the flash lights, writing the files the Python companion writes; **D4** "Show on PC" (find the terminal window from the pids the hook recorded, raise it); **D5** the Transit app source on a monthly call budget (`transit-app-state.json`, with a lock); **D6** STM metro status and bus departures (GTFS-realtime); **D7** the GitHub feed (contributions, open work, CI, ETag, rate-limit holds); **D8** the website uptime checks of the Agenda tab; **D9** the secrets audit.
- **D8 decision: match Python.** `common/uptime.py` is the Agenda tab's website checker, not the PC's own uptime, so that is what the `uptime` message carries (`[[sites]]`, up/down/error, 6 sites, 5 redirects). No `GetTickCount64`.
- **D9, the secrets audit.** Every secret of `SECRETS` gets a made-up value, and so does the key inside an uptime address; each is searched for as is, percent-encoded, hex, JSON-escaped and as base64 at every alignment. `bureau-runtime/src/secrets_audit.rs` runs each feed (Transit app, STM, GitHub, uptime, lights) in a real session against an in-process fake board, under the program's own logging filter at TRACE for every target, against loopback servers that answer 200, 401, 500, a redirect, and a reply that echoes the credential; the log and what reached the board must hold none (credentials come from an in-memory keychain). `tests/secrets_never_appear.rs` starts `bureau doctor` and `bureau run` as processes with every secret in the environment and `RUST_LOG=trace`. A control logs each form on purpose and expects it found; a test fails if a secret is added to `SECRETS` with no fake. Adding a secret, a feed or a log line that carries one is now caught by the build.
- Libraries added in this stage: `prost` (GTFS-realtime messages by derive, no protoc), `socket2` (Govee's multicast and exclusive listener), `jiff` (local time and zones; the tzdb is bundled on Windows only), `url` (`redact_url`, `hostname`, the redirect guard), `html-escape` (`strip_html` entities), `governor` (the per-light and agent rate limits), `serde` with derive and `toml` in `bureau-providers` (typed replies and config), and more `windows` features (job objects for the program launcher, window focus). Stage C's `hickory-proto`, `reqwest` and `base64` serve it too. Several came as replacements for hand-written code, each with its deliberate differences from Python written in its commit: typed `serde` replies instead of walking a `Value` (`lenient.rs` keeps the old forgiveness; a repeated key is now an error); `jiff` for the calendar (Python's naive wall-clock arithmetic is kept, so the golden hours test is unchanged); `html-escape` (a `<` that cannot start a tag is text; a numeric reference that is not a character stays as typed); `url::Url` in `redact_url`; `governor` for the tap and `show` buckets (it only consumes, so a tap the stuck-worker gate refuses has spent a token). Kept hand-written on purpose: `actions::RateLimiter` (peek before the gate, record after; a sliding window) and `throttle::WarnBudget` (a "suppressed N more" summary).
- **Security fixes after each review.** Govee LAN: a scan answer no longer re-points a light that is still answering (a silent one moves once per 10 s), loopback sources only when the scan goes to loopback, no `SO_REUSEADDR` on the listener (`SO_EXCLUSIVEADDRUSE` on Windows), a token bucket per light, a multicast scan with no home-network address sends nothing, TTL 1. Claude: a hung target or foreground window is never raised (`IsHungAppWindow` before any input is attached), state read from the file is cleaned and clipped like a hook event, the `--then` fallback runs `cmd /c` with `NoDefaultCurrentDirectoryInExePath` and `bash.exe` is taken only from Git for Windows layouts, every secret variable is removed from the child, the same session can be shown once per 5 s, usage alerts keep the 20 s gap. Transit and STM: the GTFS feed is walked on the wire one entity at a time (an entity over 256 KB or more than 20,000 entities is refused), byte caps lowered, route, label and alert text clipped to the board's limits, an empty STM body or a zero timestamp is unknown, never "nothing coming"; the Transit state file's times are clamped to now on load and an unreadable month counts as spent. The TLS guard test counts `build_client`, `HttpClient` and `ClientBuilder`, so no file can make a client unnoticed. GitHub and uptime: `referer(false)` (reqwest would send the redirecting page, with an uptime key in it, to the next hop), uptime redirects must be http(s) and a public site may not redirect to a loopback, private or link-local IP literal, an unfollowed 3xx is "down", each web door answers for one service and sends only that service's credential header, GitHub parts read within 60 s are served held, text sent to the board is clipped. D9 itself found one leak: a GitHub reply that echoed the token in its error text put it, or a prefix cut at 80 characters, into the log through "GitHub sent no contributions (...)"; the reply is now scrubbed of the token before it is parsed.
- **Known trade-offs.** Govee LAN is unauthenticated by design: anything on the home network can send a light a command, and answers are trusted only by source address (the home network or this host); the address inside a scan answer is ignored. The Transit budget fails closed: no or wrong `hours` turn the source off (never into all day), a 401/403 stops all calls until restart, and a state file whose month or count cannot be read counts the month as spent, so a damaged file costs a quiet Transit tab, not a month's calls in a day. The uptime checker matches Python's website checker, not the PC's uptime; it honours the system proxy (as Python's urllib does, unlike the board), judges only IP literals in a redirect (no name is resolved, so a name that resolves to an internal address is not caught), and sends no credential of ours. The services' doors (Transit, STM, GitHub) honour the system proxy too, follow no redirect, and keep the key in a header only. The audit cannot cover: a service that echoes only a part of a credential or a transformed one (a hash, a mask), a real service (the real APIs are never called), the Windows Credential Manager path (the in-process half uses an in-memory keychain; the process half supplies every secret by environment, so the keychain is never read), the "from $NAME" lines of `doctor` off Windows (no keychain support there yet), and the Govee key, which no code uses until the cloud API is ported.
- **Deferred to M4:** Govee cloud (scenes) and Govee Bluetooth (`govee-ble` is listed unreachable and a tap says "not supported"); Apple Home lights (M3, refused at start-up on Windows); `claude-setup`; `transit-find`; the `set-*-key` commands (`set-transit-key`, `set-github-token` and the rest; keys come from the environment or the keychain entries Python wrote); calendar feeds and countdowns; `omp`.
- Real board: nothing in this stage has been run against the real board or the real lights; the parity test checks the `lights` and `claude` messages against the Python mock board. Real-service checks (Transit key, STM key, GitHub token) need the user's keys and OK.
- Checked on 2026-12-04: fmt, clippy `-D warnings` (Linux and windows-gnu), `cargo test --workspace` (765 passed, 8 ignored), the parity tests (126 passed), and the Windows builds of the three crates' tests (`scripts/win-test.sh`) run on Windows (792 passed, 0 failed; the process tests of the audit run `target\win\bureau.exe`, which the script now copies there).

## Rust companion stage C: pair, update, check-update, board-info, self-update (2026-12-03, dev)

- `bureau pair`, `update`, `check-update`, `board-info` and `self-update` exist in `companion-rs`. Pairing trusts on first use as Python does; `peek::peek_certificate` is the only unverified TLS read.
- Self-update trusts an Ed25519 key compiled in at build time (`BUREAU_RELEASE_PUBKEY`) and a signed `release-manifest.json`; Python's updater had no pinned publisher. The release key was made on 2026-12-18; a build without `BUREAU_RELEASE_PUBKEY` offers no installs (releases: docs/SECURITY.md, "App releases"). Authenticode is not used.
- The Python mock board gained an OTA endpoint (`--ota-port`); the parity tests (`cargo test -p bureau-cli -- --include-ignored`) pair and update against it.
- `app`/`url` shortcuts start through Explorer, so they don't attach to the companion's console (an Electron program attaches to its parent's console; `ShellExecuteExW` alone left us as the parent). If Explorer can't start it, the old `ShellExecuteExW` path is the fallback and is logged once.
- Not done, by design: background firmware offers, the RSA image signature check, `board-info --live`, `--plaintext`, `set-github-token`.
- Real board: pairing and an update over Wi-Fi have not been run on the real board; they need the user's OK each time. The checkpoint at the end of the stage C plan is the user's to run.
- Checked on 2026-12-03: fmt, clippy `-D warnings` (Linux and windows-gnu), `cargo test --workspace` (434 passed, 6 ignored), the parity tests (56 passed), and the Windows build of `bureau-core`'s tests (302 passed) run on Windows. A release cross-build of `bureau.exe` for windows-gnu runs `--version`, `--help` and `doctor` (no secret values printed: key names and "found/missing", the pinned certificate's public fingerprint).

Deviations from the plan, made during stage C:

- **Libraries instead of hand-written code.** `reqwest` (rustls, no bundled provider, `ring`) for the board's HTTPS and for GitHub, instead of the plan's own HTTP; `hickory-proto` for mDNS messages instead of the `mdns-sd` crate and hand-written parsing; `base64` (`STANDARD`) for the signature and the PEM body; `rustls-pki-types` PEM for certificates; `tempfile` (`persist`) for atomic writes.
- **The TLS guard test is an allow-list.** `tests/unverified_tls_only_in_peek.rs` counts words that build or relax a TLS context or open a connection (`ClientConfig`, `ServerCertVerifier`, `dangerous`, `Client::builder`, `reqwest::Client`, `Client::new`, `peek_certificate`, ...) in every source file and fails unless a file is listed with the exact counts. A new use, in a file not listed or beyond its count, fails the build.
- **Security fixes after review.** Pairing and update (531c1f2): the first mDNS answer for a board is kept (a later one can't replace it), answers must come from port 5353, and the certificate is checked for saving before the person is asked anything. Self-update and GitHub (this stage's last commit): the GitHub client no longer falls back to a default `reqwest::Client` (an error instead; the guard flags `Client::new` everywhere); a checksum line with a multi-byte character at byte 64 and a release size near `u64::MAX` no longer panic; asset names, tags and the release page printed from GitHub's answers go through `text::printable`, and a page address only if it is a GitHub one; `updates-state.json` and `update-state.json` are read with a size cap; `install` takes the running version and refuses a release that is not newer; the installer's name must be `Bureau-Setup-<the tag's version>[-suffix].exe` in `sign_release`, `verify_manifest` and `install`; the staged installer's file stays held open until the installer's process exits (`Started::wait`); a loopback test shows the Authorization header reaches no other host through a redirect.
- **`bureau pair` asks even for one board.** Where Python used the only board mDNS found, the Rust command asks "Found <name> at <address>. Use it? [y/N]" first: anything on the network can answer an mDNS question, so a single answer is not trusted either. `--host` skips the question.
- **Staging folder and its DACL.** The installer is staged in `%LOCALAPPDATA%\Bureau\updates\u-<random>` (`$XDG_DATA_HOME/bureau/updates` or `~/.local/share/bureau/updates` on Linux, `~/Library/Application Support/Bureau/updates` on macOS), never in `%TEMP%`. On Windows the folder is created with an explicit protected DACL, one allow entry (full control) for the current user's SID and nothing inherited (`private.rs`); a Windows test reads the DACL back and checks it is protected and owner-only. On unix it is mode 0700. The installer is started with `C:\Windows\System32` as its working directory. The plan's installer interface says the stage F installer must be per-user (`asInvoker`, no `requireAdministrator`).
- **Elevated Bureau refuses to self-update.** If the process's token is elevated, `bureau self-update` says so and stops before it asks; `install` refuses too. The elevation check itself (`GetTokenInformation`, `TokenElevation`) is not unit-tested, because a test can't change its own token; the refusal's wording and the staging rules are.
- **The release key file** (`release_sign keygen`) is created owner-only (0600; on Windows a protected owner-only DACL), read back and deleted if it isn't, and refused inside a git work tree or, under WSL, on a `/mnt/<drive>` path unless `--force-insecure-path` is given (on drvfs the read-back check usually fails even then). Passphrase encryption of the key is not done: keep the file offline on encrypted storage.
- Known flake: `art::tests::a_thin_strip_is_refused_quickly_without_big_allocations` asserts under 5 s and failed once when the Windows test exes ran under load; it passed on the rerun.

## Review fixes, Low findings (2026-12-02, PR #22)

The Low findings of `docs/REVIEW_2026-12-02.md`, grouped in one commit per area. Not flashed.

Merged into main on 2026-12-03, after the security pass (PR #24). Where the two changed the same
code, the security pass's version was kept, so some items below did not land as written:

- `/update*` has no Host check: security's gate refuses any `Origin` or `Sec-Fetch-*` and does
  not look at Host (ADR 0004). The listeners keep LRU purge with the companion's socket
  refreshed; `hub_sock_evict` was dropped. The route table did move to `hub_routes.c`.
- The trial-firmware 503 is security's, on `/update` itself, not before an Allow is asked.
  Security's grant and downgrade rules, and its settings flush before the slot switch, stand.
- Companion: the board's `wait_s` is clamped to 1-120 s, an offer is stopped with a `cancel`
  event, and a second offer is `in-flight` (security's versions). The updaters read
  `[github] token` as security has it. `webcal://` is turned into https by the calendar provider.
- PROTOCOL.md's paragraph on where `v` is read and the Host rule for update routes were dropped.
  The signing jobs install esptool from security's inline hashed list, so
  `firmware/tools/esptool-requirements.txt` was dropped.

- **Web side:** on port 80 `/update*` run the Host check (421 before any token), which stops a
  DNS-rebinding page from pausing its computer's address; a plaintext companion must reach the
  board by its IP, `<hostname>` or `<hostname>.local`. (Port 80 serves no `/update*` since
  2026-12-11.) Over TLS any name works (the certificate
  already stops a rebinding page). LRU purge is off: each
  listener has one spare socket and, when it fills, closes its oldest socket that hasn't signed
  in, never the companion's (18 of 20 lwIP sockets). The route data lives in `hub_routes.c` and
  is checked row by row in `test_hub`.
- **OTA:** 503 "just updated, try again in N s" while the new image waits to be confirmed,
  before an Allow is spent; `X-Bureau-Force` must match a grant whose dialog said OLDER; a
  pending settings change is saved before the OTA and the new-identity restarts.
- **UI:** unknown network speeds, weather fields and countdown days show "—" (parser: -1);
  Standby's alert line stays one line and no focus-done celebration covers Standby; one
  hold-Standby bit per owner; the shopping keyboard cuts on a character boundary; Agenda
  weekdays from each date (DST); the Music accent fade no longer repaints the whole page per
  frame; `ui_taps_tap` validates first. New sim state `unknown`.
- **Companion:** keychain read off the event loop; an unreadable published checksum fails the
  release; IncompleteRead is a release error and the tray's checks survive anything; the board's
  `wait_s` clamped, one offer at a time, stopped with the session; deep JSON is a protocol error;
  one GitHub-token rule for both updaters (redacted); `pair` uses `protocol.VERSION`; tests use
  keyring's null backend.
- **Providers:** non-finite transit times dropped (also from saved state); linear HTML strip;
  Govee LAN answers only from home networks (and loopback); scan output printable only; state
  files 0600; `webcal://` fetched as https; omp usage hand-off locked.
- **Protocol / mock:** the mock follows the board's transport rules (bad JSON ignored, size
  limits, binary kind/format, brightness 0); PROTOCOL.md fills the gaps (`error.by`, `media.app`,
  length caps, `v`, unknowns, the new 503/403/421); `unknown` fixtures for transit and GitHub.
- **CI / docs:** actions on their current releases (Node 24) with Dependabot; only pull-request
  runs are cancelled; esptool from hashed requirements in a venv; Inno Setup and PyInstaller
  pinned; the ESP-IDF builds fail if `dependencies.lock` changes; README/TODO/AGENTS drift fixed;
  149 French screenshots removed.

Checks after the last edit: companion `pytest` 717 passed, 18 skipped, 1 xpassed (Windows);
`firmware/tests/build.sh` all pass (hub 2,398,415, model 577, fixtures 54 files / 988,
ota_consent 60, agents 84, weather 41, the rest unchanged); `idf.py build` no warnings; `asan_sweep.sh` 120 renders, 0 failed, plus the
`unknown` state and weather/accent cases under ASan; 96 standard renders byte-identical to
4b0d61a (the changes only show with missing data); `unknown` renders inspected.

Still open: the `reset_reason` "wdt" after OTA (see the review for cheap experiments); `ota.c`'s
image-header checks still have no host test (they need an `esp_app_desc_t` stand-in).

## Review fixes (2026-12-02, PR #22)

The High and Medium findings of `docs/REVIEW_2026-12-02.md`, one commit each. Not flashed.

- **Releases (H1):** both updaters list `/releases?per_page=30` and take the newest published
  release carrying their own file, so a firmware release no longer hides a companion one (and
  the reverse). Only the 30 newest releases are looked at.
- **Signing (M1, M2):** signing is its own job (`environment: signing`, `main` only, never a pull
  request, no checkout); builds read only; only the draft jobs write and they run no repository
  code; no checkout keeps credentials; `firmware/dependencies.lock` is committed. **Owner step:**
  limit the `signing` environment to `main` and move `BUREAU_SIGNING_KEY` into it.
- **Pairing (M3):** with a board certificate saved, `bureau pair` refuses to go without TLS
  unless `--plaintext` is given (which forgets the certificate). (Python companion; the Rust
  `bureau pair` has no `--plaintext`.)
- **Port 80 routes (M4):** each listener's `max_uri_handlers` comes from the route table (9 on
  :80 with shopping, 6 on :443), a failed registration is logged, and `/ws` is gated by its own row.
- **All apps (M5):** the sheet adds columns when two rows aren't enough: 11 apps are 6 + 5 with
  Settings visible; 10 or fewer look as before (simulator).
- **Settings (M6, M7):** Forget uses the full SSID, not the label LVGL shortened; Unpair goes by
  the computer's name (named in the dialog) and the list is rebuilt when the pairing screen closes.
- **Performance mode (M8):** network cells that were never built are skipped.
- **Light ids (M9):** ids over 23 bytes or with control characters are skipped at config load
  with a warning, listed by `bureau doctor`, and flagged by the mock board.
- **Bluetooth taps (M10):** a tap's time starts once it holds the radio and taps go ahead of
  polls; a client whose `start_notify` fails is disconnected. A tap stuck behind a long poll can
  still answer after the board's 5 s window (the next lights payload then corrects the board).
- **Installer notices (M11):** the build collects every bundled package's license text into
  `licenses/` (Start-menu entry); THIRD_PARTY_NOTICES has an installer section and `board_7.c`.

Checks after the last edit: companion `pytest` 688 passed, 18 skipped, 1 xpassed (Windows);
`idf.py build` with no warnings;
`asan_sweep.sh` 120 renders, 0 failed; All apps rendered with 11, 10 and 4 apps. The firmware
host tests were not re-run: none of the changed firmware files is built by them. CI on the PR
(run 46903177090): every job that ran passed; signing and the installer were skipped as designed.

Not fixed in that pass (done in the Low pass above): unpinned Inno Setup/PyInstaller, esptool's
dependencies, the `dependencies.lock` check, and the review's Low list.

## UI model pass: tap ledger, attention rules, settings table (2026-12-01, one branch)

Four changes on the firmware's UI side, each its own commit. Verified with the host tests
(`firmware/tests/build.sh`, all pass; the mbedTLS test was not run on this PC) and a simulator
render sweep (854 renders: every view x state, themes, `BUREAU_LIGHTS` / `BUREAU_CLAUDE`
fixtures, light-tap and Agents sequences, `BUREAU_CLOCK=9:41`): base commit against the final
tree, all 854 identical. `idf.py build` (ESP-IDF 6.1.1) is clean. Not flashed.

- **Tap ledger** (`ui_taps.c`, no LVGL): pending taps on lights live in the model, timed by
  `ui_model_now()`. `ui_set_lights` settles, `ui_action_result` refuses, the computer leaving
  clears. Home and the Lights page only call `ui_lights_ask` / the ledger and draw; the
  `lights_pending` / `lights_want` bitmasks and `s_quiet` are gone. One visible detail: a tap
  on Home's chip now also blocks a duplicate toggle on the Lights page (and the reverse).
- **Attention rules and formatters** (`ui_agents.c`, `ui_text.c`, no LVGL): `ui.c` keeps
  overlays, sleep and the backlight. `test_agents.c` covers them.
- **Settings table** (`SETTINGS_LIST` in `settings.h`): key, name, hint, default, parent,
  section in one place; pure `settings_pack` / `settings_migrate` / `settings_unpack` with
  migration tests; `settings_on(key)` for other tasks. Toggles save 2 s after the last change
  (`ui_settings_flush()` writes at once). Nothing flushes before an OTA or identity restart:
  those happen long after a tap, so only a power cut inside the 2 s window loses a toggle.
- **Weather** hides after `WEATHER_MAX_AGE_S` (2 h) without a good forecast even with Wi-Fi
  down (it used to count failed fetches only while connected).

## Encrypted connections and signed releases (2026-12-01, branch claude/archify-claude-code-install-048tov)

docs/WSS_PLAN.md phases 1 to 5; ADR 0003.

- **Signed releases**: "Draft release" builds the signed-update profile, signs it with the
  `BUREAU_SIGNING_KEY` secret, verifies it, and fails without the secret. The secret doesn't exist
  yet (ci.yml's `firmware-signed` job skipped signing on `main`).
- **Board identity** (`tls_identity.c`): ECDSA P-256 key and self-signed certificate made on the
  first start after Wi-Fi is up, DER in NVS (`tls_key`, `tls_crt`, one write per identity),
  fingerprint in Settings > Computer and under the pairing code, "New identity" (forget + restart).
  `CONFIG_MBEDTLS_X509_CREATE_C` / `CRT_WRITE_C` on.
- **HTTPS on 443** (`hub_server.c`, esp_https_server): `/ws`, `/update*`, `/debug/*`; port 80 kept
  the shopping page and, until phase 6 (2026-12-11), the old paths. mDNS TXT `tls=443`. Two server tasks now
  reach the session, so every call into it from `hub_server.c` takes one recursive mutex (the
  session itself is unchanged, ADR 0001 still holds for it); sockets are written from their own
  server's task (an fd -> server table set in open_fn / close_fn). `ota_ask_init()` sets up once;
  one image at a time (409). TLS task stack 10 KB (internal), 3 sockets; `LWIP_MAX_SOCKETS` 20.
- **Companion** (`tls.py`): the saved `board-cert.pem` is the only trust anchor; wss/https on
  `[board] tls_port`; no fallback to plaintext; `bureau pair` shows the fingerprint and asks for a
  match before sending the code; `bureau doctor` says whether the link is encrypted.

Verified: host tests (new `test_tls_identity`, 85 checks, against Mbed TLS 4.1.1 built for the
host, the version ESP-IDF 6.1 ships; `tls_handshake.py`, real handshakes with a pinned Python
client); an Mbed TLS `ssl_server2` serving a board-made identity over TLS 1.2 and 1.3 handshakes
with the pinned client and refuses another board / name; companion `pytest` 615 passed, 19
skipped (24 new TLS tests, identities made per test, none committed); `asan_sweep.sh` 120
renders, 0 failed; simulator renders of the pairing screen and Settings > Computer (with and
without an identity); `idf.py build` with no warnings.

Size: the identity, its UI and the HTTPS server added about 16.6 KB of image and 1.9 KB of
DIRAM.

**Not verified on the board**: key generation time on the S3 (logged at start), the handshake
time (must stay well inside the 5 s offline rule on reconnect), runtime internal heap with the
second server task (10 KB stack) and PSRAM per TLS session, album-art frame time over TLS
compared with ws://, and that two servers plus the phone page fit in the sockets.

## Board debug pages (2026-11-30, branch feat/board-debug)

`GET /debug/screenshot` (BMP streamed from the panel's frame buffer, 8 rows per chunk under the
display lock, one 12.5 KB PSRAM buffer) and `GET /debug/perf` (frame timing, touch, heap, stacks),
off by default behind Settings > Computer > "Debug pages" (`SET_DEBUG`, bit 31, saved with the
other bits in the existing coalesced write), token + paired + Origin/Host checked
(`hub_route_gate`, pure, tested). Companion: `bureau screenshot [out.png]`, `bureau perf [--json]`.
PROTOCOL.md "Debug pages", docs/SECURITY.md. Idea from Desk Hub (MIT), code written new.

Verified: host tests (`test_hub` gate / BMP header / perf JSON, new `test_perf`, `test_settings`),
companion tests against a fake board (BMP to PNG checked pixel by pixel), simulator render of
Settings > Computer with the switch off and on, `idf.py build` with the new files. Size: image
+4.6 KB, DIRAM +608 B (all `.bss`/`.data`; no new `IRAM_ATTR`).

**Not verified on the board:** that the frame buffer pointer from `esp_lcd_rgb_panel_get_frame_buffer`
holds the picture as LVGL wrote it (byte order, no bounce-buffer surprise), that streaming 768 KB
over Wi-Fi inside the httpd task (one task: other sockets wait about a second, send timeout 12 s)
doesn't disturb the companion's WebSocket, the chunk seams on an animating screen, the real
frame numbers (and what they say about TODO #11), and that LVGL's `REFR_START`/`REFR_READY`
events bracket a whole refresh as assumed.

## Agents extras (2026-11-30, branch feat/agents-extras)

Not run on the board. Idea and some of the shape from deskhub (MIT; credited in
`claude_tokens.py`); nothing taken from ClawPal.
- Token totals and a 7-day chart: `providers/common/claude_tokens.py` reads
  `~/.claude/projects/**/*.jsonl` incrementally (a byte offset per file, whole lines only, a
  repeated streamed message counted once), keeps counts per local day and model and nothing
  else, in a background thread every 30 s. input + output + cache-creation tokens (cache
  reads left out: they'd be thousands of times larger). New optional `tokens` in `claude`;
  absent when there are no transcripts or nothing in a week, and the board then has no pill.
  The transcript format is undocumented: if Claude Code changes it the widget just goes away.
- Pace forecast: `usage.<window>.eta_s` / `lasts`, from the tracker's readings (recent rate
  over 90 min / 24 h, else the average since the window began); skipped for a reading older
  than 15 min.
- Quieter alerts: `[claude] done_delay_s` (30) holds the "turn ended" light flash; a terminal
  in front clears pending alerts and demotes `input` to `done` in the payload. Windows only
  (`window_focus.py`, ctypes); elsewhere nothing is cleared.
- Show on PC: the hook records its parent process ids (Windows, up to the desktop shell), the
  tracker keeps them per session (`claude-state.json` too), `can_show` marks the sessions,
  `action` kind `agent` / `show:<id>`. Verified here: the chain, finding the terminal's
  window and the foreground check against the real Windows Terminal; raising a window that is
  already in front. Not verified: raising one that is behind another program (Windows'
  foreground rules; the AttachThreadInput route is the usual workaround), several tabs of one
  Windows Terminal window, macOS and Linux (no button there).

## Synced lyrics (2026-11-30, branch feat/lyrics)

Not run on the board: host tests, simulator renders and an ESP-IDF 6.1.1 build only.

- Opt-in: `[media] lyrics = true` (default off) looks the playing track up on lrclib.net (artist,
  title, album, length: the README says so). Off: no `media.lyrics` capability and no request
  (a test replaces `http_get` and asserts it is never called).
- Companion (`providers/common/lyrics.py`, `LyricsFeed`): LRC parser (several stamps per line,
  `[offset:]`, metadata and per-word tags dropped), `/api/get` then `/api/search` (hits within 3 s of
  the track's length), cache in memory plus `lyrics-cache.json` (200 tracks, LRU; misses expire after
  7 days), `net.Backoff` after errors, lookups in a worker thread so the media feed never waits.
  Instrumental and plain-only lyrics: nothing is shown (decision, documented).
- Wire: new `lyrics` message `{line, next}` sent when the line changes (PROTOCOL.md says why this and
  not a timestamped window): the companion owns the timing, the board stores two strings, drops them
  when `media` names another track. Parser `hub_parse_lyrics`, `ui_set_lyrics`, `UI_PC_LYRICS`
  (shares `UI_EV_MEDIA`), fixtures `protocol/fixtures/lyrics/`, `mock_board.CHECKS["lyrics"]`.
- Music page: only for a track that has lyrics; the caption row gives way and the title drops to
  32 px so the current line (20 px, 2 lines, 1 with the volume row) and the next (18 px, dimmed)
  fit above the bar. Text changes only; no marquee. A track with no lyrics, or no capability, renders
  byte for byte as before (sha256 of the simulator render compared with main).
- Known: the Windows player gives the album; macOS does not yet (its AppleScript reads no album),
  so there the search fallback is used. Position is the player's whole seconds plus time since:
  lines can be up to ~0.5 s off. Unmeasured on hardware.

## Allow on the board, GitHub offers, offline state (2026-11-30, branch feat/allow-and-queue)

Not run on the board: host tests, simulator renders, companion tests and an ESP-IDF 6.1.1 build only.

- **One route gate** (ADR 0004): `hub_server.c`'s `ROUTES[]` table registers both listeners and
  `hub_route_gate()` (pure, `tests/test_hub.c`) decides who may call each route; route modules
  export handlers only. `/update*` got no Host check (the companion's Host is whatever it
  connects to). Phase 6 is the `PLAIN_*` values. `ota.c` is image writing and rollback;
  `ota_ask.c` is the question's HTTP side; a refused request no longer hides the progress sheet.
  The dialog's timing is `oc_dialog_*` in `ota_consent.c` (host-tested); `ui_setting_on()` is the
  cross-task read of a setting. Not run on the board.
- Firmware updates ask on the board first (`ota_consent.c`, tested in `tests/test_ota_consent.c`;
  dialog in `ui.c`; protocol in PROTOCOL.md "Allow on the board first"). Setting
  `SET_CONFIRM_UPDATES`, on by default. To check on the board: the question wakes a dark screen;
  a touch that wakes it must not Allow; 60 s of nothing counts as Deny; an update from an
  older companion (waits inside `POST /update`) still works; `bureau update` after this
  firmware needs a tap.
- No remote path changes the board's Wi-Fi: networks are joined only from its own screen
  (`net.c`). There is nothing to put behind the question there, so nothing was added.
- Companion: `[updates]` + `bureau check-update`; the offer runs as a session task
  (`updates.py`), the board's tap always decides, nothing is queued.
- Offline state. Read of `app.py` / `feeds.py`: every feed forgets what it last sent when a
  session begins (`FeedRunner.run`: `feed.last = None`), `config` is sent at the start of each
  session, and the Claude tracker, lights, media and cover all re-send in `begin()`. So all
  *state* the companion owns (stats, media, lights, Claude, transit, GitHub, countdowns, uptime,
  shortcuts) is already latest-wins and re-sent on reconnect, and a stream is never replayed.
  What is lost on a drop is only an `action_result` for a tap whose session ended: the board
  forgot the tap with its session, so replaying it would be wrong. No outbox was added: it would
  have had nothing to hold. Pinned by `test_state_is_sent_again_in_the_next_session`.

## Maintenance pass (2026-11-30)

Not run on the board: host tests, simulator renders and ESP-IDF 6.1.1 builds only.

**Fixed**
- Music: a seek the player refused ended as "not pending" with the asked-for position still
  on the bar, in full colour, as if confirmed; a paused track kept it (a playing one was
  corrected a second later). The same for the volume, and for a player that stops accepting
  seeks while one is on its way (the case noted on 2026-11-29). Every such ending now goes
  back to what the player last reported (`ui_model.c`). Model test first, then the Music
  page in the simulator (`BUREAU_SEEK=1 BUREAU_TAP=680,236 BUREAU_RESULT="media,seek:160,0,timed out"`
  on a paused track: the bar springs back).
- Companion: sign-in, pairing and `bureau update` went through the system's proxy when the
  computer had one (websockets 15+ and urllib both use it by default): the proxy was asked
  for a tunnel to the board, and an update posted the image and its `X-Bureau-Token` header
  to the proxy itself. All three now go straight to the board (`websockets >= 15` for the
  argument). Tests with a recording proxy set through the environment.
- Companion: 10 s for name lookup, connection and handshake together (was 5 s, and the
  first lookup of `bureau.local` alone took 5.6 s on the Windows PC, so every start lost its
  first try). Test with a lookup that slow, at a tenth of real time.

**The firmware's version follows the commit (TODO #2b)**
- `MAJOR.MINOR.BUILD`: `MAJOR.MINOR` by hand in `firmware/CMakeLists.txt` (0.2), `BUILD` the
  hours from 2026-01-01 UTC to the commit being built (`firmware/version.cmake`). A build of
  an older commit is a lower version, so the OTA check refuses it without anyone bumping a
  number. Shallow clones give the same number; CMake configures again when HEAD moves;
  `-DBUREAU_BUILD=N` sets it by hand (test images); no git checkout: build 0 and a warning.
- The firmware on the board (0.2.1) reads at most 5 digits per part, which the build number
  keeps to (until 2037); `test_version` checks that 0.2.1 takes these versions as newer.
- For the board: the next image installed reports `0.2.8005` or later. After that, an image
  built before this change (0.2.0, 0.2.1) is refused without `bureau update --force`.

**CI (#3)**: `ci.yml` moved to GitHub's own runners; the account's billing refused its jobs at
first, and the first complete runs came on 2026-12-01. How CI runs today is in AGENTS.md.

**Tooling**
- The cloud environment's setup script installed ESP-IDF 5.5, which cannot build this
  firmware (`idf: ">=6.1"`). It now installs 6.1.1 (`. idf-env`, then `idf.py build`).
  Saved 2026-11-30; proven by running it here, not yet by a fresh session.

Checks after the last edit: companion `pytest` 436 passed, 18 skipped (Linux);
`firmware/tests/build.sh` nine programs pass (model 429, security 376,708 checks);
`asan_sweep.sh` 120 renders, 0 failed; `idf.py build` with no warnings.

## Architecture pass (2026-11-29, merged as PR #18)

Seven refactors with no intended change in behaviour. Names are in `GLOSSARY.md`, the two
decisions in `docs/adr/`.

**On the board (2026-11-29, one unit, Wi-Fi at -55 to -66 dBm), checklist in #17:**
- Installed by Wi-Fi OTA from 0.2.1, then once more from itself (so the new firmware's own
  `/update` path took a correct token): each time written to the other slot, restarted in
  about a second, companion signed in 8 s after boot, "firmware confirmed" at 31 s.
- Sign-in rules over a raw WebSocket: `hello_required`, `bad_version`, `bad_token` for a
  wrong or missing token, no answer during the 1 s pause and an answer again after it,
  `pair_closed` with no code shown, a 3 KB frame and an image refused before sign-in, JSON
  nested 40 deep ignored, a cross-site WebSocket 403 and a same-origin one opened.
- `/update` with a wrong token or none: 401; from a web page: 403. The shopping page with
  another site's Host: 421.
- Two companions on one computer: the newcomer was welcomed, the one in place was told who
  replaced it, waited, and had the board back 7 s after the newcomer stopped.
- 11 minutes on one connection with the branch companion: no reconnect, `diag` every 60 s,
  no warning in the board's serial log. Internal RAM free 135.7 KiB (130.1 on 0.2.1 before
  the update), lowest since boot 67.4 KiB (64.3), web server stack left 5068 B (4880).
- Seen by the user on the screen: every page's data, the dock and Settings > Apps, Music's
  position and volume, a shortcut and a light tap, and the pages clearing while no companion
  was signed in and filling again afterwards.
- Unpair, then pair again (after the merge): with the computer unpaired the companion had no
  connection and its next `hello` was refused ("hello with bad token"); 4 s after "paired a
  computer" the running companion had picked up its new token and signed in.
- Still to do on the board: memory after some hours.

Seen during that run, not caused by the pass:
- The restart after a Wi-Fi OTA again reported `reset_reason` "wdt", not "software" (as on #5).
- A companion's first connection after it starts times out: the first lookup of
  `bureau.local` takes 5.6 s on this PC and `open_timeout` is 5 s, so the second try signs in.
  (Fixed 2026-11-30: 10 s.)
- Govee's cloud answers "devices not belong you" for four of the five lights (the API key's
  account holds only the desk light), so their scene lists are never fetched.

Firmware:
- **Message table** (`hub_messages.c`) and a model with no LVGL in it (`ui_model.c`): the nine
  `on_<type>` handlers and the hand-kept `forget_pc_data` list are gone. The messages share one
  parse buffer, which freed 2.5 KB of DIRAM.
- **Page registry**: a page's descriptor states its switch, capabilities and dock rank;
  `ui_nav.c` derives availability, "needs the computer", the dock order and Settings' names.
- **Hub session** (`hub_session.c`) behind a transport seam; `hub_server.c` is the
  `esp_http_server` adapter and `hub_proto.c` the parsers. `hub_server_token_ok()` and
  `hub_server_token_is_default()` are gone.

Companion:
- **Feeds** (`feeds.py`): one Feed per outbound message and one FeedRunner; `app.py` went from
  733 to 468 lines. Periods, send-every-time versus send-on-change and back-off are unchanged.
- **Cover** (`cover.py`) out of `Companion`; **light kinds** (`GoveeLan`, `GoveeBle`,
  `AppleHome`) behind one interface in `lights.py`, with the action grammar parsed once.
- One bug fixed on the way, with a test: a lights read that failed before anything had been
  sent made the lights loop spin without ever yielding to the event loop.

Both: **example messages** in `protocol/fixtures/` (45 files), read by the firmware's host
tests, the simulator and the mock board's checks; the mock board now checks all ten message
types.

Checks after the last edit: companion `pytest` 433 passed, 16 skipped;
`firmware/tests/build.sh` nine programs pass (new: model 403, session 286, fixtures 805
checks); 431 simulator renders byte-identical to the build before the pass (every view and
state, the light / agent / site / music options, scripted sequences); `asan_sweep.sh` 120
renders, 0 failed; `idf.py build` with no warnings.

Found by the new model test, not caused by the pass: if the player stops accepting seeks
while a seek is pending, the position shown stays at the asked-for value until the next
`media` message. (Fixed 2026-11-30, with the refused seek that had the same fault.)

## On the board (2026-11-27, ESP32-S3-Touch-LCD-7, one unit)

First sessions with the real board and a Windows companion. Verified on hardware:
- USB flashing (`idf.py -p COMx flash`, native USB port) and boot; the rollback
  confirmation ("firmware confirmed" about 30 s after Wi-Fi) runs.
- Companion sign-in, stats, media, lights and `diag` over Wi-Fi; one companion stayed
  connected through every check (90 s and longer) once the fixes below were in.
- **Weak Wi-Fi dropped the companion every 15-25 s.** At about -70 dBm a 248 KB album-art
  frame stalled httpd's single task past its 5 s receive timeout ("httpd_sock_err: error in
  recv : 11", then "ctrl socket queue full"): the companion dropped, `diag` never went out,
  new handshakes timed out, and a Wi-Fi OTA upload timed out (and did not install). Fixed by
  `recv_wait_timeout` / `send_wait_timeout` = 12 s, 200 px covers from the companion while
  the board reports less than -67 dBm (full size again at -62), and a "Weak Wi-Fi here"
  hint on Home's connect tile. The same spot measured -51 to -72 dBm over the evening.
- **Two companions** (autostart plus one by hand) used to replace each other every few
  seconds. The board now sends `error` `replaced` / `busy` (with the other computer's name)
  and the companion waits (`yield`); on the board, one was replaced once and the other kept
  the board until it stopped, then the first took it back within a second.
- Govee lights from a PC with Tailscale: Windows sent the multicast scan out the VPN
  adapter; the companion now scans from every RFC 1918 address.
- EXIO6 (LCD_VDD_EN) high makes the picture brighter; kept low by choice (docs/BOARD.md).

- Wi-Fi OTA (`bureau update`) installs with the 12 s timeouts, even at -76 dBm
  (`reset_reason` "software" afterwards).

Not yet on hardware: OTA rollback, touch accuracy, frame times, long runs. A Wi-Fi OTA that reports "timed out" did not install: check
`diag` (`reset_reason` "software" after an OTA, "usb" after a USB flash, and the uptime).

## Review pass (2026-11-28, branch review-2026-11-28)

Not run on the board yet; host tests, simulator renders and an ESP-IDF build only.

**Sleep**
- Settings > Screen & clock > "Turn off when idle": Never (default) / 10 min / 30 min / 1 hour
  without a touch. System's performance mode keeps the screen on. New number setting
  `SETN_IDLE_OFF_MIN` (append-only, 0 = never).
- Standby's delay is a choice now (1 / 2 / 5 / 10 min, default 2; `SETN_STANDBY_MIN`), greyed
  while Standby is off. Was fixed at 2 min.
- Nothing is drawn while the screen is dark: invalidation is switched off
  (`lv_display_enable_invalidation`), so LVGL's refresh timer stays parked; objects still
  update. On wake the whole screen is redrawn once before the backlight comes on (no flash of
  the old frame). The RGB panel itself keeps scanning: IDF's `disp_on_off` needs a DISP GPIO
  this board doesn't have.
- A new Claude Code permission request or question lights a dark screen for 60 s (the
  "Alerts" setting), except under do not disturb or during "Off at night" hours.

**Security (firmware)**
- Forgetting a paired computer signs it out at once: the session remembers which credential it
  signed in with, and `hub_server_revalidate()` sends `bad_token` and closes it (before, a live
  session kept working until it reconnected).
- A socket gets the short 5 s receive timeout until it signs in (`hello`, or the OTA token);
  only then the 12 s one. An unauthenticated peer could announce a 2 KB frame and stall httpd's
  single task for 12 s at a time.
- Shopping ids: after the 16-bit counter wraps, an id still in use is skipped.

**UI fixes**
- Home light chips: a second tap while the first is pending no longer sends another toggle (it
  undid the first). Pending is visible with Animations off too (`ui_pending`: dimmed, not
  breathing).
- Agenda says "In N days" instead of a weekday, and GitHub leaves out month names, before the
  clock is set (1970 dates). GitHub's streak shows "—" when no contribution weeks came.
- A site row hidden after the list got shorter stops pulsing.
- Dialogs free their context when deleted in any way and are closed by a theme rebuild.
- Cleanup: French leftovers (dead ternaries, `name_en` → `name`), `send_error` folded into
  `send_error_by`.

Known, left as is: `net_ip()` returns a buffer the event task rewrites (a torn read can only
give one 421 or a garbled IP label); `pair_forget` writes NVS while holding the pairing lock;
the shopping rate limit is global, not per peer; anyone on the LAN can burn a shown pairing code
with 5 wrong guesses (then a 60 s lock).

## Security review and board check (2026-11-28, same branch)

Full report: `docs/SECURITY_REVIEW_2026-11-28.md`. Plan and issues: `TODO.md`, GitHub #1–#15.

**On the board** (USB flash, NVS kept): boots, "firmware confirmed" after 31 s, the companion
(new code) signs in, finds the 5 Govee lights, sends covers; `diag` steady over two minutes
(internal free 139 KB, lowest 81 KB, largest block 46 KB; PSRAM 5.47 MB; 237 LVGL objects;
httpd stack left 4,556 B; -63 dBm). Probed from the PC: foreign `Host` → 421, cross-site
shopping POST → 403, `/update` from a page → 403, without a token → 401.
Then the WebSocket fix went in by Wi-Fi OTA (`bureau update`, 1,773 KB, `reset_reason`
"software"): a cross-site WebSocket now gets 403, a same-origin or Origin-less one opens, a plain
GET on `/ws` gets 400; no panic on serial over the next 5 minutes. Before that, about 3 minutes
after the OTA, the board reset with reason "poweron" (a power cycle; a panic or watchdog reports
its own reason); in the minutes before it, HTTP probes timed out at times and no `diag` arrived.
Cause unknown (supply, USB/hub, or someone at the board); serial wasn't open. Watch for it in
the overnight run (#4).

Checks after the last edit: companion `pytest` 280 passed, 16 skipped; `firmware/tests/build.sh`
2,376,679 hub + 376,687 security + 66 shopping + 139,629 layout + 16 settings checks; simulator
builds (`-Wall -Wextra`); ESP-IDF build 0 warnings.

**Firmware**
- The WebSocket's Origin/Host check never ran: ESP-IDF doesn't call a WebSocket URI handler for
  the handshake, so a cross-site page could open `/ws` (reproduced on the board). The check is
  now the `/ws` pre-handshake callback (`CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT=y`, `#error`
  without it); a plain GET on `/ws` gets 400. Verified on the board.
- A pairing that pushes an older computer off the list signs that computer out (as Unpair does).
- Weather JSON gets the same depth bound as companion messages.

**Companion**
- A shortcut runs at most once a second, and at most 5 launches in 10 s overall (`too soon`).
- After the board refuses the token, `bureau run` reads the keychain again, so pairing again
  takes effect without a restart.
- Text from the network (mDNS names, board errors, `diag`, OTA replies) is printed / logged as
  printable characters only (`protocol.printable`); mDNS names ≤ 255 bytes, ≤ 64 records a packet.
- ICS unfolding is linear (a 1.2 MB folded feed: 8.2 s → 0.8 s).
- `git_bash()` (status line `--then` on Windows) ignores the current directory and relative PATH.
- Covers only through JPEG/PNG/WebP/GIF/BMP/TIFF, at most 16 MB.
- The Claude Code page is now **Agents** (page, Settings > Apps, "Agent chime", Home tile caption):
  sessions carry an optional `agent` (`Claude`, `omp`; ≤ 15 bytes, PROTOCOL.md) shown on
  each row and on Home's tile; usage is labelled CLAUDE PLAN. The message, capability and
  `[claude]` config keep their name (older boards and companions keep working). Installed on the
  board by Wi-Fi OTA and confirmed running (otadata: ota_0 VALID, its app description matches the
  build). That OTA restart reported `reset_reason` "wdt", not "software" (noted on #5).
- Claude plan usage also from omp (`omp usage --json`, every 2 min in its own thread; only the
  Anthropic 5-hour / 7-day percentages and reset times, never the account fields; `[claude]
  omp_usage = false` turns it off). The newest of omp's and Claude Code's readings wins.
  `bureau doctor` shows it. On the board the usage card is laid out like Claude's own usage
  screen: "Current session", then WEEKLY LIMITS "All models" and the plan's per-model weekly
  limit (new optional `usage.seven_day_model` with a `label`, e.g. "Fable"; only omp reports it),
  each with "N% left", "Resets in 2 h 9 min" / "Resets Thu 01:40", "N% used" and a bar; colours
  like System's gauges (teal / purple / blue, amber / red and a warm background at 80 / 95 %).
- Sessions survive a companion restart (`claude-state.json` next to config.toml, written when
  the payload changes); a session waiting for you stays 8 h without an event (Claude Code sends
  none while idle); omp sessions go to "Waiting for you" when a turn ends and their extension
  repeats the last state every 5 min. The per-model limit is kept apart from the plan windows,
  so a newer Claude Code status line doesn't drop omp's "Fable". Seen live: a Claude Code CLI
  session in another project reported through the hooks and survived a companion restart.
  `claude-state.json` sits next to the loaded config.toml (not always %APPDATA%), and bad
  entries in it are dropped on load. Home's "Your turn" tile and status line point at a session
  only in its first 15 min of waiting (the Agents page keeps listing it): an idle window no
  longer occupies Home all day.
- Desk light alerts (`[claude] flash_lights`): orange for 5 s when a session starts needing you
  (`flash_on`: permission / question / turn ended; at most one per 20 s), red for 5 s when the
  current session reaches `usage_alert_pct` (90; once per 5-hour window, remembered across
  restarts); then each light's own colour or white temperature back (and off if it was off),
  sent twice. Govee status now keeps `color` / `kelvin`. On the real desk light: orange and red,
  then back to (255, 84, 245) by a fresh status reading; end to end from a hook event, the
  companion logged the alert.
- omp agent sessions on the Agents page (`bureau omp-setup --write`: an omp extension that
  feeds `bureau claude-hook` on turn start, `ask`, answer, turn end, session start/end; main
  agent only). Checked by driving the generated extension under Bun with a stand-in omp API:
  it wrote UserPromptSubmit, PermissionRequest(AskUserQuestion), PostToolUse, Stop, and nothing
  for other tools or subagents. A live `omp -p` run wrote SessionStart, UserPromptSubmit and
  Stop (print mode sent no SessionEnd; a done row leaves after 10 min). `ask` not yet seen live.

**UI and tooling**
- The simulator had lost the Shopping page and its Home tile (its sdkconfig stub lacked
  `CONFIG_BUREAU_SHOPPING`, so CI's previews skipped them); back.
- Settings > Standby: the clock face is no longer greyed while "Standby when idle" is off (holding
  the clock still opens Standby); "Opens after" is indented under the switch it depends on; the
  note says how to open Standby.
- `.gitattributes` keeps `*.sh` LF (a Windows checkout broke `tests/build.sh` and `sim/build.sh`
  under WSL).

Not done on purpose, hardware-gated: panel pixel clock while dark (#8), a `screen` message so
the companion holds covers while dark (#7), Wi-Fi power save while dark (#9).

## Completed

Older work, kept as history. Companion items here describe the Python companion (`companion/`,
removed 2026-12-05, ADR 0005); their Rust equivalents are in the M4 inventory above.

**Security and reliability (firmware)**
- JSON nesting depth bounded before parsing (an unauthenticated client could overflow
  the server task's stack and reboot the board).
- Default/empty token disables sign-in and OTA (now enforced: before, `change-me` still
  signed in). Constant-time token compare, 1 s pause after a wrong token or pairing code, for the
  sender's address only (8 tracked; everybody waits when more guess at once).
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
  `firmware-signed` CI job when a `BUREAU_SIGNING_KEY` secret exists). Developer builds of
  the defaults stay unsigned; release images ("Draft release" workflow) are the signed profile,
  signed with that secret, and the workflow fails without it. See docs/SECURITY.md.
- On-screen Wi-Fi: up to 5 saved networks (`wifi_store.c`, NVS, never logged), tried in
  range by last success then RSSI, menuconfig network last; set-up screen (scan, keyboard,
  connecting/failure states) from Settings > Wi-Fi and by itself after 30 s without a network.
- The Python companion's autostart, tray icon, one-companion lock, ask-first self-update and
  PyInstaller/Inno Setup installer: replaced by the Rust tray app (`Bureau.exe`, "Start at
  login"), `bureau-runtime`'s lock, `bureau self-update` and the NSIS installer.
- OTA: Bureau project-name check, streamed erase, stall abort, image confirmed only after
  30 s with Wi-Fi, the server and LVGL's timers running (rollback enabled). Refuses an image with a lower version than
  the running firmware (400) unless `bureau update --force`. Since 2026-11-30 the version's
  build number follows the commit (`version.cmake`), so an older commit is older. Run on the board 2026-11-29 (unsigned build, hand-numbered versions):
  a 0.2.0 image was refused without `--force` and accepted with it, and the board ended on 0.2.1.
  The signed profile has not been run on hardware.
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
- Govee lights by device id (2026-11-27, host tests only, not tried with real lights):
  `bureau govee-scan --add` names the lights it finds and appends them to config.toml
  with `device = "..."`; the companion scans (every 15 s while a light is missing or
  silent, else every 5 min) and follows the address each scan answer comes from (the
  address inside the answer is ignored). `ip = "..."` entries work as before. The
  one-off scan still binds UDP 4002, which the running companion also holds, so it
  says to stop the companion if nothing answers.
- Lights `link` (optional, protocol-compatible): a Govee light with no fresh report is
  sent as `"link": "searching"` (first 10 s after start) or `"unreachable"`, instead of
  looking like an Apple light ("Unverifiable"). The board shows "Searching…" /
  "Not responding" (FR "Recherche…" / "Ne répond pas") in the stale colour, and a request
  to such a light ends as "No response", never "Sent". A tap no longer gives a silent
  Govee light a fresh made-up state. Simulator: `BUREAU_LIGHTS=link`. Host tests, mock
  board check (`check_lights`), simulator renders (EN/FR, three themes, tap, re-send) and
  an ASan sweep with it on (208 renders) pass; no `idf.py build` in this container.
- Lights page for those states (board only): a light being looked for or not responding
  has no controls; the bar/button gives way to what to check ("Check it's plugged in and
  LAN Control is on in the Govee app"), a light that isn't responding gets a warning dot
  on its bulb (and on its Home chip), and a tap there shows a toast instead of sending.
  The header counts only lights that can report ("1 of 2 on · 1 not responding"). The
  empty page names `bureau govee-scan --add`. `ui_empty` hints now wrap at 560 px
  (0 px change on 30 renders of the other pages' empty/offline screens). Simulator:
  `BUREAU_LIGHTS=link|link3|none`; ASan sweeps with each (3 × 208 renders) clean.
- Lights On / Off (optional `can_on_off`, actions `<id>:on` / `<id>:off`): a light whose
  state can't be known (Apple switch) shows Off / On buttons instead of "Switch"; the card
  body does nothing then, and its Home chip opens the Lights page rather than guessing.
  "All off" sends `off` where it can, reaching switches with an unknown state. The
  companion no longer reports an Apple light's last-sent command as its state (it was
  shown as "On" after a tap as if confirmed). Older companions (no flag) keep "Switch";
  older boards keep sending `toggle`. Simulator: `BUREAU_LIGHTS=onoff3` for tall cards;
  ASan sweeps (default, onoff3, link) clean.
- Govee colour, white and scenes (2026-11-28; flashed to the board, on-screen look and real-light behaviour not checked yet).
  Protocol (all optional): per light `can_color`, `color` (`#RRGGBB`), `kelvin`
  (2000–9000) and `scenes` (≤ 8, `{id, name}`); actions `<id>:rgb:RRGGBB`, `<id>:ct:<K>`,
  `<id>:scene:<sid>`. Colours and whites go over the LAN (`colorwc`, after `turn` when the
  light is off) and are confirmed by its status. Scenes only exist in Govee's cloud:
  `govee_cloud.py` (developer API, `Govee-API-Key`; key in the keychain via
  `bureau set-govee-key`, in `secrets()`, read only when a Govee light is configured) lists
  DIY then Govee scenes every 6 h (retry after 10 min) for lights set up by device id, with
  the model from the scan or `sku`. The `scenes = [...]` setting picks which. Scene ids are
  derived from the scene (`s` + 6 hex of a hash), so a tap on a list from before a refresh
  can never start a different scene ("unknown id"). Firmware: `hub_parse_lights` reads the
  new fields (scene ids 1–7 of `[A-Za-z0-9_-]`, else dropped); `on_lights` keeps its array
  static (it grew to ~2 KB with scenes, too much for the web server task's stack);
  `g_ui.lights` grows by about as much: ~3.3 KB of DIRAM in all (`g_ui` is now 6812 B in
  the map file). Host tests (parser, companion,
  mock board `check_lights`) pass. Board: a reachable light with `can_color` or scenes gets
  a 56 px colour button beside its brightness bar / power button (its current colour, a
  white tint, or a sparkle when unknown); it opens a sheet (`ui_sheet` in ui_comp) with 8
  colours, Warm/Neutral/Cool and up to 8 scene pills, built on open and closed on pick,
  offline, unreachable or a changed list. Colour/white requests are pending until `color`
  (±8 per channel) / `kelvin` (±100) agree, else "No response"; a scene says "Sent", and a
  refusal arriving within those 2.5 s reads "Failed · reason". A lit light's bulb takes its
  real colour. Simulator: `BUREAU_LIGHTS=color|color6|color8|colorlink`, `BUREAU_SEQ`
  tokens `colors:N`, `shows:RRGGBB`, `white:K`; renders checked in all three themes
  (sheet, 8 scenes of 23 bytes, colours only, unknown colour, unreachable, offline, empty).
  `asan_sweep.sh` now covers these (120 renders, 0 failed). `idf.py build` OK. On the board 2026-11-28: Wi-Fi OTA failed at -65 dBm (connection reset,
  not installed); USB flash (COM8, NVS kept) boots, `reset_reason` "usb", companion
  reconnects. Of the 5 configured Govee lights only `desk` (H6046) is in the account behind
  the API key, so only it gets scenes; the others get colours only.
- Govee lights over Bluetooth (2026-11-28). Protocol: optional per-light `via: "bluetooth"`, so
  a Bluetooth light that isn't answering says "Check it's on, near the computer, and not in
  use by the Govee app" / "Looking for it over Bluetooth" instead of the LAN Control hint
  (sim `BUREAU_BLE=1`, `BUREAU_LIGHTS=color6link`; parser test; ASan sweep with it 120/0).
  Companion:
  `kind = "govee-ble"` with `address` and `sku`, `bureau govee-scan --ble [--add]` (skips
  lights already set up over the LAN: their device id is two bytes plus the Bluetooth
  address), optional `bluetooth` extra (bleak). `govee_ble.py`: 20-byte XOR-checksummed
  frames, three colour dialects (0x02 classic, 0x15 RGBIC, 0x0D RGBWW) picked by model,
  0-255 or 0-100 brightness, built-in scene codes for classic/RGBWW models. One asyncio loop
  in a thread, one light at a time, connection closed after 15 s idle; status read every
  30 s (stale after 100 s → `link: unreachable`), and a light that doesn't answer is read
  less often (30 s doubling to 2 min) so it can't keep the radio busy. One poll thread
  however often the board reconnects; a status read that left before a tap never
  overwrites the tap's acknowledged state; only answers to the frames sent are counted.
  More than 6 lights in config.toml: the extra ones are logged as left out. A tap is confirmed by the light's own ack
  of every frame; an RGBIC light reads back only "colour or white" (`15 01 00 00`), so the
  one it last acknowledged is kept while it stays in that mode. On a real H6102 (fw 3.02.02,
  through `Lights` + `BleLink`): connect + status read 5 s, colour / white / brightness taps
  0.1 s each once connected, all acknowledged; 0x02 and 0x0D colours are acked but ignored
  there, a brightness byte of 200 is kept (0-255). An H6181 at -82 dBm didn't connect (out
  of range). Host tests with a fake radio and the H6102's captured replies.

**UI review pass (2026-11-27, board only, simulator-verified)**
- Shopping: the basket card ends with a QR code for `http://<hostname>.local` ("Scan to
  add items") and the empty list shows it large (`ui_qr` in ui_comp: black on a white tile
  with a quiet zone; NULL without `CONFIG_LV_USE_QRCODE`, now on in sdkconfig.defaults,
  ~12 KB of code). Every drawn code was checked module by module against LVGL's encoder
  (v2, 4–5 px modules, 3–4 module quiet zone). Basket items use `text2`, not `text3`.
- System: with no stats since boot, "Computer offline" / "Waiting for stats" instead of
  empty gauges.
- Wording: French decimals with a comma (`ui_decimal`), thousands grouped (`ui_thousands`:
  GitHub total, disk), "Arrive" instead of "Maint.", "1 en panne", "computer" instead of
  "PC", Home status line "Offline" / "Not connected", the offline Home card labels the
  phone address, About says "Firmware updates: Signature (not) checked", no "1 day" next
  to "Tomorrow". `ui_empty` hints wrap (see above).
- Simulator: `sim/build.sh` rebuilds LVGL when `lv_conf.h` changes.

**Delight pass (2026-11-27, board only, all behind the Animations setting)**
- Shopping: a tick shows in place (filled ring, struck-through text) for 320 ms before the
  row moves to the basket; ticking the last item by a tap throws confetti (`ui_confetti`:
  28 pieces on the top layer, position + bg opacity only, self-deleting after ~1.5 s).
- Lights: a light switched on while you watch warms up: its halo rings fade in (inner,
  then outer). Opening the page or reusing a card for another light doesn't replay it.
- Home greeting with a little personality (`ui_greeting`): "Still up?" before 5:00,
  "New week, let's go" Monday morning, "Happy Friday" Friday afternoon, "Happy weekend"
  weekend daytime (and French); otherwise the time of day as before.
- Focus sessions (`ui_focus_*` in ui.c): tap the Home clock, pick 15 / 25 / 50 min
  (`ui_choice`, a new choice dialog in ui_comp). Do not disturb is forced on while one runs
  (`dnd_compute`); the clock greeting, the Home status line and Standby count down
  (`ui_focus_text`, a short form where room is tight); at the end a toast, confetti and
  the "done" chime. Tapping the clock or the moon offers to stop. Not persisted (lv_tick).
  Simulator step `focus:N`. ASan sequences (language / theme switches with the picker
  open, a session ending in Standby) clean.
- Shopping items typed on the board: an Add button (header, and on the empty list) opens
  a keyboard screen in ui_setup.c (`ui_setup_shop_open`) with an accents layer; it starts
  on a capital, stays open for the next item and toasts each one. Checked in the
  simulator (typing, adding, list updated); the ASan pass for it was not run yet.
- Simulator: `BUREAU_DAYS=N` (another date) and sequence steps `lit`, `ms:N`, `tapq:x:y`.
  Checked: renders mid-motion and with Animations off, EN/FR, three themes; ASan sweep
  and sequences that rebuild the UI mid-confetti are clean.

**Claude Code integration**
- Hooks + status line → `bureau claude-hook` / `claude-statusline` → private spool folder
  → companion tracker → `claude` message. Only session id prefix, project folder name,
  tool name and rate-limit numbers leave Claude Code; never prompts, tool input or replies.
- Board: Claude page (usage rings, up to 4 sessions), attention dot, Home status line and
  tile while a session needs approval, has a question or is waiting, one toast per new
  permission request or question (Settings > Apps > Claude Code > Alerts), a line on Standby. Plan usage shows "—" unless Claude Code reports it (Pro/Max only).

**Board: Waveshare ESP32-S3-Touch-LCD-7, 800×480** (written from the schematic, not yet tested)
- The only supported board; the 4.3B and 4.3C targets were removed (2026-11-27). Plain
  `idf.py build` builds it; there is no board choice in Kconfig and no overlay.
  Sources: schematic V1.2 and Waveshare's examples (docs/BOARD.md).
- `board.c` (bus, panel, GT911, SD probe) + `board_7.c` (CH422G expander, backlight, caps).
- 16 MB flash (ESP32-S3N16R8 detected on the board; schematic V1.2 shows N8R8, docs/BOARD.md
  covers 8 MB units): two 7 MB OTA slots in `partitions.csv`.
- ESP-IDF 6.1: cJSON comes from `espressif/cjson`; the RGB panel config uses
  `in/out_color_format` instead of `bits_per_pixel`. 0 warnings.
- First flash on the board (2026-11-27): boots, GT911 at 0x5d, Wi-Fi up. The demo firmware had
  USB_SEL high (USB port dead); after one flash over UART1 the USB port enumerates.
- No RTC: the PCF85063A driver and its host tests were removed; `board_rtc_get/set()` return
  false and the UI hides the clock chip via `BOARD_CAP_RTC`. Audio, backlight level and battery
  drivers (4.3C only) were removed too; their UI stays behind caps (simulator: `BUREAU_CAPS=all`).
- EXIO5 (USB_SEL: USB port vs CAN) and EXIO6 (LCD_VDD_EN: panel bias regulator) are kept low, as
  Waveshare's examples do. EXIO6 high was tried: brighter picture, but the lower brightness was
  preferred (docs/BOARD.md).
- Wi-Fi: one drop seen on the board (beacon timeout, reason 200, at -68 dBm), reconnected in
  ~6 s; the companion followed. Opening the USB serial port resets the board, which also drops
  the companion. Cause of the beacon loss not yet known (signal/placement or panel regulator noise).

**English only; instant page switches (2026-11-27)**
- French removed: `TR()`, `g_ui.fr`, `ui_set_lang_fr`, `ui_decimal`, the translated reason map and
  every French string; the companion no longer has `[display] lang` or sends `lang` (the board
  ignores it from older companions). The phone shopping page is English only. Entries below that
  mention FR / language switches are history.
- Page changes no longer slide: a full-page translate redraws 800x480 in software every frame and
  looked choppy on the board. Sheet and small animations are unchanged.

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
- No battery sense on this board: `board_power_get()` (`board_7.c`) reports none, so Home's
  battery indicator is never shown here; it stays behind `BOARD_CAP_BATTERY_LEVEL` (simulator:
  `BUREAU_BATTERY=57,charging`). The backlight is on/off only (docs/HARDWARE.md).

**Do not disturb and morning summary (firmware, board-side, no protocol change)**
- Do not disturb: Settings > Screen & clock > Do not disturb (Off / On / At night, reusing
  `CONFIG_BUREAU_NIGHT_*`; two new append-only setting bits `SET_DND`, `SET_DND_NIGHT`,
  `SET_COUNT` 26 ≤ 32), plus a 48 px moon button right of Home's dock (lit in the accent
  while on). Under the night schedule the moon overrides only until the night starts or ends
  (not saved); otherwise it switches Off ↔ On (saved). While active: no Claude-permission or
  media-failure toasts (toasts that answer a tap stay), attention dots grey (`TK.text3`),
  Home's status line reads "Do not disturb" with a moon, the Claude tile's dot stops pulsing,
  Standby hides its approval line and shows a small moon. The Claude page, tile and dots
  still show everything.
- Morning summary on Standby (`SET_MORNING`, default on, 6:00–10:00, never during the night
  hours): greeting + date on top; cards for weather (now, high/low), today's / tomorrow's
  events (up to 3, "TODAY" / "TOMORROW" headings), the next bus (route, minutes, grey with
  "N min old" after 150 s without a transit message), shopping ("7 to buy" and the first
  items). Cards with nothing to say leave and the others close up; with none, the usual row
  returns. Analog face: the same as rows beside the dial. Built when Standby opens, deleted
  when it closes, refilled once a minute with the clock (data in between waits).
  Standby: 35 → 79 objects (digital, morning), 52 → 89 (analog).
- Simulator: `BUREAU_DND=1|night`, `BUREAU_CLOCK=7:30` for the summary, `BUREAU_AGE=200`
  (stale bus), `BUREAU_AGENDA=long`; shots `firmware/sim/shots/dnd-*`,
  `ambient-morning-*`. Note: Standby renders at the usual `BUREAU_CLOCK=9:41` now show the
  morning summary; add `BUREAU_OFF=25` (or use 10:41) for the classic Standby.

**Weather page (2026-11-28, board-side, no protocol change)**
- `ui_weather.c`: now (icon, temperature, conditions, today's high/low), details (feels like,
  humidity, wind with direction, today's chance and amount of rain, UV index with level,
  the next sunrise or sunset), then one forecast card switched from the header (Hourly /
  7 days, kept over theme rebuilds). Hourly: 44 px icons, the temperature as a line chart
  (a dot and value per entry), the chance of rain as bars on tracks. 7 days: icons with the
  chance of rain from 10 %, each day's low to high as a bar on the week's scale (high above,
  low under). The header says when the reading was taken.
  Opens from Home's weather tile (now a door) and "All apps"; in the dock after the
  computer's apps, so it fills a slot while the computer is away. `SET_TAB_WEATHER` (bit 30,
  default on) under Settings > Apps. Fahrenheit also switches wind to mph and rain to inches.
- `weather.c` asks Open-Meteo for the details, `forecast_hours=24` and `forecast_days=7`
  (about 2.5 KB; buffer 4 → 8 KB in PSRAM). Parsing moved to a pure `weather_parse()`,
  host-tested in `tests/test_weather.c` (missing fields unknown, clamping, gaps, depth bound,
  length-bounded input).
- Page: 243 objects (both forecast views are built; the weather icons are most of it),
  built when first opened. Simulator: tab `weather`, `BUREAU_WXDATA=none|current|extreme`;
  `BUREAU_TAP=726,32` picks 7 days.
- The first version (two strips) ran on the board 2026-11-28; the charts haven't yet.

## LVGL object counts (simulator, 2026-11-25)

Everything connected (sizes: "Baseline" at the top):
237 on screen at boot (Home 151 incl. the moon button + dock/sheet; was 1,085 with every page built), 1,087 with
every page opened. Per page: System 62 (112 in Performance mode), Music 50, Shortcuts 74,
Lights 97, Shopping 68 (192 with 40 items), Transit 123, Agenda 116, GitHub 74, Claude 88,
Settings 101, Standby 24–47, 79–89 with the morning summary (top layer, only while shown). Offline boot: 227.

Not measured (needs hardware): frame time of page/sheet transitions, touch latency,
heap/PSRAM at runtime over hours, boot and reconnect time (see "Board tests owed").

## Known issues and technical debt

- Port 80 is plaintext for the phone's shopping page only (WSS plan phase 6, merged into dev
  2026-12-12): `/ws`, `/update*`, `/debug/*` there get `403`; a companion paired before TLS must
  pair again. The shopping page over HTTPS is issue #15's later phase. The plan's "Encrypted connections only" switch and `426` were not built:
  the refusal is unconditional.
- Pairing trusts on first use: an active attacker during the two-minute window is caught only by
  the person comparing fingerprints (a PAKE would close it; WSS plan, "Later"; #15).
- Govee LAN is unauthenticated: a LAN host that silences a light can claim its address.
- Developer builds are unsigned; release images are signed once the `BUREAU_SIGNING_KEY` secret
  exists. The signed-update profile ran on a board on 2026-12-24 (docs/SECURITY.md, "Verified so far").
- Physical access: NVS (Wi-Fi passwords, tokens) is not encrypted; no Secure Boot.
- A hidden network whose name has accented letters can't be typed (the Wi-Fi keyboard has none).
- Wi-Fi auto-connect, pairing over a real socket and the set-up screens on the panel are
  verified in host tests / simulator only.
- Calendar URLs stored in plain text in `config.toml` (mode 600, warning if readable).
- The night hours themselves are still set in menuconfig only. The morning agenda card shows at most 3 events and drops the third when it has
  to fit a "TOMORROW" heading (digital face).
- The lazy first-open of a page is unmeasured on hardware (first-open build time on the
  ESP32-S3 is a few LVGL object creations, not profiled).

## Architectural decisions

- Hybrid of three concepts (sources in git history, `firmware/sim/concepts/` before 2026-12-15): Concept B's bento + dock,
  Concept A's typographic restraint as the default theme, Concept C's load-reactive gauges.
- Themes swap tokens and rebuild pages from the shared model (`g_ui`); pages never hold
  colours or strings across a rebuild.
- Artwork colour extraction happens on the companion, not the ESP32.
