# Bureau protocol, v1

How the companion app (on a PC) and the board (the ESP32 display) talk.
The board doesn't know or care which OS the companion runs on. Anything
that speaks this protocol can drive it.

## Transport

- The board runs a WebSocket server at `wss://<hostname>.local/ws` on port 443 (default
  hostname: `bureau`), with its own self-signed certificate; see "TLS" below. Port 80 serves only
  the phone's shopping page: `/ws`, `/update*` and `/debug/*` there get `403` with
  `Connection: close` and a reason that names https and `bureau pair` (docs/WSS_PLAN.md, phase 6;
  firmware before it also answered `ws://<hostname>.local/ws` on port 80).
- It advertises the mDNS service `_bureau._tcp` on port 80, with a TXT entry `tls=443` when its
  HTTPS server is up. Boards from before TLS send no `tls` entry.
- Messages are UTF-8 JSON text frames. Images (album art) travel as binary frames; see "Binary frames".
- Over port 80 traffic is **not encrypted**; no companion route is served there. A companion that
  has the board's certificate never uses it, and one paired before TLS must pair again.
- Every socket, on either port, has 5 s from opening (on 443: from the start of its TLS handshake,
  again from its end, and once more from a WebSocket upgrade) to sign in, with a `hello` or a request carrying the token; until then it
  is closed at that deadline whatever it is sending. A reply to a request that didn't sign in (the
  shopping page, a refusal, an unknown path) carries `Connection: close` and the board closes the
  socket after it.

### TLS

The board makes an ECDSA P-256 key and a self-signed certificate on its first start and keeps
them (firmware `tls_identity.c`). The certificate names `<hostname>.local` and the fixed name
`bureau-board.invalid`, is valid from 2026-01-01 to 2125-12-31 (never read from a clock), and is
not a CA. TLS 1.2 (ECDHE-ECDSA) on current firmware.

There is no certificate authority. A companion trusts a board's certificate because a person
compared its fingerprint at pairing (see `pair`): the first 8 bytes of the SHA-256 of the
certificate (DER), as four groups of four upper-case hex digits (`3F2A 91C0 7B44 E1D8`). The board
shows it under the pairing code and in Settings > Computer. From then on the companion's TLS
context trusts that certificate alone and checks the hostname against `bureau-board.invalid`,
whatever address it connected to (the board's IP comes from DHCP). A different certificate (a
new identity made on the board with "New identity", or anything in between) fails the
connection: pair again. The companion never falls back to port 80 once it has a certificate.

The HTTPS server serves `/ws`, `/update*` and `/debug/*`. The shopping page uses port 80
so a phone browser can open it without a certificate warning. Pairing requires TLS.

### Frame limits

What the board accepts. Where it says "closes", the board drops the TCP
connection without an `error` message or a WebSocket close frame.

| Frame | Limit | Beyond it |
|-------|-------|-----------|
| Text frame (one JSON message) | 16 KiB (16,384 bytes) | The board closes the connection |
| Any frame before a successful `hello` | 2,048 bytes | The board closes the connection |
| Binary frame before a successful `hello` | none are accepted | The board closes the connection |
| Binary frame after `hello` | the largest album-art frame: 8 + `art_max` × `art_max` × 2 bytes (247,816 on current firmware) | The board closes the connection |
| Nesting of arrays and objects in a message | 16 levels | The message is ignored |

- Each message is one unfragmented frame. The board does not reassemble
  continuation frames: a fragmented message is ignored.
- Text that is not valid JSON is ignored, as are empty frames.

## Envelope

Every message has the same shape:

```json
{ "v": 1, "type": "stats", "data": { ... } }
```

| Field  | Type   | Notes |
|--------|--------|-------|
| `v`    | int    | Protocol version. Currently `1`. |
| `type` | string | Message type (see below). |
| `data` | object | Payload. Can be `{}`. |

If a message has an unknown `type`, the receiver ignores it. This lets
older firmware keep working with a newer companion.

## Connection lifecycle

```
companion                         board
    |  ---- hello ---------------->  |   must be the first message
    |  <--- welcome ---------------  |   or: error + close
    |  ---- stats (every 1 s) ---->  |
    |  ---- media / claude / ... ->  |   whenever something changes
    |  <--- action ----------------  |   user tapped something
    |  ---- action_result -------->  |   what became of it (optional)
    |  <--- diag ------------------  |   board health, every 60 s
    |  <--- screen ----------------  |   the screen went dark or came back on
    |  <--- forgot ----------------  |   the board went "offline" and dropped what it was told
```

- The board treats the companion as **offline** after 5 s without any message.
  The companion sends `stats` every second (every 2 s while the board's screen is dark, see
  `screen`), which doubles as a heartbeat. Offline, the board drops what the computer told it;
  if the same connection then carries on, it says so with `forgot` (see there).
- Only one companion at a time. A new successful `hello` replaces the old connection,
  and the board tells the old one with `error` `replaced` (naming the new computer in
  `by`, when it sent `companion.computer`) before closing it.
- A replaced companion reconnects with `"yield": true` in its `hello`. While the
  companion in place is online (a message within 5 s), the board answers that `hello`
  with `error` `busy` (naming the computer in place in `by`) and keeps the one it has.
  The waiting companion tries again every 10 s, so it takes the board back soon after
  the other one stops. A `hello` without `yield` always takes over (a restarted
  companion must not wait for a dead connection).

## Companion → board

Every message below except `hello`, `pair` and the reserved `alert` has example files in [`protocol/fixtures/<type>/`](protocol/fixtures/README.md).
The firmware's parsers, the simulator and the companion's mock board all read them, so an
example that one side does not understand fails that side's tests.

### `hello`

```json
{
  "v": 1, "type": "hello",
  "data": {
    "token": "shared-secret",
    "companion": { "name": "bureau", "version": "0.1.0", "os": "windows", "computer": "DESKTOP-1" },
    "capabilities": ["stats.cpu", "stats.ram", "stats.gpu", "media", "shortcuts"]
  }
}
```

`companion.computer` (optional, ≤ 31 bytes): this computer's name. The board only
repeats it, in `by`, to another signed-in companion it replaces or turns away.
`yield` (optional, `true` only): this companion was just replaced and will wait for
the one in place; see "Connection lifecycle". Boards that predate these fields
ignore them.

`token` is either a token handed out by pairing (see "Pairing" below) or the
optional shared token set in the firmware's menuconfig (`CONFIG_BUREAU_TOKEN`).
The board accepts both, each compared in constant time. The menuconfig token
counts only when it is neither empty nor the default `change-me`; a board with
neither kind of token signs nobody in.

A wrong token starts a 1 s pause keyed by the sender's IPv4 address. `hello`,
TLS `pair`, `/update*` and `/debug/*` share these pauses across both listeners.
During the pause, the board closes a `hello` or TLS `pair` without an answer
and returns `401` to HTTP token checks, even for the right token. A `hello`
with a missing or non-string token counts as a wrong token. Peers whose IPv4
address cannot be read share one entry. The board remembers up to eight paused
addresses. A bad attempt from one more while all eight are paused starts a 1 s
pause for every address.

`capabilities` lists what this machine can provide. **The board hides any
widget whose capability is missing.** For example, a Mac without GPU stats
just doesn't show the GPU tile.

Known capabilities:

