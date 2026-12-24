# Bureau

A desk display (the board) that a program on the user's computer (the companion) keeps
supplied with what to show. These are the words the code, the protocol and the issues use.

## Language

### The two halves

**Board**:
The desk display itself: the screen, its firmware and what it keeps for itself (shopping list, weather, settings, clock).
_Avoid_: device, hub, display

**Companion**:
The program on the user's computer that sends the board what only the computer knows.
_Avoid_: client, agent, daemon, PC app

**Computer**:
The machine the companion runs on, as the board sees it: present or away.
_Avoid_: PC, host

**Capability**:
A kind of data the companion announces it can send; the board shows a page or widget only for capabilities it was told about.
_Avoid_: feature flag, permission

### Messages

**Message**:
One unit of the protocol with a type and data, sent in either direction.
_Avoid_: packet, event, frame (a frame is how a message travels)

**Example message**:
A message written down as the companion would send it (`protocol/fixtures/<type>/`), or as the board would (`protocol/fixtures/board/<type>/`), kept where both halves test against it.
_Avoid_: fixture, sample, golden file

**Message table**:
The board's list of the message types the companion may send once signed in, one row per type.
_Avoid_: dispatcher, handler map, router

**Action**:
A message from the board naming something the user tapped, which the companion looks up in its own configuration.
_Avoid_: command, request

**Tap**:
An action on a light: which light, and what to do with it.
_Avoid_: light command, light action

### Signing in

**Hub session**:
The board's rules for which companion is signed in and what each message from a socket does.
_Avoid_: connection, server, hub

**Pairing**:
Giving a computer a token of its own by typing the code the board shows.
_Avoid_: registration, enrolment, linking

**Pairing book**:
The board's rules for which computers may sign in: the code on the screen, the list of paired computers, who was forgotten (denied at once, even when the flash refuses the save), who is replaced or pushed off, and the number that moves when any of it changes. Its one seam is a save callback. Pure, in `pair_book.c`; `pair.c` adds the lock, the random numbers, the clock and NVS.
_Avoid_: credential store, pairing list, token table

**Board identity**:
The board's own TLS key and self-signed certificate, made on its first start; "New identity" replaces it, and every computer then pairs again.
_Avoid_: board key, server certificate, CA

**Fingerprint**:
The first 8 bytes of the SHA-256 of the board's certificate, as four groups of hex digits; the person compares the one on the board with the one `bureau pair` prints.
_Avoid_: thumbprint, hash, checksum

**Pause**:
The second during which a peer that sent a wrong token or code is refused, whatever it sends.
_Avoid_: lockout, rate limit, ban

**Takeover**:
A newly signed-in companion replacing the one in place, which is told so.
_Avoid_: preemption, kick

**Release**:
A published GitHub release of the project's repository with the one file wanted from it (the board's `bureau.bin`, or the companion's installer), read by `bureau-core/src/releases.rs` for both updates. Firmware and companion releases share the repository, so each update takes the newest release that carries its own file, not GitHub's single "latest".
_Avoid_: update, version

### On the board

**Model**:
Everything the board was told and currently believes, which the pages draw from.
_Avoid_: state, store, cache

**Page**:
One full-screen view of the board's UI, opened from Home, the dock or "All apps".
_Avoid_: tab, screen, app

**Page registry**:
The board's list of pages, where each page states when it is shown and where it appears.
_Avoid_: tab list, router, navigation table

**Pending**:
Asked for on the board and not yet confirmed by the companion; shown as such, never as done. The Music page's seek, volume, shuffle and repeat share one small rule (`ui_pending.c`): what was asked stays shown until the player reports a value near it, stops offering the control, or the wait is over; a refusal names the ask it answers by the value in its id, so an older ask refused late leaves a newer one alone.
_Avoid_: optimistic, loading

**Trial**:
Firmware that is running but not kept yet: a new image the board booted and has not marked valid, so a restart before it does goes back to the old one (rollback). `welcome` and the `busy` refusal say so in `trial`, with the version in `firmware`, so the companion knows an update is still on probation. Ends when the image is marked valid (`ota_firmware_on_trial()`).
_Avoid_: pending update, unconfirmed build, beta

**Tap ledger**:
The model's record of the taps on lights the companion has not answered yet: settled when a `lights` message shows what was asked, refused by an `action_result`, timed out on its own. Entries are keyed by the light's id, not by its place in the list, so a list that changes under a finger (a light hidden, one added) moves the tap with its light; a card or chip acts on the id it showed when the finger went down (`ui_taps_hold`, by `ui_held.c` like every other list). Home and the Lights page only draw it. It sits beside the action ledger, which holds every other action.
_Avoid_: request queue, pending flags

