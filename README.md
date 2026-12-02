# Bureau

A touchscreen desk display for your computer and your day. Bureau runs on a
Waveshare ESP32-S3-Touch-LCD-7 (7 inch, 800×480) and gets its data from a small
Python companion app on Windows or macOS over your Wi-Fi. The UI is in English.

![Bureau's Home screen in the Midnight theme](docs/preview-home.png)

The Home screen is a grid of tiles: clock, weather, now playing, PC load, the
next countdown, the next bus, lights, and what Claude Code needs from you.
A dock below it holds your favourite apps, and **All apps** opens the rest.
Tiles and apps only appear when there is something to put in them: if the
computer can't report GPU load, there is no GPU ring instead of a "0 %".

> **Status:** everything here builds and passes its tests (CI runs on pull requests
> and pushes to `main`, for the half that changed), and every screenshot comes from the
> real UI code running in the LVGL simulator. One board runs it: flashing, Wi-Fi
> updates, pairing, sign-in and the pages have been checked on it. Touch
> accuracy, frame rate, sleep and wake, OTA rollback and long-run stability
> have **not** been measured on hardware yet. See
> [docs/ENGINEERING_STATUS.md](docs/ENGINEERING_STATUS.md) for what was
> verified and how.

![A tour of every page](docs/tour.gif)

## Contents

- [Feature tour](#feature-tour)
- [AI agents (Claude Code, omp)](#ai-agents-claude-code-omp)
- [Getting started](#getting-started)
- [Configuration](#configuration)
- [Command reference](#command-reference)
- [Security](#security)
- [Development](#development)
- [Roadmap](#roadmap)
- [Limitations](#limitations)

## Feature tour

### Three themes

![Midnight, Aurora and Frost](docs/preview-themes.png)

**Midnight** (dark, the default), **Aurora** (colourful tiles) and **Frost**
(light). Pick one in Settings > Appearance. Themes change colours only, so
every page works the same in all three.

### Home, dock and All apps

![All apps sheet](docs/preview-apps.png)

Tap a dock icon or open **All apps** to reach a page; the back arrow returns
Home. A dot on an app means something needs a look (a disrupted metro line, a
site that is down, failing CI, a Claude Code session waiting for you).

### Standby

![Standby: morning summary, analog face and night](docs/preview-standby.png)

**Standby** is a full-screen clock with the weather, the next countdown and the
current track. Long-press the clock on Home to open it, or let it open by
itself after two idle minutes (Settings > Screen & clock). It has a digital and
an analog face, and turns dim red on black during the night hours. Tapping it
returns to Home without pressing anything underneath.

Between 6:00 and 10:00 Standby becomes a **morning summary**: the weather and
today's high and low, today's and tomorrow's events, the first bus, and how many
things are left on the shopping list. Pieces with nothing to show are left out,
and with the computer off it keeps what the board knows itself (weather,
shopping). Turn it off in Settings > Standby.

### Do not disturb

![Home with do not disturb on](docs/preview-dnd.png)

The moon button right of the dock turns **do not disturb** on and off; Settings >
Screen & clock can also turn it on during the night hours. While it is on,
nothing pops up (no agent approval toast, no media errors) and the dots on
apps turn grey, but nothing is hidden: a session waiting for approval still shows
on its tile and on the Agents page.

### Focus

Tap the clock on Home and pick 15, 25 or 50 minutes. Do not disturb stays on
for the session, the clock and Standby count down, and when it ends there is a
little celebration. Tap the clock (or the moon) again to stop early. Sessions
are not kept over a restart.

### System

| System | Performance mode |
|---|---|
| ![System page](docs/preview-system.png) | ![Performance mode](docs/preview-performance.png) |

CPU, RAM and GPU gauges with temperatures and short history lines, network
throughput and disk space. The gauges change colour with load. **Performance**
switches to big numbers you can read from across the room while a game or a
build is running.

### Music

![Music page](docs/preview-music.png)

The page takes its colour from the album art. Play/pause, previous and next
work everywhere media is supported; the seek bar and the volume slider appear
only when the computer can do them. A drag shows as pending until the computer
confirms it, and springs back if it doesn't.

| | Windows | macOS |
|---|---|---|
| Now playing, play/pause, next, previous | any app using the system media controls | Spotify and Apple Music |
| Seek | when the player allows it | yes |
| Volume | not supported | yes (system output volume) |
| Album art (`--extra art`) | yes | yes |
| Synced lyrics (opt-in, below) | yes (uses the album when the player gives it) | yes |

![Music page with lyrics](docs/preview-music-lyrics.png)

**Synced lyrics (off by default).** With `[media] lyrics = true` the Music page shows the
line being sung and the next one under the artist, taken from [LRCLIB](https://lrclib.net).
**This sends the artist, title, album and length of what is playing to lrclib.net** (over
HTTPS, with a generic `Bureau desk display (lyrics)` user agent); nothing else leaves your
computer, and with the setting off the companion makes no such request and does not offer the
board the feature (`media.lyrics`), so the page looks exactly as before. Only *synced* lyrics
are shown: an instrumental, or a track that has only plain lyrics, shows nothing and the page
keeps its usual layout. Found lyrics are cached in `lyrics-cache.json` next to `config.toml`
(the last 200 tracks; a track with no lyrics is asked about again after a week), and after a
network error the companion waits 30 s, doubling up to 15 min, before asking again. The
lookup runs in the background and never delays the now-playing updates.

```toml
[media]
lyrics = true
```

### Shortcuts

![Shortcuts page with a "Started" result](docs/preview-shortcuts.png)

Up to 16 buttons that open a URL or app, press a key combo, run a command or
lock the computer. The board only sends the shortcut's id; the companion looks
it up in its own config. Each button reports back: **Started**, **Sent** (no
answer from the companion), or **Failed** with a reason.

### Lights (Govee and Apple Home)

| Waiting for the light | No answer |
|---|---|
| ![Light turning off](docs/preview-lights.png) | ![Light that did not respond](docs/preview-lights-failed.png) |

Tap to switch, drag to dim, up to six lights plus scene buttons. A request
looks pending ("Turning off…") until the light confirms it, and says **No
response** after 5 seconds. Govee lights report their state over the LAN; one the
companion can't find or that stops answering says **Not responding**, gets a
warning dot, and shows what to check instead of controls until it answers.
Apple Home lights go through the Shortcuts app on a Mac, so Bureau can't read
them back: they're marked **Unverifiable** and get separate **On** and **Off**
buttons instead of a toggle that would have to guess.

Govee lights also get a colour button next to the brightness bar: it opens eight
colours, three whites (warm, neutral, cool) and, with a Govee API key, up to eight of
the light's own scenes. A colour or white is pending until the light reports it. A
scene can't be read back over the LAN, so it says **Sent**, or **Failed · reason**
when the companion reports that Govee refused it.

### Shopping list

| On the board | On your phone |
|---|---|
| ![Shopping list](docs/preview-shopping.png) | <img src="docs/preview-phone.png" alt="Shopping list on a phone" width="240"> |

Tap **Add** on the Shopping page to type items on the board (with accents), or
open `http://bureau.local` on a phone on the same Wi-Fi (or scan the QR code on
the Shopping page). Tap an
item to put it in the basket, and **Clear basket** when you're done. The list
(up to 40 items) is stored on the board, so it works with the computer off.
Anyone on your Wi-Fi can edit it: there is no password.

### Weather

![Weather page](docs/preview-weather.png)

Tap the weather tile on Home (or Weather in All apps) for the full forecast:
now, feels like, humidity, wind, today's chance and amount of rain, the UV
index and the next sunrise or sunset. Below, switch between **Hourly** (every
3 hours over the next day: the temperature as a line chart, the chance of rain
as bars) and **7 days** (each day's low to high as a bar on the week's scale).
The board fetches it from Open-Meteo itself, so it works with the computer off.
The header says when the reading was taken. The Fahrenheit setting also
switches wind to mph and rain to inches.

### Transit (Montréal STM)

![Transit page, animated](docs/transit.gif)

Metro line status and the next buses at stops you choose. The STM publishes
live predictions for buses only; for the metro it publishes service status.
Tap a disrupted line for details. In Settings you can show metro, buses or
both. Needs the computer on (the bus feed is too big for the board).

### Agenda

![Agenda page](docs/preview-agenda.png)

Days left until deadlines and events from calendar feeds (ICS) or your
config, and up to six websites checked every minute. A site that answers with
an error is **Down**; a check that couldn't run on the computer's side (DNS,
timeout) says **Check failed**, so a flaky laptop connection isn't reported as
an outage.

### GitHub

![GitHub page](docs/preview-github.png)

Contribution chart for the last 20 weeks, the year's total and your streak;
open pull requests, reviews waiting on you and assigned issues; and the latest
CI run of up to four repositories. Refreshes every five minutes.

### Settings

| Sections | Computer |
|---|---|
| ![Settings, Appearance](docs/preview-settings.png) | ![Settings, Computer](docs/preview-settings-computer.png) |

Appearance (theme, animations), Home (which tiles), Apps (which pages), Screen
& clock (24-hour clock, °F, sleep with the computer, off at night, Standby),
Wi-Fi, Computer (paired computers, pairing, connection) and About (firmware,
IP address, update mode, the phone page address). Changes apply at once and
are saved on the board. Shortcuts come from the companion's `config.toml`.

### Wi-Fi and pairing, on the screen

| Choose a network | Password |
|---|---|
| ![Wi-Fi set-up](docs/preview-wifi.png) | ![Wi-Fi password keyboard](docs/preview-wifi-password.png) |

| Pair a computer |
|---|
| ![Pairing code](docs/preview-pair.png) |

The board remembers up to five networks and joins whichever is in range. With
no network it opens the set-up screen by itself. Pairing shows a 6-digit code
and the board's fingerprint; `bureau pair` on the computer prints the
fingerprint it sees (check they match), then you type the code and the board
hands it a fresh random token over an encrypted connection.

## AI agents (Claude Code, omp)

| On Home | Agents page |
|---|---|
| ![Approval toast and tile on Home](docs/preview-claude-home.png) | ![Agents page](docs/preview-claude.png) |

The board's **Agents** page shows your AI coding agents: your Claude plan's usage laid out
like Claude's own usage screen (current session, then the weekly limits for all models and for
one model when your plan has one; each with what is used, what is left and when it resets,
coloured like System's gauges and warming up when you run low) and up to four sessions from any connected agent,
each marked with its tool (Claude, omp): **Needs approval**, **Has a question**,
**Waiting for you**, **Working** or **Done**. A new permission request or question
pops up once as a toast (Settings > Apps > Agents > Alerts turns that off) and
puts a tile and a status line on Home, and a line on Standby. The board only
shows state: it can't approve or answer anything. The config section, capability and
message are still called `claude`. Usage comes from omp when it is installed and signed in to
a Claude plan (`omp usage`, read every 2 minutes; only the percentages and reset times, never
the account), or from Claude Code's status line; `[claude] omp_usage = false` turns omp's off.

**Pace, tokens and Show.**
- Under each plan bar the board says where it is heading, worked out on the computer from the
  readings it has kept: "Runs out ~14:32" or "Lasts until reset" (nothing while it is too early
  to tell).
- A **Tokens** pill on the plan card switches it to today's and the week's token totals, seven
  bars and your top models, counted from the transcripts under `~/.claude/projects` (input,
  output and cache-write tokens; only counts and model names are kept, never any text).
  `[claude] token_stats = false` turns it off; without transcripts the pill isn't there.
- On Windows each session row has a **Show** button that brings that session's terminal window
  to the front (the hook records its parent processes; the board only names the session, and the
  computer refuses an id it does not know). It raises the window; it cannot pick a tab in
  a Windows Terminal window with several.
- A finished turn flashes the desk lights only if it still waits `[claude] done_delay_s`
  (30) seconds later, and neither it nor a permission prompt flashes while its terminal is in
  front of you; a finished turn whose terminal you have looked at stops showing as "Waiting
  for you". Permission requests and questions are never delayed.

**Desk light alerts.** With `flash_lights = ["desk"]` under `[claude]` (ids from your `[[lights]]`),
those Govee lights turn **orange for 5 seconds** when a session starts needing you (a permission
prompt, a question, or its turn ended; `flash_on` narrows that), and **red for 5 seconds** when
the Claude current session reaches `usage_alert_pct` (90 by default, once per 5-hour window).
Each light then goes back to its own colour, and off again if it was off. At most one orange
every 20 s however many sessions ask; the red is never dropped.

```bash
uv run bureau claude-setup            # shows what it would add to ~/.claude/settings.json
uv run bureau claude-setup --write    # adds it (backs up settings.json first)
```

then in `config.toml`:

```toml
[claude]
enabled = true
```

`claude-setup` adds a hook (`bureau claude-hook`) for a few session events and
a status line (`bureau claude-statusline`). Your own hooks stay, and an
existing status line keeps showing: it is wrapped with `--then`, and Bureau
only reads the usage numbers on the way. `bureau claude-setup --remove --write`
undoes it all; `bureau doctor` shows what is installed.

Privacy: the hooks write small files into a private folder next to
`config.toml`; nothing listens on the network. Only the event name, a short
session id, the project folder's name, the tool name of a permission request
and the usage numbers are kept. Prompts, commands, file contents and
transcripts are never stored or sent. Plan usage only appears on Pro/Max
plans, after a session's first reply; until then it shows "—".

On Windows, Claude Code runs hooks with Git Bash, or PowerShell when Git Bash
is missing. `claude-setup` writes a command both can run, and warns when your
Python path forces Git Bash. If you run the companion with
`BUREAU_CONFIG_DIR`, set it for Claude Code too.

### omp (oh-my-pi) agents

omp sessions show on the same page, marked `omp`: **Working** during a turn,
**Has a question** while the `ask` tool waits for you, **Waiting for you** between turns. An
open session stays on the board (the extension repeats its state every 5 minutes), and the
companion keeps sessions in `claude-state.json` next to `config.toml`, so restarting it doesn't
drop them. A Claude Code session waiting for you stays up to 8 hours without an event.

```bash
uv run bureau omp-setup --write    # writes ~/.omp/agent/extensions/bureau.ts
```

with `[claude] enabled = true` as above; new omp sessions pick it up. The extension runs
`bureau claude-hook` on those events with the same whitelisted fields (a hash of the session
id, the folder name, the tool name, `agent: "omp"`). Subagents are left out, and omp's tool
approval prompts have no extension event, so they don't show. `bureau omp-setup --remove --write`
deletes it. Another AI tool can join the same way: pipe Claude-shaped hook events with its own
`agent` name into `bureau claude-hook`. Note that `bureau claude-setup --remove --write` deletes
the folder these events go through, so it stops omp reporting too (`omp-setup --write` makes it
again).

## Getting started

### 1. Hardware

A Waveshare ESP32-S3-Touch-LCD-7 (7 inch 800×480 touch panel, 16 MB flash, 8 MB PSRAM) and a USB-C cable. No soldering.
Pins, sources and the first-flash checklist are in [docs/BOARD.md](docs/BOARD.md). It is not the
1024×600 ESP32-S3-Touch-LCD-7B.
Other boards are compared in [docs/HARDWARE.md](docs/HARDWARE.md).

### 2. Flash the firmware

Needs [ESP-IDF 6.1](https://docs.espressif.com/projects/esp-idf/en/v6.1/esp32s3/get-started/)
(built and checked with 6.1.1) and a git checkout: the firmware's version is `0.2.<build>`,
where the build number follows the commit you build (`firmware/version.cmake`).

```bash
cd firmware
idf.py set-target esp32s3
idf.py menuconfig        # optional: "Bureau" menu (hostname, time zone, weather location, night hours)
idf.py build flash monitor
```

Flash over the USB-C port marked **USB**. On a board fresh from Waveshare that port may not
show up yet (the demo firmware switches it to CAN): flash once over the **UART1** port, after
which Bureau keeps the USB port on the ESP32. The CH343 on UART1 sometimes fails the final
reset with "Access is denied"; the image is already written, so press RESET.

Wi-Fi and the token don't have to be set in menuconfig any more. A prebuilt
`bureau.bin` is also in the `firmware` artifact of a CI run that built the
firmware (the first flash must still go over USB).

### 3. First boot: Wi-Fi on the screen

With no known network, the board opens the Wi-Fi screen after 30 seconds (or
now, from Settings > Wi-Fi). Pick a 2.4 GHz network and type the password.
Weather, the clock and the shopping list work from here on, with no computer.

### 4. Install the companion

Needs [uv](https://docs.astral.sh/uv/).

```bash
cd companion
uv sync --extra windows-media --extra nvidia --extra keys --extra art   # Windows
uv sync --extra keys --extra art                                        # macOS
uv run bureau init        # writes an example config.toml
uv run bureau doctor      # shows what this machine supports
```

Extras: `windows-media` (now playing on Windows), `nvidia` (NVIDIA GPU stats),
`keys` (key-combo shortcuts), `art` (album art), `transit` (STM bus times).

### 5. Pair

```bash
uv run bureau pair        # finds the board over mDNS and asks for the code it shows
```

A board that nobody can sign in to shows the code by itself once Wi-Fi works;
otherwise open Settings > Computer > Pair a computer. The token goes into the
OS keychain. `bureau --host 192.168.1.50 pair` names the board if mDNS doesn't find
it (global options go before the command); `--name`
changes what the board calls this computer.

### 6. Run it

```bash
uv run bureau                      # connect and stream (Ctrl+C to stop)
uv run bureau autostart --enable   # or start it at every login (no admin)
```

`autostart` installs a LaunchAgent on macOS, a per-user Run entry on Windows
and a systemd user unit on Linux. `--status` says whether it is on, `--disable`
removes it. `--tray` / `--no-tray` choose whether it starts the tray icon (below)
or the plain companion; on Windows the tray is the default when the `tray` extra is installed.

Only one companion runs per computer: `bureau run` and `bureau tray` take a lock in
the config folder, so autostart plus one started by hand cannot fight over the board.

### Windows: tray icon and installer

```powershell
uv sync --extra tray              # pystray + pillow
uv run bureau tray                # the companion with a tray icon
```

The icon colour shows the connection (green connected, amber connecting, orange board
used by another companion, red problem). The menu has the status, Open config folder,
Edit config, Restart companion, Pair... (opens a console), Start at login, and Quit.

For a normal install without Python, build the installer (per user, no admin):

```powershell
powershell -ExecutionPolicy Bypass -File companion\release\build.ps1
```

This runs PyInstaller (`Bureau.exe` for the tray, `bureau-cli.exe` for the command line),
then Inno Setup 6 (`winget install JRSoftware.InnoSetup`) to make
`companion\release\dist\Bureau-Setup-<version>.exe` and its `.sha256`. Without Inno Setup
you still get the app folder in `companion\release\build\dist\Bureau`. The installer adds a
Start-menu entry and an optional login item; uninstalling removes the login item and leaves
`%APPDATA%\bureau` (your config and pairing) alone. A manual CI run can build it too
(tick "installer" in Actions > CI).

**Updates.** The installed build checks GitHub Releases about every 6 hours and, when a
newer installer exists, shows a notification and a menu item "Update to vX.Y.Z...". Nothing
is downloaded until you confirm; the download is checked against the published sha256
before it runs. `bureau self-update [--check]` does the same from a terminal. A checkout
installed with uv is never updated this way (`git pull && uv sync`). In `config.toml`:

```toml
[updates]
companion = true      # check and offer (default: on in the installer, off in a checkout)
interval_h = 6        # hours between checks
# repo = "owner/name" # where releases come from (default Georgeos-Development-Good-Morning/Bureau)
```

**Private repository:** GitHub only shows a private repository's releases to someone signed
in. Store a token that can read the repository's contents (`bureau set-github-token`; a
fine-grained token with *Contents: read-only* on this repository is enough). The firmware and
companion updaters then read releases through the API with it. The token goes to
`api.github.com` only and is dropped on the redirect to GitHub's file host.

### Try it without hardware

```bash
cd companion
uv run bureau-mock-board --token dev                        # terminal 1: a fake board
BUREAU_TOKEN=dev uv run bureau --host localhost --port 8765 # terminal 2
```

(PowerShell: `$env:BUREAU_TOKEN="dev"; uv run bureau --host localhost --port 8765`.)
The mock board prints every message. `--pair-code 123456` lets you try
`bureau --host localhost --port 8765 pair`.

## Configuration

`bureau init` writes `config.toml` to the OS's app-config folder (`bureau
doctor` prints the path) with commented examples. Every section is optional;
pages without configuration stay hidden.

```toml
[board]
host = "bureau.local"   # or the board's IP address
port = 80

# Up to 16. kind: url | app | keys | command | lock
[[shortcuts]]
id = "vscode"
label = "VS Code"
kind = "app"
target = "code"         # Mac: "Visual Studio Code"
icon = "code"

[[shortcuts]]
id = "mute"
label = "Mic mute"
kind = "keys"
target = "ctrl+shift+m" # needs --extra keys
```

The board picks each button's icon from words in its `id` (`github`, `code`,
`terminal`, `lock`, `mic`, `web`, `claude`, `music`, `deploy`, ...). `command`
shortcuts run the configured command line split into arguments, never through
a shell.

### Transit (STM)

Get a free key at the [STM developer portal](https://portail.developpeurs.stm.info),
then `uv sync --extra transit` and `uv run bureau set-stm-key`.

```toml
[transit]
metro = true              # status of the four metro lines

[[transit.stops]]         # up to 6 rows in total
stop = "52552"            # the 5-digit code on the bus stop sign
route = "24"              # leave out to list every bus at that stop
label = "Sherbrooke O"
```

**Or with a Transit app key** ([transitapp.com](https://transitapp.com) API, free keys allow
1,500 calls a month): `uv run bureau set-transit-key`, then
`uv run bureau transit-find 45.5017,-73.5673` (latitude,longitude; uses 2 calls) to list the
stops near you with their ids. One call covers every stop and returns up to 10 departures per
route, and the companion counts the minutes down between calls. Calls happen only in `hours`,
spread evenly over what is left of the month (never more often than every 3 minutes). The
month's count is kept in `transit-app-state.json` next to `config.toml`, so restarts don't
spend it again. A metro station among the stops also gives that line's status, from the
alerts in the same reply. When `[transit_app]` has a key and stops, it replaces the STM source.

```toml
[transit_app]
hours = ["mon-fri 06:30-09:30", "mon-fri 15:30-18:30"]   # leave out for all day, every day
monthly_calls = 1500

[[transit_app.stops]]
stop = "STM:52552"        # the id `bureau transit-find` shows
route = "24"              # leave out to list every route at that stop
label = "Sherbrooke O"
```

### GitHub

Create a read-only [personal access token](https://github.com/settings/tokens)
(grant private repositories if you want their CI), then `uv run bureau set-github-token`.

```toml
[github]
repos = ["you/project"]   # up to 4 repositories whose latest CI run is shown
```

### Lights

Govee: turn on **LAN Control** for each light in the Govee Home app, stop the
companion if it is running, then run `uv run bureau govee-scan --add`. It finds
your lights, asks you to name each one and adds them to `config.toml`. Lights
are saved by their device id, so the companion finds them again when your router
gives them a new address; no fixed address needed. (`ip = "..."` instead of
`device` still works, for a light that keeps one address.)

Colours and whites work over the LAN with nothing else to set up. Scenes (Govee's
own and your DIY ones) only exist in Govee's cloud: get an API key in the Govee Home
app (Profile > Settings > Apply for API Key), run `uv run bureau set-govee-key`, and
the companion fetches the scene list of each light set up by device id (its model comes
from the scan, or `sku = "H6008"`). The board offers the scenes you name, or else your
DIY scenes and then Govee's, up to eight.

Govee lights without LAN Control (many strips) work over the computer's Bluetooth: add
`--extra bluetooth` to your usual `uv sync` (it removes extras you don't list, e.g.
`uv sync --extra art --extra windows-media --extra bluetooth`), then run
`uv run bureau govee-scan --ble --add`. Lights you
already have over the LAN are skipped. They show and behave like the others (on/off,
brightness, colours, whites; built-in scenes on the models whose codes are known) as
long as the light is within Bluetooth range of the computer. The first tap after a
while takes a few seconds while the computer connects; the connection is dropped after
15 s idle so the Govee app can still reach the light. Govee's Bluetooth protocol is
unofficial: it was checked on an H6102 strip, other models follow community captures,
and `dialect = "legacy" | "rgbic" | "rgbww"` overrides the guess for a model that
ignores colours.

Apple Home (Mac only): make shortcuts in the Shortcuts app and name them. Two
shortcuts make a switch; one makes a scene button.

```toml
[[lights]]
id = "desk"
name = "Desk lamp"
kind = "govee"
device = "1F:80:C5:32:32:36:72:4E"   # written by `bureau govee-scan --add`
scenes = ["Sunrise", "Aurora", "Movie night"]   # optional; needs `bureau set-govee-key`

[[lights]]
id = "bedroom"
name = "Bedroom"
kind = "apple"
on = "Bedroom on"
off = "Bedroom off"

[[lights]]
id = "movie"
name = "Movie time"
kind = "apple"
shortcut = "Movie time"
```

### Agenda: countdowns and site checks

```toml
[countdowns]
urls = ["https://calendar.google.com/calendar/ical/.../basic.ics"]   # secret ICS addresses
days = 90                 # how far ahead to look

[[countdowns.events]]
title = "Client launch"
date = 2026-12-15

[[sites]]                 # up to 6, checked every minute
name = "Client A"
url = "https://example.com"
```

Yearly repeats (birthdays) roll forward; other repeating events count once. A
calendar's secret address lets anyone read the calendar, so `config.toml` is
created readable by you only, and the companion warns if that changes.

### Claude Code

```toml
[claude]
enabled = true            # after `bureau claude-setup --write`
```

### Lyrics

See Music above: `[media] lyrics = true` (default `false`) sends the playing track's artist,
title, album and length to lrclib.net.

### Secrets

| Secret | Stored in | Environment override |
|---|---|---|
| Board token | OS keychain (`bureau pair` or `bureau set-token`) | `BUREAU_TOKEN` |
| STM key | OS keychain (`bureau set-stm-key`) | `BUREAU_STM_KEY` |
| Transit app key | OS keychain (`bureau set-transit-key`) | `BUREAU_TRANSIT_KEY` |
| GitHub token | OS keychain (`bureau set-github-token`) | `BUREAU_GITHUB_TOKEN` |
| Calendar feeds | `config.toml` (mode 600) | none |

### On the board

Hostname, time zone, weather location (default Montréal), night hours
(default 23:00–07:00), default clock format and animations are set in
`idf.py menuconfig` under "Bureau". The board fetches the weather itself from
[Open-Meteo](https://open-meteo.com) every 15 minutes (no key; data CC BY 4.0).
Everything else is in Settings on the screen.

## Command reference

Run as `uv run bureau <command>` from `companion/` (or `bureau <command>` if
installed). Global options: `--host`, `--port`, `-v`.

| Command | What it does |
|---|---|
| `bureau` / `bureau run` | Connect to the board and stream stats, media and integrations |
| `bureau init` | Create an example `config.toml` |
| `bureau pair [--name NAME] [--plaintext]` | Pair with the board using the code on its screen (`--plaintext`: without encryption even though a board certificate is saved) |
| `bureau autostart [--enable \| --disable \| --status]` | Start at login (per user, no admin) |
| `bureau doctor` | What this machine supports, sample payloads, Claude hooks, board health; never prints secrets |
| `bureau board-info` | The board's firmware, uptime, reset reason, memory and Wi-Fi from its last report |
| `bureau update FILE` | Send firmware to the board over Wi-Fi (after you tap Allow on the board) |
| `bureau screenshot [OUT.png]` | Save what the board's screen shows (PNG with the `art` extra, else BMP). Needs Settings > Computer > Debug pages on; off by default |
| `bureau perf [--json]` | The board's frame timing, touch, heap and stack numbers (same switch) |
| `bureau check-update` | Look for newer firmware on GitHub Releases; prints what it finds, installs nothing |
| `bureau set-token` | Store a board token by hand (pairing is easier) |
| `bureau set-stm-key` | Store the STM API key |
| `bureau set-transit-key` | Store a Transit app API key |
| `bureau transit-find LAT,LON` | List Transit stops near a place, with their ids (2 API calls) |
| `bureau set-github-token` | Store a GitHub token |
| `bureau set-govee-key` | Store a Govee API key (for light scenes; colours don't need it) |
| `bureau govee-scan [--ble] [--add]` | Find Govee lights with LAN Control on (`--ble`: over Bluetooth, for lights without it); `--add` names them and adds them to the config |
| `bureau claude-setup [--write] [--remove] [--settings PATH]` | Add or remove Bureau's Claude Code hooks |
| `bureau claude-hook`, `bureau claude-statusline [--then CMD]` | Run by Claude Code, not by you |
| `bureau omp-setup [--write] [--remove]` | Add or remove the omp extension that reports omp sessions |
| `bureau-mock-board [--token T] [--port P] [--pair-code CODE] [--diag]` | A fake board for testing |

### Firmware updates over Wi-Fi

```bash
uv run bureau update firmware/build/bureau.bin
```

The screen shows progress and the board restarts. The new image is only
confirmed after it gets back on Wi-Fi and runs for 30 seconds; otherwise the
board returns to the previous one at its next restart. Updates need a paired
computer or a menuconfig token.

**The board asks first.** `bureau update` shows "Install new firmware? ... Allow / Deny" on the
board's screen and waits up to a minute for a tap (Deny or no answer: nothing is installed, and
the command says "refused on the board" or "nobody answered on the board"). A board whose
firmware is older than this feature doesn't ask; the image goes straight to it once, and the
next update (from then on) needs the tap. Turn the question off in Settings > Computer >
"Confirm updates here". If the board can't be reached, `bureau update` says so and sends
nothing; no firmware image is ever queued.

**Updates from GitHub Releases.** While connected, the companion looks at the project's latest
release at connect and every 6 hours, and offers a strictly newer `bureau.bin` to the board:
"Update available: vX.Y.Z (from GitHub). Install now?" (Install / Not now). Only after Install
is the image downloaded (https from github.com, size cap, SHA-256 checked when the release
publishes one) and sent. Not now is remembered for that version (`updates-state.json` next to
`config.toml`). Release images are the signed-update profile, signed with the repository's
`BUREAU_SIGNING_KEY` (the "Draft release" workflow won't draft one without it): a board on the
default profile that installs one moves to the signed profile, and from then on takes only
images signed with that key. Settings, in `config.toml`:

```toml
[updates]
firmware = true        # false: never look
interval_h = 6
repo = "owner/name"    # where releases come from (default: this project's)
```

## Security

Bureau is built for a home or office LAN you trust. In short (details and the
threat model in [docs/SECURITY.md](docs/SECURITY.md)):

- **Plain `ws://` and HTTP on the LAN.** Anyone who can sniff your network can
  read the data and the token. TLS is future work.
- **Pairing** replaces typed tokens: a 6-digit code shown on the board (2
  minutes, single use, locks after 5 wrong tries) gets a 32-byte random token
  from the board's hardware RNG, stored in the OS keychain. A default or empty
  menuconfig token disables sign-in and OTA.
- **Browser attacks** (cross-site requests, DNS rebinding) are blocked by
  Origin and Host checks on the WebSocket, the shopping API and `/update`.
- **Signed firmware updates (opt-in).** The `sdkconfig.signed` profile makes
  the board accept Wi-Fi updates only when signed with your key (no Secure
  Boot, no eFuses, USB flashing always works). Off by default and not yet
  tested on a board.
- The board can only *name* things in your config; nothing it sends is
  executed. Secrets never appear in logs or `bureau doctor`.
- **Encrypted connections.** The board makes its own certificate; `bureau pair`
  saves it after you compare fingerprints, and from then on the companion talks
  to the board only over `wss://` / `https://`, trusting that certificate alone
  (docs/SECURITY.md, "Encrypted connections"). A computer paired before the
  board had TLS stays on plain port 80 until it pairs again. Once a certificate
  is saved, `bureau pair` refuses to pair without encryption unless you add
  `--plaintext` (which forgets the certificate).
- Not protected: physical access (NVS is not encrypted), the plaintext port 80
  (the shopping page, and older pairings), and the unpassworded shopping list.

## Development

```
PC companion (Python, uv)  ── WebSocket v1, JSON + RGB565 binary ──>  board (ESP32-S3, ESP-IDF 6.1, LVGL 9.2)
```

- **[`firmware/`](firmware)**: C on ESP-IDF 6.1 and LVGL 9. UI (`ui*.c`,
  design system in `ui_theme.*` / `ui_comp.*`), WebSocket server (`hub_server.c`),
  sign-in rules (`hub_session.c`) and parsers (`hub_proto.c`), Wi-Fi and mDNS, OTA,
  shopping list, weather, pairing.
- **[`companion/`](companion)**: Python. OS-specific stats and media live
  behind small interfaces in `providers/` (`windows/`, `macos/`, `linux/`,
  `common/` for integrations); a missing capability hides the widget.
- **[`PROTOCOL.md`](PROTOCOL.md)**: the contract between them. Anything that
  speaks it can drive the board.
- **[`AGENTS.md`](AGENTS.md)**: rules for changing the repository (design
  system, protocol, security, hardware budgets).

```bash
# Companion tests
cd companion && uv sync && uv run pytest -q

# Firmware host tests: parsers, pairing, layout, fuzzing under ASan/UBSan
firmware/tests/build.sh

# UI simulator: the same ui*.c with real LVGL, written to a PPM image
firmware/sim/build.sh
firmware/sim/build/sim out.ppm en all home                       # (en), state, page
BUREAU_THEME=frost firmware/sim/build/sim out.ppm en all music
BUREAU_CLAUDE=mixed firmware/sim/build/sim out.ppm en all claude
firmware/sim/build/sim tour.ppm en tour                          # frames of every page

# Firmware
cd firmware && idf.py set-target esp32s3 && idf.py build && idf.py size
```

Simulator states: `all`, `mac`, `idle`, `busy`, `bare`, `offline`, `stale`,
`extreme`, `notemp`, `paused`, `tour`, `watch`. Pages: `home`, `system`,
`music`, `shortcuts`, `lights`, `shopping`, `transit`, `agenda`, `github`,
`claude`, `settings`, plus `apps`, `ambient` (Standby), `perf` and the set-up
screens (`wifi`, `wifi-pass`, `pair`, `settings-wifi`, `settings-pc`, ...).
The header of [`firmware/sim/sim.c`](firmware/sim/sim.c) lists every option
(`BUREAU_CLOCK`, `BUREAU_TAP`, `BUREAU_FACE`, ...). Reference renders are in
`firmware/sim/shots/`.

**CI** (`.github/workflows/ci.yml`) runs on Blacksmith runners (Linux, macOS) and GitHub's
own Windows runners for every pull
request and every push to `main`, and by hand on any branch (Actions tab > CI > Run
workflow, a tick box per half). An automatic run tests only the half whose files
changed: for the companion, its tests and smoke tests on Windows and Linux (macOS on request,
on a Blacksmith M4 runner: its minutes cost 20 times a Linux minute); for the firmware, the ESP-IDF build, the host tests,
a UI preview, the simulator under ASan/UBSan, and the signed-update profile
(signed only when a `BUREAU_SIGNING_KEY` secret exists). A change to docs alone
starts nothing, because a private repository's minutes are counted.

## Roadmap

- [x] Protocol v1 with capability-based widgets
- [x] Cross-platform companion (Windows, macOS), mock board, CI on Windows and Linux (macOS on request)
- [x] Redesigned UI: design system, bento Home, dock and All apps, three themes
- [x] Standby clock (digital, analog, night, morning summary), do not disturb, System Performance mode
- [x] Music with artwork colour, seek and volume; action results for shortcuts and media
- [x] Lights (Govee, Apple Home) with honest pending / failed / unverifiable states
- [x] Shopping list edited from a phone, stored on the board
- [x] STM transit, GitHub, countdowns, site checks (down vs check failed)
- [x] Claude Code: plan usage, session states, approval alerts
- [x] Weather fetched by the board; screen sleep and night mode; OTA with rollback
- [x] Pairing, on-screen Wi-Fi, `bureau autostart`, `bureau board-info`
- [x] Signed OTA updates as an opt-in profile
- [ ] Validation on real hardware (performance, touch, OTA rollback, long runs)
- [ ] Encrypted transport (TLS)
- [x] Windows installer, tray icon and ask-first self-update (macOS: not yet)
- [ ] Pick Spotify playlists and devices from the board ([plan](docs/SPOTIFY_PLAN.md))

### Portable mode

Run the board on a battery, away from the desk. Options are compared in
[docs/HARDWARE.md](docs/HARDWARE.md).

- [x] On-screen Wi-Fi setup with several saved networks
- [ ] Power management: partly done (screen off with the PC away or at night,
      wake on touch, Standby); no dimming, as the board's backlight is on/off only
- [ ] Battery level: groundwork only (Home shows it when a board reports one;
      the ESP32-S3-Touch-LCD-7 has no battery sense)
- [ ] Try it on a USB power bank
- [ ] Pick the hardware: an 800×480 ESP32-S3 board with a LiPo connector, or an
      ESP32-P4 tablet such as the M5Stack Tab5
- [ ] More board-fetched screens for when no computer is around (today: clock,
      weather, shopping list, settings)

## Limitations

- **Only partly measured on the physical board.** Flashing, Wi-Fi updates, sign-in,
  pairing and the pages have run on one board. Frame rate, touch accuracy, sleep and
  wake, heap behaviour over days and OTA rollback still need a bench test; the on-screen
  Wi-Fi set-up is verified in the simulator and host tests only.
- **Windows:** no volume control (the companion would need the Core Audio COM
  interfaces). Claude Code hooks are covered by CI smoke tests, not by daily use.
- **Linux:** a development target. Stats and shortcuts work; there is no now
  playing or media control.
- **Backlight is on/off only** on the ESP32-S3-Touch-LCD-7, so there is no dimming.
- **No clock chip:** after a power cut the time is unknown until Wi-Fi is back.
- Hidden Wi-Fi networks can't be added on screen, and the keyboard is QWERTY.
- Album art, transit, GitHub, lights, Agenda and Claude Code need the computer
  on and the companion running.

## Credits

Inspired by [Desk Hub](https://github.com/zacharyinserra/deskhub) and
[ClawPal](https://github.com/Kaayoos/ClawPal). The board setup code (display,
touch and Wi-Fi drivers) comes from Desk Hub under the MIT License; see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

MIT © George Vogas