| Capability    | Meaning |
|---------------|---------|
| `stats.cpu`   | CPU load and temperature (temp may be null) |
| `stats.ram`   | Memory use |
| `stats.gpu`   | GPU load / VRAM |
| `stats.disk`  | Disk use |
| `stats.net`   | Network throughput |
| `media`       | Now playing + playback control |
| `shortcuts`   | Can run shortcut actions |
| `claude`      | Claude Code usage and what each session is doing. The board's own pop-up for a session that needs input comes from the `claude` message, not from the reserved `alert` message |
| `transit`     | Metro line status and next departures |
| `github`      | Contribution chart, open work, CI status |
| `lights`      | Smart lights the board can switch |
| `countdowns`  | Days until upcoming events |
| `uptime`      | Whether watched websites are up |
| `media.art`   | Sends album art as binary frames (the board needs no flag for it) |
| `media.lyrics`| Sends `lyrics` messages (synced lyrics on the Music page). Opt-in on the computer: only advertised when the user turned it on |
| `display`     | Sends `display`: whether the computer's monitor is on, so the board can go dark with it |
| `internet`    | Sends `internet`: the computer's connection, on the System page, and takes the `internet` action. Opt-in on the computer (it contacts hosts on the internet): only advertised when the user turned it on |

### `stats`

```json
{
  "v": 1, "type": "stats",
  "data": {
    "cpu":  { "load": 23.5, "temp": null },
    "ram":  { "used_mb": 11234, "total_mb": 32768 },
    "gpu":  { "load": 41.0, "vram_used_mb": 3100, "vram_total_mb": 8192, "temp": 62 },
    "disk": { "used_gb": 412.3, "total_gb": 953.8 },
    "net":  { "up_kbps": 120.4, "down_kbps": 2311.9 }
  }
}
```

Each section is optional. Send only the sections in your capabilities.
Percentages are 0–100. Unknown values are `null`.

The board shows an unknown value as "—", never as 0. For `net`, an `up_kbps` or
`down_kbps` that is `null` or missing is unknown too (its chart gets a gap).

The board's charts hold one sample a second. A message 1.7 to 3 s after the last one fills two
of them, so the last minute stays a minute while a companion sends every 2 s.

### `media`

```json
{
  "v": 1, "type": "media",
  "data": { "playing": true, "title": "…", "artist": "…", "app": "Spotify",
            "position_s": 73, "duration_s": 214, "accent": "#1EBF57" }
}
```

`app` (the player's name) is optional; the board ignores it. `title` and `artist` are at most 95
bytes of UTF-8 each: the board keeps that much and cuts a longer one at a whole character. The
companion cuts them itself before sending.

`{"playing": false}` with no track fields means nothing is playing (it may still carry
`can_volume` and `volume`, which belong to the computer, not the track).

Seeking and volume (optional, backward compatible; absent means "can't" / "unknown"):

| Field        | Type      | Meaning |
|--------------|-----------|---------|
| `can_seek`   | bool      | The player takes a new position: the board may send `seek:<s>` (see `action`). Only sent with a track and a known `duration_s`. |
| `can_volume` | bool      | The computer's output volume can be set: the board may send `volume:<0-100>`. Only sent together with `volume`. |
| `volume`     | int 0–100 | The computer's output volume (system-wide, not the player's). `0` while muted. |
| `shuffle`    | bool      | Shuffle is on. Only sent while the player lets it be changed: the board may send `shuffle:on` / `shuffle:off`. |
| `repeat`     | string    | `off`, `all` or `one` (this track). Only sent while the player lets it be changed: the board may send `repeat:<word>`. Any other word counts as absent. |

A companion sends `true` only where the OS really supports it: today `can_seek` for
Spotify and Apple Music on macOS (AppleScript `player position`) and for Windows media
sessions that report `IsPlaybackPositionEnabled`; `can_volume` on macOS and on
Windows (Core Audio, default output device) when the output has a volume. The board shows
the seek knob and the volume slider only when the matching flag is `true`; without them
the Music page looks as it always did. `shuffle` and `repeat` work the same way, each on its
own: from Windows media sessions that report `IsShuffleEnabled` / `IsRepeatEnabled`, no button
without the field.

`accent` (optional, string) is a colour taken from the current track's album
art, for tinting the Music tab, so the board never has to look at pixels:

- Format: `#` followed by exactly six hex digits, `#RRGGBB` (sRGB). The
  companion sends upper case; receivers must accept either case and treat any
  other shape as absent.
- It is the most prominent *vivid* hue of the cover (greys, near-black and
  near-white are ignored), adjusted so that it reads on a near-black UI: a
  contrast ratio of at least 3:1 against `#121212` (WCAG relative luminance)
  and an HSV saturation of at least 0.30.
- Absent when there is no track, no cover, or no colour in the cover that meets
  the above (a black-and-white cover, say). The board then uses its default
  accent. Absent also means "back to the default" when a previous track had one.
- It only changes with the track. It comes in the same `media` message as the
  new title, before that track's album-art binary frame.

It is a new optional field, so it is backward compatible (no change to `v`):
older firmware ignores fields it doesn't know.

### `lyrics`