**Computer view**:
How the computer reads on the board, worked out from the `stats` message in the model and the time since it came: each meter's rounded percentage, tone (calm, warm from 80 %, hot from 92 %; the disk warms at 85 and 95), sub-line and mood, the disk apart from the others, the pill ("Last seen 9 min ago") and whether the numbers are live, stale or not there yet. Home's ring tile, the System page and Performance only paint it, so the same load reads the same everywhere. Pure, in `ui_computer_view.c`.
_Avoid_: stats logic, load model

**Weather view**:
What the forecast says about today, worked out from the forecast, the board's clock and the units: today's entry (found by date, so after midnight it is the new day, and "—" when the forecast has none, never yesterday's), the hour that is "Now" (the latest entry not after the current hour), the next sun event, and every text (units, unknown conditions as "—"). Home's tile, Standby, the Weather page and "All apps" only paint it. Without a clock the first entry is today. Pure, in `ui_weather_view.c`.
_Avoid_: forecast logic, weather model

**Wi-Fi view**:
How the board's own connection reads, worked out from what the radio says (connected, the network's name, the signal, the address): the name as one line, the bars (1-4), the words ("Fair signal"), whether it is weak (below -77 dBm: one bar, and only then Home's connect tile warns), Settings' line, the address or "—" (never "" or 0.0.0.0) and the hardware test's line. A signal of 0 is unknown: no "0 dBm", no bars. Home, Settings (Wi-Fi and About), the set-up screen's bars and the hardware test only paint it. Pure, in `ui_wifi_view.c`.
_Avoid_: signal logic, RSSI thresholds

**Summary**:
What an app says about itself in more than one place (Home's tile, "All apps", the status line, a page header): how many lights are on (only of those that can say; never "0 on" when none can), how many websites are down, whether Home has an agents tile. Answered once, in `ui_summary.c`, so the numbers cannot disagree. Every other "All apps" line comes from its app's own view (`ui_github_line`, `ui_transit_line`, `ui_cv_line`, `ui_weather_line`, `ui_internet_offline`, `ui_claude_line`, which says what Home's agents tile says), and the shopping list's open items are `shopping_left()`, worded "to buy" everywhere; `ui_app_line` only picks the line.
_Avoid_: counter, badge logic

**Top layer**:
The order of everything drawn over the pages (Standby, dialogs, set-up, "Needs you", the update progress, the "Allow?" question, toasts, the wake-up catcher), kept in one rule table (`ui_layers.c`: which may open over which, which closes which) and one registry that keeps their LVGL roots in that order (`ui_overlays.c`). A layer opens, is offered or refused, and stacks by the table, not by who opened last.
_Avoid_: z-order, popup stack, overlay manager

**Light view**:
How a light reads on the board, worked out from the light in the model and its tap ledger entry: the line under its name and its tone, which control it gets (a brightness bar, a power button, On and Off, or a hint when it is away), whether it offers colours and scenes, and what a tap on it asks (a group is never toggled). The Lights page's cards, Home's light chips and the Edit sheet only paint it. Pure, in `ui_light_view.c`.
_Avoid_: light state, light model, card logic

**Claude view**:
How the Agents page reads, worked out from the `claude` message in the model, the ages the page advanced and the time now: each meter's texts, value and tone and the forecast under it, the token chart's bars and day letters, each session row's chip, detail line and Show button, the header's count, the empty state's hint and a Show's toast; also Home's agents tile (the row's detail line without the agent, which is its caption) and the Agents line on "All apps". The page and the tile only paint it. Pure, in `ui_claude_view.c`.
_Avoid_: usage logic, agents model

**Ambient view**:
What Standby says, worked out from the model, the time and what the page knows (night, morning, analog, which apps are shown): the date lines, the hands' angles, each complication's lines and tone, each morning card's texts and tones, whether the alert line names a session, and where the complications and the cards go in their row. Standby only paints it and measures text. Pure, in `ui_ambient_view.c`.
_Avoid_: standby logic, ambient model

**Transit view**:
How bus times and metro lines read on the board, worked out from the model and the age of its last `transit` message: which bus leaves first, the words for its minutes and for the ones after, when they are out of date (grey, with how old they are), and each metro line's name, status and alert. The Transit page, Home's tile, Standby's bus card and the alert line only paint it. Pure, in `ui_transit_view.c`.
_Avoid_: bus logic, departures model

**GitHub view**:
How the GitHub page reads, worked out from the `github` message in the model and the time since it came: whether it shows the repositories, the older chart or why it is empty, the strip of totals, each repository's tile, the words and tones of CI, and whether the board's firmware is behind its release. It also says which repositories are failing (their default branch is), for the page and for Home's alert line alike. Pure, in `ui_github_view.c`.
_Avoid_: repo model, GitHub logic

**Agenda view**:
How countdowns and watched websites read, worked out from the model and the time: each event's leaf, the words for when it is (today and tomorrow stand out; a weekday only once the clock is set, else "In 5 days"), its days left and their tones; each website's dot, time and words (down is "Not answering", a check the computer couldn't make is "Check failed" with no alarm, slow from 1 s), the card's chip; Home's tile (the next event, or how many sites answer, and none answering is "—", not "0 up") and the "All apps" line. The Agenda page and Home only paint it. Pure, in `ui_agenda_view.c`.
_Avoid_: countdown logic, site status

**Action ledger**:
The model's record of every action the board sent except taps on lights: one entry per action (kind, id, when sent), settled done or refused by the `action_result` with the same kind and id, timed out on its own, each kind's rules in one table. Pages send through it and only draw it or react to its answer; the pending seek and volume stay the model's, settled by `media`. Pure, in `ui_actions.c`.
_Avoid_: request tracker, result slot, pending flags

**Screen state**:
What the board decides about its own screen from the time, the settings and what is up: whether it is quiet (do not disturb, a focus session), asleep (dark), opening Standby, and how bright it is lit. Pure rules in `ui_screen.c`; `ui.c` holds the state and applies it.
_Avoid_: power state, sleep manager, display mode

**Scenario**:
One named render of the simulator: a state, a view and its `BUREAU_*` settings, one line of `firmware/sim/scenarios.txt`, at a frozen day and time (`BUREAU_DATE`, `BUREAU_CLOCK`). `sweep.sh` renders them all and compares each image with its line in `renders.sha256`.
_Avoid_: test case, shot, sweep entry

### In the companion

**Feed**:
One kind of message the companion keeps sending the board, with its own rhythm. An integration may own one or more; a feed is never the integration itself. Each round is one call (`Feed::round`): told whether the board's screen is lit and why it must send again (an action's refresh, the board's `forgot`), it answers with a `Reading`: the message, frames to follow it, when to come back, its trouble and a few words for the Status page, which also shows the feed under its own `label`.
_Avoid_: poller, loop, integration, provider

**Integration**:
The companion's module for one kind of thing it does for the board (stats, media, lights, Claude, transit, GitHub, countdowns, uptime, shortcuts): opened once from config.toml, the secrets, the internet and the OS's providers, or absent with a stated reason (not configured, or not available on this computer), it offers the board its feeds, the capabilities they announce, and, if it takes actions, the handler for its kind of action with its own throttle. The assembly is a list of integrations; the router sends each action to its handler.
_Avoid_: plugin, service, source (the part that fetches), feed (one kind of message)

**Upkeep**:
What an integration does for the whole life of the companion, with or without a board: a job it offers (`Integration::upkeep`) that the runner runs on its own interval across sessions. Claude's reading of its agents' event files is one, so events are read, and aged by one rule, while the board is away.
_Avoid_: background task, poller

**Standing**:
How the companion is doing, said once for every program: a label, a severity, one sentence and what to do (`bureau-core/src/standing.rs`, made from the Runtime's Status). The tray's dot and tooltip, the window's header and `bureau status` follow it, and every command it names comes from `command.rs`, which knows whether this is the installed program or a built one.
_Avoid_: state, health, status (the Runtime's)

**Update fate**:
What became of a firmware update, decided in one place from what the board says after it (`bureau-core/src/update_fate.rs`): kept, on trial, gone back, installed (this firmware doesn't say), or unknown. Only kept and installed are a success; a board that never comes back is unknown, never success.
_Avoid_: update result, rollback check

**Known light state**:
What the companion believes of one light (`bureau-providers/src/light_state.rs`), shared by the Govee LAN and Bluetooth kinds: what was asked, what was heard, which is newer, what a tap sends (a colour, white, brightness or scene wakes a light that is not known on) and what a flash puts back (`Borrow`: a flash is ordinary taps, and what the person taps meanwhile stands). What was only asked is never reported to the board as confirmed.
_Avoid_: light status, cache

**Microphones**:
The default microphones as an OS lists them (`bureau-providers/src/mic.rs`), with the rules over them: muted only when every one is, a key press mutes all unless all are muted, a failure puts back what was changed. The OS is only the adapter that reads and sets each one.
_Avoid_: audio, mute provider

**Web retry cycle**:
How a source that asks a web service tries again (`bureau-providers/src/web.rs`, `Tries` with a `Backoff` per part): it asks whether a part is due, makes the request holding no lock, then settles what came of it: a success waits the period and clears the part's trouble; a refused key or token stops every try until the companion restarts and is said once; a rate limit holds as long as the service asked, whatever succeeds meanwhile; anything else backs off, doubling, and the trouble says when the next try is. What failed is a `Failure`, whose text never carries a key, a token or an address.
_Avoid_: retry loop, error handling

**Layout review**:
What the companion makes of the tray app's Lights draft (`light_layout::review`, behind the read-only `review_light_layout` command): the entries in board order and which reach the board, why a group's name, members or a new group's id can't be taken, why a save would be refused, and whether config.toml's layout moved on since the draft began. The page keeps the draft and draws the review; it holds none of the rules.
_Avoid_: client-side validation

**Integration report**:
What opening an integration decided, in words a person reads: on, not configured or unavailable on this computer, with the lines saying what it does or why it is absent (each light and how it is reached, the Transit source that runs) and the warnings its settings left. Made by the integration itself before anything is built, so `bureau doctor`, the log and the tray app's `Running::integrations` all show the companion's own decision. Never a secret's value.
_Avoid_: status (the Runtime's), diagnostics, health

**Reporter**:
A second computer (a Raspberry Pi, another PC) that signs in to the board with its own paired token and sends only its own machine stats, never taking the board from the main companion.
_Avoid_: secondary, satellite, agent

**Pinned verifier**:
The one TLS check the companion makes: it accepts the board's saved certificate and nothing else, so a name or authority can't vouch for another board.
_Avoid_: trust store, CA bundle, skip-verify

**Board link**:
The companion's one way of reaching the board, built from the config folder and the board's address: it hands out a WebSocket or an HTTPS client that trusts the pinned certificate alone, reads the token and certificate again before every connection, and has one failure that says what to do about it (pair, wait, retry, fix). One look (`look`: connect, a `hello` that takes the board from no one, close, within a time given) is how probe and an update's checks ask the board what it runs, signing in as this companion's one identity (`Who`: computer name, version, OS). `bureau run`, probe, update, screenshot, perf, board-info and the tray's "paired?" all go through it; only pairing reaches the board without it.
_Avoid_: board connection, client, board config

**Runtime**:
One running companion on this computer, as both programs start it (`bureau run` and the tray app): given the config folder, what config.toml says and a cancel signal, it takes the one-companion lock, connects, signs in, runs the feeds and reconnects, and reports what it is doing and why (signed in, busy, can't sign in because, stopped because). The programs only show what it reports.
_Avoid_: daemon, service, main loop, run loop

**Companion update**:
The companion's own update, as `bureau self-update` and the tray both see it (`bureau-core/src/companion_update.rs`): the version a person skipped, the check (the newest Release carrying the installer, if newer than this program and not skipped), and the verdict on this computer: offer it, or can't install here (not put there by the installer; running elevated), or needs a publisher key compiled in. The programs only put its answers in words; what is trusted and how the installer is verified and started is `selfupdate.rs`. Not the board's firmware update, which the board installs after asking.
_Avoid_: self-update policy, auto-update, upgrade

**Feed runner**:
What runs every feed the same way during a session: when to read, when to send, what to do after a failure.
_Avoid_: scheduler, session loop

**Board slot**:
How much of one text the board keeps (a light's name, a session's project, an id it names back), in bytes of UTF-8: its buffer's size less the terminator. The companion's limits are in `board_slots.rs`, with the one rule for which ids the board can take back (at most 23 bytes, no control character) and fitting text to a slot at a whole character; a `full-slots.json` example per message type with text holds a value of exactly each limit, which both halves' tests check, and a test fails for any string in an example that is neither a slot nor listed as not one (`NOT_SLOTS`: words from a fixed set, dates, colours).
_Avoid_: max length, cap, buffer size (the buffer has the terminator too)

**Provider**:
The part that reads something from the computer's operating system (stats, media, shortcuts), one per OS.
_Avoid_: driver, backend, adapter

**Cover**:
The album art for the current track as the board will show it, including its accent colour.
_Avoid_: artwork, thumbnail, image

**Light kind**:
A family of lights reached in the same way (Govee over the network, Govee over Bluetooth, an Apple Home shortcut).
_Avoid_: light type, vendor, backend

**Light reading**:
What the companion knows of one light now, typed (`light_reading.rs`): its state with how fresh it is (online, searching or unreachable, one rule with each light kind's own times) and what it can be asked. A group's is worked out from its members'. Only its one writer turns it into the board's JSON.
_Avoid_: light state, status map, describe

**Reconnect**:
What the Runtime remembers between sessions and decides when one ends (`bureau-runtime/src/reconnect.rs`): the status to show, what to log (the same news once), how long to wait, and whether to yield to another companion. No sockets or clock, so whole sequences are tests; the backoff table is `next_step` in `bureau-core`.
_Avoid_: retry loop, backoff (the waiting part only)

**Internet door**:
The one way to one kind of internet host (releases, a service, a calendar, a watched site): it refuses what is not its own before anything is sent and sets which redirects are followed. The request itself is the shared HTTP exchange (`http_exchange.rs`: client, deadline, size cap, error words); the watched sites keep their own, as each hop is judged by address. The calendar and the watched sites follow one redirect rule (`redirects.rs`): the address the person gave keeps the addresses it had, a public one never leads to a host with an internal address, at most five hops. Never the board's, which is the Board link.
_Avoid_: HTTP client, fetcher, API wrapper

**Section reader**:
The one function that reads a part of config.toml (`[github]`, `[transit_app]` and `[transit]`, `[updates]`, `[[sites]]`, `[[lights]]`, `[[shortcuts]]`, `[claude]`, `[media]`, `[countdowns]`, `[internet]`) into the typed value the companion uses, with notes on what it left out. The assembly, the providers, the settings window and `bureau doctor` all read a section through it, so none of them can mean something else by it. `Config` keeps the tables private: the layout (`Config::light_layout`), the shortcut entries, which sections are written and every section are asked of it by name.
_Avoid_: config parser, loader, `from_table`

**Note**:
What a section reader says about a value it couldn't use: the entry left out or the feature turned off. `bureau doctor` shows notes; a note never stops the companion (only a bad `[board]` does).
_Avoid_: warning, error, skipped

**Config edit**:
The one way to change config.toml: under the config lock, read it safely, make the change keeping the person's comments, read the whole result again with every section reader, refuse it if it no longer loads or has a note the file didn't have, then replace the file in one step.
_Avoid_: config write, save, patch

**Secret**:
An integration's key or the GitHub token, found by the secrets module: its environment variable, else the OS keychain, trimmed, and blank means not set. Never in config.toml. The board token is a secret too, read through its credential record.
_Avoid_: credential (the board token's record), API key store, password

**Pending save**:
When something edited on the board is due in flash: a run of edits is one write, a failed write is tried again by itself (from its delay, doubling, at most a minute apart), an edit made during a write is still to come. The settings, the shopping list and the saved Wi-Fi networks each have one (the Wi-Fi list is written at once), and the pairing book one for an unpaired computer whose removal the flash refused. The rule is pure, in `pending_save.c`; one driver runs all four, the **saver** (`saver.c`): one task (its stack in internal RAM) writes each when due through its owner's write function, which copies the data under the owner's lock (the settings are copied on the UI task when changed), and `ui_save_all()` is `saver_flush_all()`, which names the settings or the shopping list when that one did not work (the Wi-Fi list and the pairing book are only logged: they must not refuse the update that repairs the board).
_Avoid_: dirty flag, write-behind, autosave

**Wi-Fi plan**:
The board's rules for joining a network, for the rounds it makes by itself and the joins from the set-up screen alike: which to try next and with which password, how long to wait after a round that failed, what a connection teaches (WPA3), when to offer set-up, once per start-up, and when the rounds wait for the person using that screen. Pure, in `wifi_plan.c`; `net.c` is the radio and owns the saved list's lock.
_Avoid_: connection manager, roaming, Wi-Fi state machine

**Usable light**:
A configured light whose settings pass its kind's rules (`lights::check`: an address that parses, a device id or Bluetooth address written the one way). The board, `bureau doctor` and the settings window agree on which lights these are; whether this build can reach the kind is said on top.
_Avoid_: valid light, claimed light, working light
