# Bureau

A touchscreen desk display that shows what's going on with your PC and your day.
It runs on a Waveshare ESP32-S3-Touch-LCD-4.3B, talks to a small companion app
over Wi-Fi, and works with **Windows and macOS**. The UI is in English or French.

![A tour of the four tabs](docs/tour.gif)

Tabs down the left side: **Home** (clock, weather, PC load, what's playing),
**System** (gauges, history chart, network and disk), **Music**, **Shortcuts**,
**Lights** (Govee and Apple Home), **Shopping** (a list you tick off),
**Transit** (Montréal metro and buses), **Agenda** (countdowns and site
uptime), **GitHub** and **Claude** (Claude Code usage, and sessions waiting
for you), plus **Settings** at the bottom. Tap a tab or swipe up and down to move between them. A tab only appears
when there is something to put in it.

| Home | System |
|---|---|
| ![Home](docs/preview-home.png) | ![System](docs/preview-system.png) |

| Music | Shortcuts |
|---|---|
| ![Music](docs/preview-music.png) | ![Shortcuts](docs/preview-shortcuts.png) |

### Shopping list

| On the board | On your phone |
|---|---|
| ![Shopping tab](docs/preview-shopping.png) | <img src="docs/preview-phone.png" alt="Phone page" width="240"> |

Open `http://bureau.local` on a phone or computer on the same Wi-Fi to add
items; they appear on the board straight away. Tap an item on either screen to
tick it, and "Clear ticked" to remove what you've bought. The list is saved on
the board, so it works with the PC off and survives a restart. It holds up to
40 items. There is no password on the page: anyone on your Wi-Fi can edit the
list.

### Transit (Montréal STM)

![Transit tab](docs/transit.gif)

The Transit tab shows whether each metro line is running normally, and the
minutes until the next buses at stops you choose. The STM publishes live
predictions for buses only; for the metro it publishes service status, not
arrival times.

A bus carrying the number of the next one due drives along the top of the tab
and waits at the stop; a small train glides beside each metro line that is
running normally, and a disrupted line's disc pulses. In Settings you can show
the metro, the buses, or both.

1. Get a free API key from the [STM developer portal](https://portail.developpeurs.stm.info).
2. `uv sync --extra transit` then `uv run bureau set-stm-key`.
3. Add a `[transit]` section to `config.toml` (`bureau init` writes an example):

```toml
[transit]
metro = true              # status of the four metro lines

[[transit.stops]]         # up to 6 rows in total
stop = "52552"            # the 5-digit code on the bus stop sign
route = "24"              # leave out to list every bus at that stop
label = "Sherbrooke O"
```

`uv run bureau doctor` then prints what it fetched. The companion does the
fetching (the bus feed covers the whole network and is too big for the board),
so this tab needs the computer on. Buses refresh every minute and metro status
every five.

### Lights (Govee and Apple Home)

![Lights tab](docs/preview-lights.png)

Tap a card to switch a light; drag the slider to dim it. Up to six lights.

**Govee** lights are controlled directly over your Wi-Fi, with no account or
key. In the Govee Home app, open the light's settings and turn on **LAN
Control** (not every model has it), then:

```bash
uv run bureau govee-scan     # lists each light's address
```

```toml
[[lights]]
id = "desk"
name = "Desk lamp"
kind = "govee"
ip = "192.168.1.50"
```

The light reports its own state, so the card stays right when you use the
Govee app too. Give the light a fixed address in your router, or the entry
breaks when the address changes.

**Apple Home** has no way in for outside programs, so Bureau goes through the
Shortcuts app, and only on a Mac. Make shortcuts that control your lights, then
name them. Two shortcuts make a switch; one makes a scene button:

```toml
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

Bureau can't ask Apple Home whether a light is on, so an Apple switch shows
what Bureau last sent, not what the light is doing. Lights need the companion
running.

### GitHub

![GitHub tab](docs/preview-github.png)

Your contribution chart for the last 20 weeks, the year's total and your
current streak; how many pull requests you have open, how many reviews are
waiting on you and how many issues are assigned to you; and the latest CI run
of up to four repositories.

1. Create a [personal access token](https://github.com/settings/tokens). Read-only
   access is enough; private repositories need it granted.
2. `uv run bureau set-github-token`
3. Add to `config.toml`:

```toml
[github]
repos = ["you/project"]   # optional: repositories whose CI status is shown
```

It refreshes every five minutes.

### Claude Code

| Usage and sessions waiting | The alert, on any tab |
|---|---|
| ![Claude tab](docs/preview-claude.png) | ![Alert banner](docs/preview-claude-alert.png) |

How much of your plan's 5-hour and weekly limits you have used, and when
each starts over; and every Claude Code session that is waiting for you,
because it needs permission for a tool, has asked a question, or has finished
and waits for your reply. When a session starts waiting, a banner drops in on
whatever tab is open and the screen wakes up (not during night hours). Tap the
banner to open the Claude tab. It goes away once the session moves on, and
both the tab and the banner can be switched off in Settings.

```bash
uv run bureau claude-setup
```

Then restart the companion and any open Claude Code sessions. This adds
[hooks](https://code.claude.com/docs/en/hooks) and a status line to Claude
Code's `~/.claude/settings.json` (the old file is kept as `settings.json.bak`),
and a `[claude]` section to `config.toml`. Claude Code then tells the
companion what it is doing through a small web server on `127.0.0.1:8766`,
which only this computer can reach. `bureau claude-setup --remove` takes the
hooks out again.

- **Usage** comes from Claude Code's status line, so it updates while Claude
  Code is open, and appears after its first reply. It needs a Claude
  subscription (Pro or Max); with an API key there are no plan limits to show.
  The status line itself reads, for example, `Opus · bureau · session 42% · week 18%`.
- **If you already have a status line**, it is left alone; `claude-setup`
  prints two lines to add to your script so the board still gets the numbers.
- The status line uses `curl`, which macOS has, and which Claude Code on Windows
  finds through Git Bash.
- While the companion isn't running, the hooks simply fail to connect; Claude
  Code carries on as usual.

### Agenda: countdowns and site uptime

![Agenda tab](docs/preview-agenda.png)

**Countdowns** show the days left until deadlines and events, soonest first,
with the number turning amber and then red as the date nears. Events come from
calendar feeds (the "secret address in iCal format" of a Google calendar, an
iCloud or Outlook ICS link), from dates in the config, or both:

```toml
[countdowns]
urls = ["https://calendar.google.com/calendar/ical/.../basic.ics"]
days = 90                 # how far ahead to look

[[countdowns.events]]
title = "Client launch"
date = 2026-12-15
```

Yearly repeats such as birthdays roll forward to their next date; other
repeating events (a weekly meeting) are counted once, from their first date. A
calendar's secret address lets anyone who has it read the calendar, and it is
stored in `config.toml` as plain text.

**Site uptime** checks up to six websites every minute:

```toml
[[sites]]
name = "Client A"
url = "https://example.com"
```

A site counts as up when it answers with a normal page within 10 seconds; an
error page counts as down. While any site is down, the Agenda tab's icon turns
red on every tab.

### Album art

`uv sync --extra art` puts the current track's cover on the Music tab in place
of the equaliser. On Windows it comes from the system media controls; on a Mac,
from Spotify or Music.

### Screen sleep and night mode

Two switches in Settings, both off to begin with:

- **Sleep with PC**: the screen turns off five minutes after the computer goes away.
- **Off at night**: the screen is off from 23:00 to 07:00 (change the hours in
  `idf.py menuconfig`).

A touch wakes the screen for a minute, and that first touch doesn't press
anything. This board's backlight can only be on or off, so there is no dimming.

### Updating the firmware over Wi-Fi

After the first flash over USB, new firmware can be sent over Wi-Fi:

```bash
uv run bureau update path/to/bureau.bin
```

`bureau.bin` is in `firmware/build/` after `idf.py build`, or in the `firmware`
artifact of a CI run. The screen shows progress, then the board restarts. If
the new firmware can't get back onto Wi-Fi, the board returns to the previous
one at its next restart.

### Make it yours

![Settings](docs/preview-settings.png)

The Settings tab has a switch for each part of the screen: the weather, PC load
and now-playing strip on Home; metro and buses on Transit; each tab; the
Claude Code alert; screen sleep; and animations, 24-hour clock and
Fahrenheit. Changes apply at once and are saved
on the board, so they survive a restart. Language and shortcuts are still set
in the companion's `config.toml`.

<details><summary>En français</summary>

![Écran d'accueil](docs/preview-fr.png)

</details>

<details><summary>First boot, before the companion connects</summary>

![Setup hint](docs/preview-setup.png)

</details>

## How it works

```
┌──────────────┐   WebSocket (JSON)   ┌────────────────────┐
│  Companion   │ ───────────────────▶ │  Board (ESP32-S3)  │
│  Win / Mac   │ ◀─────────────────── │  LVGL touchscreen  │
└──────────────┘   taps → actions     └────────────────────┘
```

- **`firmware/`**: C on ESP-IDF 5.5 + LVGL 9. Draws the UI and runs a WebSocket server.
- **`companion/`**: Python. Reads PC stats and media, runs shortcuts, streams it all to the board.
- **[`PROTOCOL.md`](PROTOCOL.md)**: the contract between them. The board never knows
  what OS it's talking to; anything that speaks the protocol can drive it.

### Cross-platform design

All OS-specific code lives behind small interfaces in `companion/src/bureau/providers/`:

```
providers/
  base.py      StatsProvider, MediaProvider, ShortcutRunner
  common/      psutil stats, NVIDIA GPU, generic shortcuts (work everywhere)
  windows/     media sessions API, LockWorkStation, os.startfile
  macos/       AppleScript (Spotify / Music), open -a, pmset
  linux/       basic support so CI and contributors can run it
```

`providers/__init__.py` is the only place that checks the OS. When a provider
can't do something on a given machine, it leaves out that **capability**, and the
board hides the matching widget, so a Mac with no GPU stats simply has no GPU tile.

| Feature | Windows | macOS |
|---|---|---|
| CPU / RAM / disk / network | ✅ | ✅ |
| GPU | ✅ NVIDIA | ✅ Apple Silicon (load and memory in use) |
| Now playing + controls | ✅ any app (system media API) | ✅ Spotify & Apple Music |
| Shortcuts: URL / app / keys / command / lock | ✅ | ✅ |
| Montréal transit (STM) | ✅ | ✅ |
| Album art | ✅ | ✅ Spotify & Apple Music |
| Countdowns, site uptime | ✅ | ✅ |
| GitHub | ✅ | ✅ |
| Claude Code usage and alerts | ✅ | ✅ |
| Govee lights | ✅ | ✅ |
| Apple Home lights | — | ✅ via Shortcuts |
| Token in OS keychain | ✅ Credential Manager | ✅ Keychain |

## Quick start

### 1. Try the companion without hardware

```bash
cd companion
uv sync
uv run bureau-mock-board --token dev           # terminal 1: a fake board
BUREAU_TOKEN=dev uv run bureau --host localhost --port 8765   # terminal 2
```

(On Windows PowerShell: `$env:BUREAU_TOKEN="dev"; uv run bureau --host localhost --port 8765`)

The mock board prints every message it gets. `uv run bureau doctor` shows what
your machine supports.

### 2. Flash the board

Needs [ESP-IDF 5.5](https://docs.espressif.com/projects/esp-idf/en/v5.5/esp32s3/get-started/).

```bash
cd firmware
idf.py set-target esp32s3
idf.py menuconfig        # "Bureau" menu: Wi-Fi (2.4 GHz), token, hostname, time zone, weather location
idf.py build flash monitor
```

### 3. Connect for real

```bash
cd companion
uv sync --extra windows-media --extra nvidia --extra keys   # Windows
uv sync --extra keys                                        # macOS
uv run bureau init        # creates config.toml with example shortcuts
uv run bureau set-token   # same token you set in menuconfig
uv run bureau
```

### Preview the UI without the board

```bash
firmware/sim/build.sh               # Linux / WSL; compiles LVGL once
firmware/sim/build/sim preview.ppm fr                 # en or fr
firmware/sim/build/sim preview.ppm en all system      # a state, then a tab
firmware/sim/build/sim tour.ppm en tour               # animation frames: tour-000.ppm, ...
```

This renders `firmware/main/ui.c` with real LVGL on your PC, so you can check
layouts before flashing.

- States: `all` (default), `mac` (no GPU), `idle` (nothing playing), `busy`
  (high load), `bare` (stats only), `offline` (first boot, no PC yet), `tour`,
  `watch` (8 seconds of frames on one tab).
- Tabs: `home` (default), `system`, `music`, `shortcuts`, `lights`, `shopping`, `transit`, `agenda`, `github`, `claude`, `settings`.
- `BUREAU_TAP="x,y"` taps a point before the image is written, to test touch
  handling; `BUREAU_OFF="0,3"` starts with those settings flipped.

### Weather

The board fetches the weather itself every 15 minutes from
[Open-Meteo](https://open-meteo.com) (free, no account or key), so it shows even
when no computer is connected. Set your latitude and longitude in
`idf.py menuconfig` under "Bureau"; the default is Montréal. Temperatures are in
°C. Weather data by Open-Meteo.com, licensed CC BY 4.0.

### Animations

Tabs slide in, numbers count up, the music equaliser bounces and long song
titles scroll. They are drawn to stay light on the ESP32-S3, but if they look
choppy on your board, turn them off on the Settings tab.

## Roadmap

- [x] Protocol v1, capability-based widgets
- [x] Cross-platform companion (Windows + macOS), mock board, tests on all 3 OSes in CI
- [x] Home screen: clock, CPU / RAM / GPU, now playing, shortcuts, EN/FR
- [x] Tabs (Home, System, Music, Shortcuts) with animations
- [x] Settings tab: choose what is shown, saved on the board
- [x] Shopping list: tick off on the board, add items from a phone
- [x] **Claude Code**: usage limits + "needs your input" alert (via Claude Code hooks)
- [x] **GitHub**: contribution chart, open pull requests and issues, CI status
- [x] **Lights**: Govee (local network) and Apple Home (through Shortcuts, Mac only)
- [x] **STM**: metro line status and next bus departures (GTFS-realtime)
- [x] Weather from Open-Meteo, fetched by the board so it works with the PC off
- [x] Countdowns (deadlines, events) from an ICS calendar feed
- [x] Site uptime checks for client projects
- [x] Album art (binary frames)
- [x] Screen sleep / night mode, Wi-Fi firmware updates
- [ ] Packaged installers (PyInstaller) for Windows and macOS on each release
- [x] Apple Silicon GPU stats

### Portable mode

Run the board on a battery, away from the desk and the PC. Board choices are
compared in [docs/HARDWARE.md](docs/HARDWARE.md).

- [ ] Try it first: current 4.3B on a USB power bank (no code changes)
- [ ] Pick the hardware: an 800×480 ESP32-S3 board with a LiPo connector (cheap,
      UI unchanged) or an ESP32-P4 tablet such as the M5Stack Tab5 (faster and
      sharper, but needs a driver port and a new layout)
- [ ] On-screen Wi-Fi setup with several saved networks (today the network is set at build time)
- [ ] Power management: dim and sleep when idle, wake on touch
- [ ] Battery level indicator
- [ ] Useful with the PC out of reach: board-fetched screens (weather, STM, GitHub,
      countdowns) take over when no companion is connected

## Credits

Inspired by [Desk Hub](https://github.com/zacharyinserra/deskhub) and
[ClawPal](https://github.com/Kaayoos/ClawPal). The board setup code (display,
touch and Wi-Fi drivers) comes from Desk Hub under the MIT License; see
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

MIT © George Vogas