Synced lyrics for the track `media` says is playing. Needs the `media.lyrics` capability, which a
companion advertises only when the user turned lyrics on (`[media] lyrics = true`; looking them
up tells lrclib.net the track's artist, title, album and length). Without the capability the board
has no lyrics area and the Music page looks as it always did.

```json
{ "v": 1, "type": "lyrics",
  "data": { "line": "Waiting in a car, waiting for a ride in the dark",
            "next": "Drinking in the lights of the city" } }
```

| Field  | Type   | Meaning |
|--------|--------|---------|
| `line` | string | The line being sung now. `""` in an instrumental gap, before the first line, or when the track has no synced lyrics. |
| `next` | string | The line after it, for a dimmed preview (optional; `""` or absent: none). |

**What is sent: the current line and the next, whenever the line changes, nothing else.** The
alternative, a window of timestamped lines that the board advances from its own extrapolated
position, would make the board do the timing and cope with seeks, pauses and drift; the
companion already follows the player's position, so it does that once and the board stays dumb:
it shows the two strings it was last given. A line changes every 2-5 s, so this is a few tiny
messages a minute (under 400 bytes each), and a seek or pause is right within 0.25 s because the
companion decides. Each string is at most 150 bytes of UTF-8 (the board cuts again to what it can
show: two lines for the current one, one for the next, ending in "...").

- The companion sends `lyrics` only after the `media` message of the track they belong to, and
  `{"line": ""}` for a track with none. The board also drops its lyrics whenever `media` names a
  different track, or none, so a late message can never put one track's words under another.
- Only synced lyrics are used. Instrumental tracks and tracks with plain (unsynced) lyrics send
  nothing but `""` lines: there is nothing to follow.
- The board shows lyrics only for a track whose `line` has been non-empty at least once; for the
  others the Music page is laid out exactly as without lyrics.
- Unknown fields are ignored, as everywhere.

### `claude` (AI agents)

AI coding agents on the computer (Claude Code, omp, ...): Claude Code's plan usage and
what each running session is doing. The board calls the page **Agents**; the message and
capability keep their first name, `claude`. Sent when anything changes and at least every
60 s while the capability is on. Every field is optional; a missing field means "unknown".

```json
{
  "v": 1, "type": "claude",
  "data": {
    "usage": {
      "five_hour": { "pct": 42, "resets_in_s": 7200 },
      "seven_day": { "pct": 18, "resets_in_s": 401000 },
      "seven_day_model": { "label": "Fable", "pct": 3, "resets_in_s": 401000 },
      "age_s": 35
    },
    "sessions": [
      { "id": "3f2a91c0", "agent": "Claude", "project": "bureau", "state": "permission", "detail": "Bash", "age_s": 4 },
      { "id": "77b0e1d2", "agent": "omp", "project": "website", "state": "working", "age_s": 81 }
    ]
  }
}
```

- `usage` is the Claude plan's usage: from Claude Code's status line `rate_limits` (Pro/Max
  subscriptions, after a session's first reply) or from the plan usage omp keeps (`omp usage
  --json`, its Anthropic 5-hour and 7-day windows), whichever reading is newer. It is omitted
  (or `null`) when unknown; each window may be missing on its own. `pct` is 0–100 (used; the
  board also shows what is left), `resets_in_s` is seconds until that window resets, counted
  from when the message is sent; `age_s` is how old the reading is. The board never shows a
  missing window as 0 %.
  - `seven_day_model`: optional, a weekly limit on one model (Claude's usage screen lists it
    under the plan-wide weekly limit), with `label` (≤ 15 bytes, the model's name). Only omp
    reports it today; without a `label` the board leaves it out. Older boards ignore it.
  - Pace, optional, on `five_hour` and `seven_day` only: the companion's forecast from the
    readings it has kept (the recent rate, or the average since the window began), so the
    board stays dumb. `eta_s` (≥ 0): at this rate the window reaches 100 % in this many
    seconds, counted from when the message is sent and before it resets; the board shows
    "Runs out ~14:32" (the clock time when it knows the time, else "in 1 h 40 min").
    `lasts`: `true` when it won't run out before the reset ("Lasts until reset"). At most one
    of the two; neither means "too early to tell" (or the reading is more than 15 minutes
    old), and the board shows nothing, never a guess.
- `tokens`: optional, Claude Code's token totals counted by the companion from its local
  transcripts (input + output + cache-creation tokens; cache reads are not counted). Counts
  only: no text, no paths. Absent when unavailable (no transcripts, nothing in the last 7
  days, or `token_stats = false`), and the board then hides the widget, never showing 0.
  - `days`: exactly 7 whole numbers, the computer's local days, oldest first, today last.
    Anything else and the board ignores `tokens` altogether. The numbers can pass 2^31:
    the board reads them as 64-bit.
  - `models`: optional, up to 3 `{ "name", "tokens" }` by their total over those 7 days
    (`name` ≤ 15 bytes, e.g. `Opus 4.5`).
- `sessions`: up to 4, most urgent first (`permission`, `question`, `input`, `working`, `done`).
  - `id`: first 8 hex characters of the session id, named back in `show:<id>`. The board keeps
    it only whole: one longer than 8 bytes or with a control character is dropped (the session
    is still shown, without its Show button).
  - `agent`: optional, ≤ 15 bytes: which AI tool the session belongs to (`Claude` for
    Claude Code, `omp`). Shown next to the session; older boards ignore it, older companions
    don't send it.
  - `project`: last path component of the session's working directory, ≤ 31 bytes.
  - `state`: `working` (a prompt is being handled), `permission` (Claude is waiting
    for a permission decision), `question` (Claude asked the user something: the
    AskUserQuestion tool, or an MCP server asking for input), `input` (Claude finished
    and is waiting for the user), `done` (finished recently). Unknown states are
    ignored by the board. `question` was added later: a board from before it leaves
    such a session out.
  - `detail`: optional, ≤ 23 bytes. For `permission`, the tool name only (e.g. `Bash`);
    tool arguments and prompt text are never sent.
  - `age_s`: seconds since the session entered this state.
  - `can_show`: optional, only ever `true`: the companion knows this session's terminal
    window and `action` `agent` / `show:<id>` can bring it to the front (Windows today). The
    board shows a "Show" button on the row only then; older boards ignore the field.
  - A session that is `input` (its turn ended) is sent as `done` once its terminal window
    has been in front, because it no longer needs you; `permission` and `question` stay
    until answered.
- An empty `sessions` array means no active session. Sessions are dropped after
  they end, or after 30 minutes without any event; one that waits for you
  (`permission`, `question`, `input`) stays up to 8 hours.
- The board cannot answer a permission prompt or a question; it only shows state, and can ask
  the computer to bring a session's terminal to the front (`can_show`).

(Earlier drafts of this section had `session_pct`, `weekly_pct` and `resets_at`;
no released firmware or companion implemented them.)

### `transit`

```json
{
  "v": 1, "type": "transit",
  "data": {
    "lines": [
      { "id": "1", "status": "normal" },
      { "id": "2", "status": "alert", "text": "Service disruption between …" }
    ],
    "departures": [
      { "route": "24", "label": "Sherbrooke O", "minutes": [3, 12, 25] }
    ]
  }
}
```

Sent about once a minute. Both lists are optional; one that is missing or empty
hides its half of the tab.

- `lines`: `id` is the metro line number (`1`, `2`, `4`, `5` in Montréal).
  `status` is `normal`, `alert` or `unknown`; `text` says what is wrong, already
  in English (French when STM has no English text). The board keeps the first 4
  lines, `id` up to 3 bytes and `text` up to 255 bytes of UTF-8; the companion fits
  both to those bytes before sending.
- `age_s` (optional, whole seconds, 0 or more): how old this reading was when it was sent (the
  companion counts departures down between two calls to the service). The board adds the time since
  the message came, and from 150 s shows the reading as old, not "Live". With `departures` in the
  message it is their age; metro status alone counts only once it is late (STM's is read every five
  minutes). The Transit app's calls are rationed, minutes apart: its age is sent only once a call is
  late, or past ten minutes. Missing means 0.
- `departures`: at most 6. `minutes` holds up to 3 whole minutes from now,
  soonest first; an empty list means nothing is coming. The board keeps `route` up
  to 7 bytes and `label` up to 39 bytes of UTF-8.

The board cuts longer text at a character boundary.

### `github`

```json
{
  "v": 1, "type": "github",
  "data": {
    "user": "octocat", "total": 1284, "streak": 12,
    "weeks": ["0123400", "1102310", "21"],
    "counts": { "prs": 3, "reviews": 1, "issues": 5 },
    "ci": [{ "repo": "bureau", "status": "success" }]
  }
}
```

Sent about every five minutes. Every field is optional.

- `weeks`: up to 20, oldest first. Each is a string with one digit per day,
  `0` (nothing) to `4` (most). The last one is the current week and is shorter.
- `counts`: open pull requests by the user, reviews requested from them, issues assigned to them.
- `ci`: up to 4. `status` is `success`, `failure`, `running` or `unknown`.

The board keeps `user` up to 39 bytes and each `repo` up to 31 bytes of UTF-8, cut at a
character boundary.

#### `repos` and `minutes` (overview and repository pages)

Two more optional fields, added with the GitHub tab's overview and repository pages. A board
without them ignores them; a board that gets no `repos` draws the page it always drew (the
chart, `counts`, `ci`), so an older companion changes nothing.

```json
{
  "v": 1, "type": "github",
  "data": {
    "user": "octocat",
    "repos": [
      { "id": "r0", "name": "bureau",
        "ci": { "main": "success", "branch": "running", "branch_name": "feat/github-tab", "age_s": 240 },
        "prs_need_you": 2, "issues_for_you": 3,
        "prs": [ { "id": "r0:41", "number": 41, "title": "Add the repository page",
                   "ci": "success", "review": "approved", "age_s": 7200 } ],
        "labels": { "open": 12, "assigned": 4, "triage": true, "needs_triage": 2,
                    "ready_for_agent": 3, "ready_for_human": 1, "needs_info": 0 },
        "release": "v0.4.12", "last_commit_age_s": 5400,
        "firmware": { "latest": "0.4.12", "board": "0.4.11" } },
      { "id": "r1", "name": "website" }
    ],
    "minutes": { "github": { "used": 1240, "included": 3000 } }
  }
}
```

- `repos`: up to 6, in the order the person listed them (the tiles' order). A repository the
  companion could not read is sent with only `id` and `name`: the board shows "—", never 0.
  Any field below can be missing for the same reason.
  - `id`: 1-7 ASCII letters, digits, `-` or `_` (the companion's own short name; an entry with
    any other id is dropped). `name`: the repository's name without the owner, 31 bytes.
  - `ci`: `main` (the default branch's latest workflow run) and `branch` (the latest run on any
    other branch) are `success`, `failure`, `running` or `unknown`; `branch_name` 23 bytes;
    `age_s`: how long ago the newest of the two started, seconds (0 to 10^9).
  - `prs_need_you`: open pull requests by the user plus those that ask them for a review.
    `issues_for_you`: open issues labelled `ready-for-human` plus those assigned to the user.
    Counts are 0 to 10^9.
  - `prs`: up to 3 of those pull requests, newest first. `id` is `<repo id>:<number>` (1-15
    ASCII letters, digits, `:`, `-`, `_`; else the entry is dropped, so the companion leaves out
    a pull request whose id would be longer); `title` 47 bytes; `ci` as above;
    `review` is `approved`, `changes`, `review` (a review is needed), `draft` or `none`;
    `age_s` as above. Tapping one sends `action` `github` / `pr:<id>`.
  - `labels`: `open` (open issues), `assigned` (assigned to the user), and the triage label
    counts `needs_triage`, `ready_for_agent`, `ready_for_human`, `needs_info`. `triage` is true
    when the repository has any of those four labels; the board then shows the four counts,
    otherwise `open` and `assigned`.
  - `release`: the latest release's tag, 15 bytes. `last_commit_age_s`: the last commit on the
    default branch. `firmware`: sent only for the repository that publishes the board's
    firmware (`[github] firmware_repo`): `latest` is the newest release's version (15 bytes);
    `board` (15 bytes) is optional, the board uses its own version when it is missing.
- `minutes`: `github.used` is the month's GitHub Actions minutes so far, `github.included` the
  plan's allowance when the person set it (0 to 10^9, both optional). Missing = unknown, shown as
  "—". There is no `blacksmith` key: Blacksmith offers no API (see the GitHub tab spec). The
  companion sends `minutes` only when `[github] minutes = true` (off by default): the usage
  endpoints need a classic token, and nobody should widen a token just for this meter.
- Ages are as of sending; the board adds the time since the message arrived.
- With six repositories the contributions tile is left out (it takes a tile's place).

The board names a pull request, never a URL: see `action` kind `github`.

### `lights`

```json
{
  "v": 1, "type": "lights",
  "data": { "lights": [
    { "id": "desk", "name": "Desk lamp", "kind": "light", "on": true, "brightness": 80, "can_on_off": true,
      "can_color": true, "color": "#FF7A00",
      "scenes": [{ "id": "s0", "name": "Sunrise" }, { "id": "s1", "name": "Aurora" }] },
    { "id": "bedroom", "name": "Bedroom", "kind": "light", "on": null, "can_on_off": true },
    { "id": "tv", "name": "TV strip", "kind": "light", "on": null, "link": "unreachable" },
    { "id": "movie", "name": "Movie time", "kind": "scene" }
  ] }
}
```

Sent when anything changes. The board keeps the first 6. `on` is `null` when the
state isn't known. `brightness` (1–100) is present only for lights that can be
dimmed; the board clamps a number outside that range into it (`0` is shown as
1, never as "off": that is what `on` says). A `scene` is a button with no state.

`id` is what the board sends back in `action`, so the board has to keep it
exactly: **at most 23 bytes of UTF-8, no control characters**. A light whose id
is longer (or isn't valid UTF-8) is not shown at all, and doesn't count towards
the 6: cut to fit, it would be shown, and every tap would name a light the
companion doesn't have. `name` is only shown; it is cut to 31 bytes.

"Control characters", for every id the board sends back (lights, groups, shortcuts), means
C0 (U+0000–U+001F), DEL (U+007F) and C1 (U+0080–U+009F). The companion never sends an id
with any of them. The board itself refuses an id with C0 (except a line feed) or DEL, and lets C1
through. The companion's text limits are slots of the board's
(`companion-rs/crates/bureau-core/src/board_slots.rs`); for every message type with text the board keeps,
`protocol/fixtures/<type>/full-slots.json` has a value of exactly each limit.

`can_on_off` (optional, lights only): the companion takes `<id>:on` and `<id>:off`
actions as well as `<id>:toggle`. The board then shows a light whose state isn't
known as two buttons, On and Off, instead of a toggle that would be a guess. Older
companions leave it out and only ever get `toggle`. A light that can't report its
state (Apple Home) is always sent with `"on": null`: what was last sent is not its
state.

`link` (optional, only with `"on": null`) says why the state isn't known, for a
light that does report its state (Govee):

- `"searching"`: the companion has just started and hasn't heard from the light yet.
- `"unreachable"`: the light hasn't been found on the network, or has stopped answering.

Without `link`, a `null` state means the light can't report one (Apple Home through
Shortcuts). The board ignores `link` on a light with a known state and ignores
values it doesn't know. The board sends no actions for a light with a `link` (it
shows what to check instead); if one arrives anyway, it is only settled by the
light reporting the asked state, otherwise it times out as "No response".

Colour and scenes (optional, lights only, never on a `scene`; older boards ignore them):

| Field       | Type   | Meaning |
|-------------|--------|---------|
| `can_color` | bool   | The companion takes `<id>:rgb:RRGGBB` and `<id>:ct:<kelvin>` (see `action`). Sent for Govee lights. |
| `color`     | string | The colour the light shows, `#RRGGBB` (receivers accept either case). Only with a known state, and only while it shows a colour. |
| `kelvin`    | int    | The white the light shows, 2000–9000 K. Only with a known state, and only while it shows a white. Never together with `color`; a board that gets both keeps `color`. |
| `scenes`    | array  | Up to 8 of the light's own scenes, `{ "id", "name" }`. `id` is the companion's short name for it (1–7 ASCII letters, digits, `-` or `_`; a scene with any other id is not shown) and is what the board sends back as `<id>:scene:<scene id>`. The companion derives it from the scene itself, so it stays the same when the list is fetched again, and an id from an older list names the same scene or none (`action_result` `unknown id`), never another one. `name` is only shown and is cut to 23 bytes. |
| `via`       | string | How the companion reaches the light. `"bluetooth"`: through the computer's Bluetooth, so a light that isn't answering is out of range, off, or held by the Govee app, and the board says so instead of pointing at LAN Control. Other values are ignored. |

Absent `color` and `kelvin` mean "unknown" (the light is off the network, or shows a scene
the LAN status can't describe), never black. A Govee light reports its colour or white over
the LAN, so a colour change is confirmed like any other: the board shows it pending until
`color` (within a few steps per channel) or `kelvin` (within 100 K) agrees. A scene can't be
confirmed that way; the board shows it as sent, and `action_result` says whether Govee took it.

Govee scenes come from Govee's cloud (developer API), so a companion only sends `scenes`
for lights set up by device id, once their model is known, and with a Govee API key. Which
scenes: the ones named in the light's `scenes` setting in config.toml, else the user's DIY
scenes and then Govee's, up to 8.

Groups (optional, older boards ignore it and show the entry as a plain light): an entry
that stands for several lights, which the companion switches together, carries

| Field   | Type   | Meaning |
|---------|--------|---------|
| `group` | object | `{ "count": 2, "on": 1, "missing": 0 }`: members (1–8), members on, members not answering (`on` and `missing` are 0 to `count`). |

The rest of the entry is derived by the companion from the members that answer:

- `on`: `true` when every reachable member is on, `false` when every reachable member is off,
  `true` with `group.on` below `count - missing` when they differ. `null` with `link` when no
  member answers (`"unreachable"`, unless every member is still `"searching"`); `null` without
  `link` when a member can't report its state.
- `brightness`: the average of the lit members that report one; absent when none does.
- `can_on_off`: always `true` on a group. `can_color`: `true` when every member takes colours.
- `color` / `kelvin`: only when every lit member shows the same value (within the tolerances
  above); otherwise absent, which means unknown.
- `scenes` and `via` are never on a group (a scene belongs to one light).

An action on a group's id goes to every reachable member. `toggle` on a mixed group turns all
members on; the board's group card never sends `toggle` but an explicit `<id>:off` (every
reachable member is on) or `<id>:on`. `action_result` is `ok` when every member took it, else
`ok:false` with `error` such as `"1 of 2 failed"`. The board treats an `on` request as
settled when `group.on` equals `count - missing`, an `off` request when `group.on` is 0.

Hiding (optional, only from companions that take `hide` and `show`): the top-level `all`
lists every entry, shown or hidden, in order:

```json
"all": [ { "id": "living", "name": "Living room", "hidden": false, "group": true },
         { "id": "attic", "name": "Attic", "hidden": true, "group": false } ]
```

Up to 16 entries `{ "id", "name", "hidden": bool, "group": bool }`; a companion sends no more,
and a board ignores the ones past the 16th. A companion that has more than 16 keeps every entry
that is on the board and drops the last of the others. `hidden` means "not on the board": an
entry the user did not hide but that comes after the sixth shown is reported `hidden: true`, so
the board's count of shown entries always matches `lights`, and hiding one of six lets the next
one slide in. `id` follows the rule for light ids above (an entry
whose id breaks it is skipped by the board); `name` is cut like a light's. `lights` still holds
only the entries that are shown (at most 6). A board that gets `all` shows an Edit button; one
that doesn't (an older companion never sends it) shows none, and an older board ignores `all`.
The board keeps `all` in memory only. Its switches send `<id>:hide` / `<id>:show` (see
`action`, kind `light`); the companion then records the choice in its own settings
(`[light_board] hidden`) and sends `lights` again, with `all`. `show` while 6 entries are shown
is refused with `action_result` `error: "board full"`. Otherwise the result is `ok`, also when nothing
changes (hiding an entry that is already hidden); an id not in `all` is `unknown id`. A group
entry has `kind: "light"`, like any light.

### `countdowns`

```json
{ "v": 1, "type": "countdowns",
  "data": { "events": [{ "title": "Client launch", "days": 22, "date": "2026-12-15" }] } }
```

Up to 6, soonest first. `days` is whole days from today (`0` = today); past events are
left out, so it is never negative. An event without a `days` number is shown with "—"
(the companion always sends it). The board keeps `title` up to 63 bytes of UTF-8, cut at
a character boundary; the companion fits titles to those 63 bytes itself (at a whole
character), so what it sends is what the board shows.

`date` (`YYYY-MM-DD`, the event's own day; optional) lets the board count the days itself once its clock is
set, so "Tomorrow" becomes "Today" at its own midnight, also with the PC off. An event whose `date` has
passed shows "—" until the next message leaves it out. Without a whole `date`, or before the clock is set,
the board shows `days`.

### `uptime`

```json
{ "v": 1, "type": "uptime",
  "data": { "sites": [{ "name": "Client A", "up": true, "state": "up", "ms": 182 },
                      { "name": "Staging", "up": false, "state": "error", "ms": 10004 }] } }
```

Up to 6. `ms` is how long the check took. The board keeps each `name` up to 31 bytes of
UTF-8, cut at a character boundary.

`state` (optional, string) says what the check found:

- `up`: the site answered with a normal page (HTTP 200–399, after redirects) within 10 s.
- `down`: the site itself failed: an HTTP error status (400–599), the connection was
  refused or reset, or the TLS handshake / certificate check failed. Visitors would get
  an error too.
- `error`: the check could not tell: the name did not resolve (DNS), nothing answered
  within 10 s (timeout), the computer's own network was unreachable, or another failure
  on the companion's side. The board shows "Check failed" in a neutral colour, without
  the "down" alarm.

`up` is still sent, `true` exactly when `state` is `up`, for boards that predate `state`
(they show `error` as down). A board that gets no `state`, or one it doesn't know, goes
by `up`.

### `display`

```json
{ "v": 1, "type": "display", "data": { "on": false } }
```

The computer's monitor went dark (`false`: turned off by Windows, or the computer is about to
sleep) or came back on (`true`). Sent after `hello` and on each change; a dimmed monitor counts as
on. A message without a boolean `on` changes nothing.

With "Sleep with the computer" on in the board's settings, `false` turns the board's screen off and
`true` lights it. A touch still wakes the board while the monitor is off. The board keeps the last
value when the companion disconnects, so a computer that slept right after its monitor doesn't
light the board by going away.

### `mic`

```json
{ "v": 1, "type": "mic", "data": { "muted": true } }
```

Whether the computer's microphones are muted, for the shortcuts with `"shows": "mic"` (see
`config`): `true` when every one in use is, `false` when at least one is live, `null` when it can't
be read. Only sent while such a shortcut is configured, after `hello` and on each change, whoever
made it. The board marks the key "Muted" or "Live", and nothing when it is `null`.

### `internet`

```json
{ "v": 1, "type": "internet",
  "data": { "online": true, "latency_ms": 12.4, "jitter_ms": 1.8, "loss_pct": 1.7,
            "hist": [12, 13, null, 12], "since_s": 187200,
            "last_drop": { "ago_s": 187200, "for_s": 95 },
            "today_mb": 8420.5, "month_mb": 213400.0,
            "speed": { "down_mbps": 486.2, "up_mbps": 52.7, "ping_ms": 9.8, "age_s": 5400 },
            "test": "running" } }
```

The computer's connection, with the `internet` capability: every 5 s while the board's screen is
lit. Every value may be `null` or missing: unknown, drawn as "—".

| Field | Meaning |
|---|---|
| `online` | The last tries to connect got through |
| `latency_ms`, `jitter_ms` | Time to open a connection, and how much it varies, over `hist` |
| `loss_pct` | The share of `hist` that got no answer |
| `hist` | The last samples in ms, oldest first, at most 60 (one every 5 s); `null` for one without an answer |
| `since_s` | How long it has been as `online` says |
| `last_drop` | When the connection last dropped and for how long; `null` when it hasn't since the companion started counting |
| `today_mb`, `month_mb` | What the computer sent and received (10⁶ bytes), its own network included |
| `speed` | The last speed test that finished, `age_s` ago |
| `test` | Optional: `running`, or `failed` for a last test that did |

### `action_result`

What became of an `action` the board sent. Optional: a companion that doesn't send it
leaves the board as it was (shortcuts say "Sent").

```json
{ "v": 1, "type": "action_result",
  "data": { "id": "vscode", "kind": "shortcut", "ok": true } }
{ "v": 1, "type": "action_result",
  "data": { "id": "seek:73", "kind": "media", "ok": false, "error": "timed out" } }
```

| Field   | Type   | Notes |
|---------|--------|-------|
| `id`    | string | The `id` of the action, exactly as the board sent it. |
| `kind`  | string | `shortcut`, `light`, `media`, `agent`, `github` or `internet`. (`alert` is reserved and gets no result.) |
| `ok`    | bool   | `agent`: the session's window was brought to the front. `shortcut`: the app, URL, key press or command was **started** (it did not fail to launch; nothing waits for it to finish, so the board says "Started", never "Done"). `media` / `light`: the player or light integration took the request. `internet`: the speed test **started**; how it goes is in `internet`. |
| `error` | string | Only with `"ok": false`, optional. A short reason, at most 40 bytes of UTF-8. |

Use one of these reasons when it fits (anything else is shown as sent): `unknown id`,
`not found`, `permission denied`, `timed out`, `not supported`, `no player`,
`player refused`, `out of range`, `missing dependency`, `not configured`, `too soon`,
`failed`. A reason never contains a path, command line, URL or
anything else from the companion's config.

Sent once per action, normally within a second; the board ignores a result that comes
more than 5 s after the tap, and ids it didn't send. Unknown action kinds and malformed
actions get no result.

### `alert` (reserved, not implemented)

**Nothing implements this message.** No companion sends it, and the firmware
ignores it like any other type it doesn't know: it shows nothing and never
sends an `action` of kind `alert`. The shape below is only reserved for a
possible later version; do not build on it. (What the board shows when a
Claude Code session needs input comes from the `claude` message.)

```json
{
  "v": 1, "type": "alert",
  "data": { "id": "a1", "title": "Claude Code", "body": "Waiting for your input",
            "level": "info", "actions": [{ "id": "focus", "label": "Show" }] }
}
```

As drafted: `level` is `info`, `warn` or `error`, and a tap on an action would
come back as an `action` of kind `alert`.

### `config`

Board-side settings the companion pushes.

```json
{ "v": 1, "type": "config",
  "data": { "shortcuts": [{ "id": "vscode", "label": "VS Code", "icon": "code" }] } }
```

`lang` (`en` / `fr`) was sent by older companions and is ignored: the board is English only.

`shortcuts`: the board keeps the first 6. `id` is what the board sends back in
`action`: **at most 23 bytes of UTF-8, no control characters**. A shortcut whose
id is longer (or isn't valid UTF-8) is not shown at all, and doesn't count
towards the 6, for the reason given under `lights`. `label` is optional (the id
is shown without one) and cut to 23 bytes.

`shows` (optional): `"mic"` on a shortcut that mutes the microphone. The board draws a microphone
on that key and marks it with the state from `mic`. Any other value is ignored.

`icon` is **legacy**: the companion still sends it (from `[[shortcuts]] icon`, cut
to 23 bytes) but the board never reads it (`hub_parse_shortcuts` keeps only `id`,
`label` and `shows`), and the example messages in `protocol/fixtures/config/` leave it out. The
board draws an icon when the `id` contains a word it knows (`code`, `terminal`,
`lock`, `mute`, `git`, `browser`, `music`, …) and the label's initial otherwise.

### `pair`

Instead of a `hello`, as the first message on a new connection, to pair this
computer with the board:

```json
{ "v": 1, "type": "pair",
  "data": { "code": "482913", "companion": { "name": "Alex's MacBook Pro", "version": "0.1.0", "os": "macos" } } }
```

- `code`: the six digits the board is showing (Settings > Computer > Pair a
  computer; the board also shows it by itself while nothing can sign in).
- `companion.name`: what the board lists this computer as (≤ 31 bytes kept).
  Pairing again under the same name replaces that computer's token.

The board answers `paired` or `error`, then closes the connection either way;
the companion reconnects with a `hello` carrying the new token. Rules:

- Pairing happens on the TLS listener only. Port 80 has no `/ws` (the handshake gets `403`);
  firmware from before that answered a plaintext `pair` with `error` `tls_required`.
- A code works only while it is on the board's screen, for 2 minutes, once.
  Closing the screen ends it.
- After 5 wrong codes the code is burned and no new one can be shown for 60 s
  (`pair_locked`). A wrong code also starts its sender's 1 s pause described
  under `hello`, and a `pair` sent during that pause is closed without an answer.
- The board keeps up to 4 paired computers; a fifth replaces the oldest. A
  computer can be unpaired on the board (Settings > Computer).
- `bureau pair` finds the board with an mDNS query for `_bureau._tcp`, asks for
  the code and stores the token in the OS keychain.
- Over TLS: when the board's mDNS record says `tls=<port>` (or, without mDNS, it answers on the
  configured `tls_port`), `bureau pair` first reads the certificate the board presents, prints its
  fingerprint and asks the person to confirm it matches the one under the code on the board's
  screen. It then sends `pair` over `wss://` trusting that certificate alone and binds the
  saved token to the pin. If TLS is unavailable, `bureau pair` refuses: there is no plaintext
  pairing (ADR 0003).

## Binary frames

A binary WebSocket frame from the companion carries an image. It starts with an
8-byte header (numbers little-endian), then the pixels:

| Bytes | Meaning |
|-------|---------|
| 0–1   | `BA` |
| 2     | Kind. `1` = album art for the current track |
| 3     | Pixel format. `1` = RGB565, two bytes per pixel, little-endian, row by row |
| 4–5   | Width |
| 6–7   | Height |

Width and height are at most the board's `art_max` from `welcome` (352 on current
firmware: the Music page's artwork size, so a 352 x 352 cover is drawn 1:1; that frame is
8 + 247,808 bytes). A board that sends no `art_max` takes at most 240, so companions send
their default size (200) to it. A frame with width and height 0 and no pixels means
"no image": the board removes the cover.

What the board does with a frame that isn't a cover it can show:

- Width or height 0 or above `art_max`, or a length that isn't 8 + width × height × 2:
  the cover is removed (as for "no image").
- A kind or pixel format it doesn't know, fewer than 8 bytes, or no `BA` at the start:
  ignored; the cover stays as it was.
- Longer than the largest album-art frame (8 + `art_max` × `art_max` × 2 bytes), or sent
  before a valid `hello`: the frame is not read and the board closes the connection (see
  "Frame limits").

## Board → companion

Every message below has example files in
[`protocol/fixtures/board/<type>/`](protocol/fixtures/README.md). The firmware's host tests build
each one with the board's own code and must get the file back exactly; the companion parses them,
and the mock board's checks for them find nothing wrong.

### `welcome`

```json
{ "v": 1, "type": "welcome",
  "data": { "firmware": "0.4.8117", "screen": { "w": 800, "h": 480, "on": true }, "art_max": 352,
            "trial": false } }
```

`trial` (optional): `true` while the firmware that runs was just installed and is not kept yet, so
any restart brings the old one back; `false` once it is kept. Absent: the board is older and
doesn't say (which is not `false`). See "What became of an update".

`screen.on` (optional): whether the screen is lit now; see `screen`. Absent on older firmware,
which never says: the companion then counts it as lit.

`art_max` (optional): the largest album-art side this board accepts (see "Binary frames").

### `paired`

The answer to a right `pair` code:

```json
{ "v": 1, "type": "paired", "data": { "token": "9f2c…(64 hex digits)…", "board": { "name": "bureau" } } }
```

- `token`: 32 random bytes from the board's hardware RNG (`esp_fill_random`), as
  64 lower-case hex digits. The board keeps it in its flash (NVS); the companion
  keeps it in the OS keychain. It is sent once, and only over TLS (`pair` on any
  other connection gets `tls_required`; see docs/SECURITY.md).
- `board.name`: the board's mDNS hostname.

### `error`

```json
{ "v": 1, "type": "error", "data": { "code": "bad_token" } }
```

`code` is always present. `by` (optional, string, ≤ 31 bytes) comes only with `replaced`
and `busy`: the other companion's `companion.computer`, when it sent one (see "Connection
lifecycle"); the companion reads it to say which computer has the board. `busy` also has the
board's `firmware` and `trial`, as in `welcome` (both optional: older boards leave them out), so
that a companion following an update needn't take the board from the one in place. `message`
(optional, string) may carry a human-readable detail; the firmware never sends it, so a
receiver must not count on `message`.

After sending `error` the board closes the connection. Codes: `bad_token`,
`bad_version`, `hello_required`, `replaced` (another companion signed in; sent to
the old connection), `busy` (answer to a `hello` with `yield` while another companion
is online), and for `pair`: `bad_code` (wrong code),
`pair_closed` (no code on screen, or it expired or was used), `pair_locked`
(too many wrong codes, wait a minute and show a new code), `pair_storage`
(the board could not persist the pairing), and `tls_required` (use the TLS listener).

### `action`

```json
{ "v": 1, "type": "action", "data": { "kind": "shortcut", "id": "vscode" } }
```

| `kind`     | `id` examples | Meaning |
|------------|---------------|---------|
| `shortcut` | any shortcut id from `config` | Run that shortcut |
| `media`    | `play_pause`, `next`, `prev`, `seek:73`, `volume:40` | Media control. `seek:<s>`: jump to that second of the track (only sent when `media` said `can_seek` and the duration is known); `volume:<n>`: set the output volume, 0–100 (only when `can_volume`); `shuffle:on` / `shuffle:off` and `repeat:off` / `repeat:all` / `repeat:one` (only when `media` had `shuffle` / `repeat`). |
| `agent`    | `show:<session id>` | Bring that agent session's terminal window to the front, with the id from `claude` `sessions` (only sent for a session with `can_show`). Result: `ok` means the window was raised; `unknown id` for a session the companion doesn't know, `not supported`, `not found` (the terminal is gone), `permission denied` (Windows refused to raise it), `too soon` (at most one a second). The board shows "Started" or "Failed · reason", like a shortcut. |
| `alert`    | `<alert id>:<action id>` | Reserved, never sent: see `alert` (not implemented) |
| `github`   | `pr:r0:41` | Open that pull request in the computer's browser, with the `id` from `github` `repos[].prs[]`. The companion looks the id up in the last `github` it sent and opens that pull request's URL itself (the same way it opens a `url` shortcut); `unknown id` for one it does not know (a list that changed since), `not supported` when it can't open a page. The board shows "Opened on computer" or "Failed · reason". |
| `internet` | `speedtest` | Start a speed test (only with the `internet` capability). Results: `ok` means it started; `too soon` within a minute of the last one or while one runs. The companion picks the server. |
| `light`    | `desk:toggle`, `desk:on`, `desk:off`, `desk:bri:60`, `desk:rgb:FF7A00`, `desk:ct:2700`, `desk:scene:s0`, `movie:run` | Switch a light, turn it on / off (only sent when `lights` said `can_on_off`), set its brightness (1–100), set its colour (exactly 6 hex digits) or white (2000–9000 K; both only when `can_color`, and both turn the light on), start one of its `scenes`, run a scene button; `<id>:hide` / `<id>:show` take an entry off the board or put it back (any id in `all`, see `lights`) |

The board only ever *names* something: an `id` is looked up in the companion's
own config (or, for `media`, must be one of the three commands, one of the
`shuffle:` / `repeat:` words above, or `seek:` / `volume:`
followed by 1–6 ASCII digits, which the companion checks: a seek within the current
track's duration, a volume of at most 100, and only where the matching `can_*` flag
holds). The companion never runs, opens or passes to a shell anything the board sends,
and ignores ids it doesn't know. A failed action is logged and reported in
`action_result`; it doesn't drop the connection. A shortcut runs at most once a second,
whoever asks; a repeat within that second gets `ok: false`, `error: "too soon"`.

While a volume slider is dragged the board sends at most 4 `volume:` actions a second,
and one more on release. After a seek, volume, shuffle or repeat change it shows the new value as
pending until a `media` message agrees (or 3–4 s pass).

### `diag`

Board health, for `bureau board-info`. Sent a few seconds after `welcome`, then every
60 s while the companion is connected. Every field is optional; missing means unknown.

```json
{ "v": 1, "type": "diag",
  "data": { "firmware": "0.4.8117", "uptime_s": 3600,
            "heap": { "internal_free": 61234, "internal_min_free": 40112, "internal_largest": 30720,
                      "psram_free": 6815744, "psram_min_free": 6291456 },
            "httpd_stack_free": 2100, "lv_objects": 1075, "rssi": -58, "reset_reason": "poweron" } }
```

- `heap`: bytes. `internal_*` is the ESP32's internal RAM (free now, lowest since boot,
  largest free block); `psram_*` the external PSRAM (free now, lowest since boot).
- `httpd_stack_free`: bytes of the web server task's stack never used (high-water mark).
- `lv_objects`: LVGL objects on the screen and its top layer.
- `rssi`: Wi-Fi signal of the access point, dBm.
- `reset_reason`: why the board last restarted: `poweron`, `external`, `software`, `panic`,
  `int_wdt`, `task_wdt`, `wdt`, `deepsleep`, `brownout`, `sdio`, `usb`, `jtag`, `efuse`,
  `power_glitch`, `cpu_lockup` or `unknown`.

The companion keeps the last one (in `board-diag.json` in its config folder) and
otherwise ignores it; nothing in it is secret.

### `screen`

```json
{ "v": 1, "type": "screen", "data": { "on": false } }
```

The board's screen went dark (`false`: asleep, at night, idle) or came back on (`true`). Sent on
each change, never before `welcome`, whose `screen.on` gives the state at sign-in. It is repeated
with every `diag`, in case one was lost, so the same value twice in a row is normal.

While the screen is dark the companion:

- holds album covers back (only the latest is kept), and sends that one on waking;
- sends `stats` every 2 s instead of every second, still well inside the board's 5 s;
- asks the media player at most every 2 s;
- sends every other message as usual (an agent asking for you in `claude` may light the screen).

When the screen comes back on it sends `stats`, any `media` news and the held cover at once. A
companion may ignore `screen` and send as if the screen were always lit.

### `forgot`

```json
{ "v": 1, "type": "forgot", "data": {} }
```

After 5 s without a message the board takes the computer for offline and drops what it was told
(stats, media, cover, lyrics, lights, agents, transit, GitHub, countdowns, websites, mic,
internet). When a message then arrives in the same session (a Wi-Fi stall, say), the board sends
`forgot`, once for each time it dropped anything. It is never sent before `welcome`, nor for what was
dropped in an earlier session: a new session starts from nothing on both sides.

The companion then sends everything again as after `welcome`: each feed's current message, changed
or not, and the cover. It doesn't ask its internet sources again for that. Nothing it sends for it
is news: the board raises no second alert for an agent that was already waiting in this session.
Companions that predate `forgot` ignore it.

## Shopping list (HTTP)

Separate from the WebSocket protocol above: the board also serves a small page
and API for its shopping list, so a phone can edit it without the companion.

| Request | Body | Reply |
|---|---|---|
| `GET /` | | The page |
| `GET /api/shopping` | | `{"items":[{"id":1,"text":"Milk","done":false}]}` |
| `POST /api/shopping` | One command (below) | The list, as above |

Commands are plain text, with a tab between the word and its argument:
`add<TAB>text`, `toggle<TAB>id`, `remove<TAB>id`, `clear` (removes ticked items).
An item's `id` (1 to 65535) never changes while the board runs; its position can. Ids start
at a random number each time the board starts, so one from before a restart almost never names another item.
A command about an item that is gone, or an unknown one, changes nothing and gets the list.
Text is cut to 47 bytes and the list holds 40 items. A command that is refused gets a status
and one plain sentence instead of the list, and changes nothing:

| Status | Why |
|---|---|
| 400 | `add` with no text |
| 409 | `add` to a full list |
| 413 | The body is longer than 199 bytes |
| 429 | Too fast: after 10 commands at once, 2 a second, all phones together |

Every answer of the page and its API closes the connection.

These requests need **no token**. Anyone on the network can read and edit the list.

### Host header (DNS rebinding)

Every request to the board's web server (the page, the API, the WebSocket
handshake) is checked against its `Host` header, so a web page on another site
that re-points its own domain at the board's address ("DNS rebinding") gets
nothing. Accepted: `<hostname>.local` (default `bureau.local`), the bare
`<hostname>`, and the board's current IP address, each with or without a
trailing dot and a `:port`; also no `Host` header at all (non-browser tools).
Anything else gets `421 Misdirected Request`. For the WebSocket the check
applies only when the handshake carries an `Origin` header (a browser), and the
answer is then `403`; the companion sends none and may use any name. Browser POSTs
must also have an `Origin` that matches `Host`.

## Firmware update (HTTP)

`POST /update` with a firmware image as the body and a companion token (paired
or menuconfig) in an `X-Bureau-Token` header. The board writes the image to its
spare firmware slot, checks it, replies, and restarts. A wrong token gets `401`;
a board with no token at all gets `403`. The update routes reject browser requests
carrying `Origin`, `Sec-Fetch-Mode` or `Sec-Fetch-Site` with `403`. A body that
isn't firmware for this board gets `400`. A companion with
the board's certificate sends all of this over HTTPS on port 443 (see "TLS"); port 80 answers
`/update*` with `403` (secure connection needed). The request's token signs its socket in (no
5 s deadline; a 12 s receive timeout), so a slow upload isn't cut. A refused upload is closed,
never read to its end. Only one image is written at a time: another `POST /update` meanwhile
gets `409 another update is being installed`. While the running image is pending
rollback verification, `POST /update` returns `503 Service Unavailable` before it
consumes a grant. Retry after the board finishes confirming the running image.

A wrong token starts the shared 1 s pause described under `hello`. HTTP token
checks from the paused address return `401` on either listener.

Firmware built with the opt-in signed-update profile (`firmware/sdkconfig.signed`)
also refuses, with `400`, any image not signed (RSA-3072, ESP-IDF Secure Boot V2
signature format) with the same key as the firmware it is running. See
docs/SECURITY.md. Independently of the board's profile, a companion sends an image it
downloaded from GitHub only if that image's signature block verifies against the release key
pinned in the companion (docs/SECURITY.md, "The companion checks images from GitHub"); images a
person picks from disk are sent as they are.

An image older than the running firmware (by the `MAJOR.MINOR.BUILD` version in its app
description) gets `400` unless the board approved a downgrade (`bureau update --force`).
A malformed version also needs downgrade approval. Versions contain up to three numbers
of at most 5 digits. By default, `BUILD` is the number of whole hours from 2026-01-01 UTC
to the commit timestamp. Commits with timestamps in the same hour get the same build number.

### Allow on the board first

Before an image is accepted, someone at the board says yes. A computer asks, waits, then sends
the image with the answer; no connection is held open while the person decides. All three
requests need the `X-Bureau-Token` header and no `Origin`, exactly like `POST /update`.

1. `POST /update/request` (no body). Optional headers: `X-Bureau-Computer` (who asks, shown on
   the screen), `X-Bureau-Version` (shown on the screen and checked against the uploaded
   image's app description), `X-Bureau-Sha256` (64 hex digits, case-insensitive, binding
   approval to the exact bytes of the upload), `X-Bureau-Force: 1` (request downgrade
   approval, shown as OLDER),
   `X-Bureau-Source: github` (optional, self-reported). The full-screen question shows the
   requester, version when given, and the board's signature policy. The board makes no claim
   about where the image came from and answers
   `200 {"id":"<16 hex>","state":"asking","wait_s":60}`. With Settings > Computer > "Confirm
   updates here" off, the board returns `"state":"allowed"` at once. An invalid version
   or SHA-256 header gets `400`. `409`: another question is open.
   `429`: one was refused or went unanswered in the last 15 s.
2. `GET /update/status` with `X-Bureau-Grant: <id>` (about once a second): `200
   {"state":"asking|allowed|denied|timeout|unknown","remaining_s":N}`. `unknown`: wrong id or
   address, or an Allow that ran out (5 minutes). Only the address that asked can poll.
3. `POST /update` with the image and `X-Bureau-Grant: <id>` once the state is `allowed`. The
   grant is good for one upload from the address that asked. If the request supplied a version
   or digest, a mismatch gets `400`. With an invalid grant the answer is `403`
   ("not allowed on the board (ask again)"). An upload with `X-Bureau-Force: 1` also
   gets `403` if the grant did not allow downgrades.

No answer on the board for 60 s counts as Deny. The screen ignores Allow for a moment after the
question appears or the screen wakes (the touch that wakes it must not answer).

Compatibility. A board from before this (404 on `/update/request`): the companion sends the
image directly, as before, and says so. A companion from before this (`POST /update` with no
grant) to a board with the question on: the board asks for it (the question names "an older
companion") and that request waits, up to 60 s, for the tap; it is refused with `403`
`refused on the board` or `nobody answered on the board`. That wait holds the board's web server
for its duration, which is why current companions ask first. There is no remote way to change
the board's Wi-Fi settings (they are only changed on the screen), so nothing else needs this.

### What became of an update

After `200` the board restarts into the new image **on trial**. It is kept once it has run for 30 s,
on Wi-Fi, with its web server up and its screen working; `trial` in `welcome` and `busy` then turns
`false`. Until then any restart (a crash, a power cut) brings the old firmware back. A screen that
hangs is restarted by the board itself, from 120 s after start-up. **Without Wi-Fi nothing is rolled
back: the new firmware stays on trial, out of reach, until something restarts the board.**

So a companion that follows an update asks (`hello` with `yield`, then closes) until it has one of:

| The board says | The update |
|---|---|
| The new version, `trial: false` | Kept |
| The new version, `trial: true` | Not decided yet: ask again |
| Another version, after the restart | Gone back |
| The new version, no `trial` | Installed; this firmware doesn't say whether it is kept |
| `busy` without `firmware`, or nothing until the companion gives up | Unknown, never success |
| The version it ran before too (a reinstall), and no `trial: true` was seen since | Unknown, never success: the old image says the same |

## Debug pages (HTTP)

Two read-only pages for a paired computer, **off by default**: the "Debug pages" switch in the
board's Settings > Computer turns them on (saved on the board like the other settings). Both
are `GET`s with the companion token in `X-Bureau-Token`, as for `/update`.
Served over HTTPS on port 443 only; port 80 answers them with `403`.
Fetched with
`bureau screenshot [out.png]` and `bureau perf [--json]`. The idea comes from Desk Hub's
`/debug/screenshot` and `/debug/perf` (https://github.com/zacharyinserra/deskhub, MIT).

| Answer | When |
|---|---|
| `403 this needs a secure connection (https on port 443): …` | on port 80 (checked first) |
| `403 switched off (Settings > Computer)` | the switch is off |
| `403 not from a web page` | `Host` isn't the board's (as under "Host header"), or `Origin` doesn't match the scheme, host and effective port of the request |
| `403 pair a computer first` | no computer is paired (the menuconfig default token doesn't count) |
| `401 bad token` | missing or wrong token; a wrong one starts the same 1 s pause as under `/update` |
| `403 screen is showing sensitive input` | `/debug/screenshot` while a Wi-Fi password or a pairing code is on the screen |

`GET /debug/screenshot` answers `image/bmp`, chunked: 800 x 480, 16 bits per pixel RGB565
(`BI_BITFIELDS`, masks `F800 07E0 001F`), top-down rows (negative height), 66 bytes of header
and then the 768,000 bytes of the panel's frame buffer, 8 rows at a time, each chunk copied
under the display lock. Nothing is copied to a second full-size buffer. A screen that is
animating can show a seam between chunks. It shows everything on the screen,
except that a screen with a Wi-Fi password or a pairing code is refused (one that opens
mid-picture ends the answer early).

`GET /debug/perf` answers `application/json`: the numbers of `diag` (`firmware`, `uptime_s`,
`heap`, `reset_reason`, `httpd_stack_free`, `lv_objects`, `rssi`) plus

- `frames`: over the last `window_s` (at most 10) seconds, `count` and `fps` of LVGL refreshes,
  `refresh_avg_us` / `refresh_max_us` (start of a refresh to its end: render + flush),
  `flushes`, `flush_avg_us` / `flush_max_us` (the copy into the panel's frame buffer),
  `flush_kb`, and since boot `handler_max_us_since_boot` and `total_since_boot`. LVGL redraws only
  what changed, so a still screen has no frames: `fps` is how often the screen was redrawn.
- `touch`: `count` of presses since boot and, once there was one, `last_x`, `last_y` and
  `last_age_s` (absent before the first press, never 0).
- `lvgl_stack_free`: bytes never used on the LVGL task's stack.

## Versioning

- Adding a new message type or a new optional field does **not** bump `v`.
- Removing or changing the meaning of a field **does** bump `v`.
- If the board gets a `hello` with a `v` it can't handle, it replies `error` `bad_version`.
