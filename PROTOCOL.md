# Bureau protocol, v1

How the companion app (on a PC) and the board (the ESP32 display) talk.
The board doesn't know or care which OS the companion runs on. Anything
that speaks this protocol can drive it.

## Transport

- The board runs a WebSocket server at `ws://<hostname>.local/ws` (default hostname: `bureau`).
- It also advertises the mDNS service `_bureau._tcp` on port 80.
- Messages are UTF-8 JSON text frames. Images (album art) travel as binary frames; see "Binary frames".
- Traffic is **not encrypted**. Keep the board on a network you trust.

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
```

- The board treats the companion as **offline** after 5 s without any message.
  The companion sends `stats` every second, which doubles as a heartbeat.
- Only one companion at a time. A new successful `hello` replaces the old connection.

## Companion → board

### `hello`

```json
{
  "v": 1, "type": "hello",
  "data": {
    "token": "shared-secret",
    "companion": { "name": "bureau", "version": "0.1.0", "os": "windows" },
    "capabilities": ["stats.cpu", "stats.ram", "stats.gpu", "media", "shortcuts"]
  }
}
```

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
| `claude`      | Claude Code usage + "needs input" alerts |
| `transit`     | Metro line status and next departures |
| `github`      | Contribution chart, open work, CI status |
| `lights`      | Smart lights the board can switch |
| `countdowns`  | Days until upcoming events |
| `uptime`      | Whether watched websites are up |
| `media.art`   | Sends album art as binary frames (the board needs no flag for it) |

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

### `media`

```json
{
  "v": 1, "type": "media",
  "data": { "playing": true, "title": "…", "artist": "…", "app": "Spotify",
            "position_s": 73, "duration_s": 214, "accent": "#1EBF57" }
}
```

`{"playing": false}` with no other fields means nothing is playing.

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

### `claude`

Claude Code activity on the computer: plan usage and what each running session
is doing. Sent when anything changes and at least every 60 s while the
capability is on. Every field is optional; a missing field means "unknown".

```json
{
  "v": 1, "type": "claude",
  "data": {
    "usage": {
      "five_hour": { "pct": 42, "resets_in_s": 7200 },
      "seven_day": { "pct": 18, "resets_in_s": 401000 },
      "age_s": 35
    },
    "sessions": [
      { "id": "3f2a91c0", "project": "bureau", "state": "permission", "detail": "Bash", "age_s": 4 },
      { "id": "77b0e1d2", "project": "website", "state": "working", "age_s": 81 }
    ]
  }
}
```

- `usage` comes only from Claude Code's status line `rate_limits`, which Claude Code
  provides for Pro/Max subscriptions after a session's first reply. It is omitted
  (or `null`) when unknown; each window may be missing on its own. `pct` is 0–100,
  `resets_in_s` is seconds until that window resets, counted from when the message is sent; `age_s` is how old the
  reading is. The board never shows a missing window as 0 %.
- `sessions`: up to 4, most urgent first (`permission`, `input`, `working`, `done`).
  - `id`: first 8 hex characters of Claude Code's session id (opaque, for tracking only).
  - `project`: last path component of the session's working directory, ≤ 31 bytes.
  - `state`: `working` (a prompt is being handled), `permission` (Claude is waiting
    for a permission decision), `input` (Claude finished and is waiting for the user),
    `done` (finished recently). Unknown states are ignored by the board.
  - `detail`: optional, ≤ 23 bytes. For `permission`, the tool name only (e.g. `Bash`);
    tool arguments and prompt text are never sent.
  - `age_s`: seconds since the session entered this state.
- An empty `sessions` array means no active session. Sessions are dropped after
  they end or after 30 minutes without any event.
- The board cannot answer a permission prompt or focus a terminal; it only shows state.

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
  in the display language.
- `departures`: at most 6. `minutes` holds up to 3 whole minutes from now,
  soonest first; an empty list means nothing is coming.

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

### `lights`

```json
{
  "v": 1, "type": "lights",
  "data": { "lights": [
    { "id": "desk", "name": "Desk lamp", "kind": "light", "on": true, "brightness": 80 },
    { "id": "bedroom", "name": "Bedroom", "kind": "light", "on": null },
    { "id": "movie", "name": "Movie time", "kind": "scene" }
  ] }
}
```

Sent when anything changes. Up to 6. `on` is `null` when the state isn't known.
`brightness` (1–100) is present only for lights that can be dimmed. A `scene`
is a button with no state.

### `countdowns`

```json
{ "v": 1, "type": "countdowns",
  "data": { "events": [{ "title": "Client launch", "days": 22, "date": "2026-12-15" }] } }
```

Up to 6, soonest first. `days` is whole days from today (`0` = today).

### `uptime`

```json
{ "v": 1, "type": "uptime",
  "data": { "sites": [{ "name": "Client A", "up": true, "ms": 182 }] } }
```

Up to 6. `ms` is how long the site took to answer.

### `alert`

```json
{
  "v": 1, "type": "alert",
  "data": { "id": "a1", "title": "Claude Code", "body": "Waiting for your input",
            "level": "info", "actions": [{ "id": "focus", "label": "Show" }] }
}
```

`level` is `info`, `warn` or `error`. If the user taps an action, the board sends it back as an `action`.

### `config`

Board-side settings the companion pushes (screen layout, language, etc.).

```json
{ "v": 1, "type": "config",
  "data": { "lang": "fr", "shortcuts": [{ "id": "vscode", "label": "VS Code", "icon": "code" }] } }
```

`lang` is `en` or `fr`.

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

Width and height are at most 240. A frame with width and height 0 and no pixels
means "no image": the board removes the cover. The board accepts binary frames
only after a valid `hello`, and ignores kinds and formats it doesn't know.

## Board → companion

### `welcome`

```json
{ "v": 1, "type": "welcome",
  "data": { "firmware": "0.1.0", "screen": { "w": 800, "h": 480 } } }
```

### `error`

```json
{ "v": 1, "type": "error", "data": { "code": "bad_token", "message": "…" } }
```

After sending `error` the board closes the connection. Codes: `bad_token`,
`bad_version`, `hello_required`.

### `action`

```json
{ "v": 1, "type": "action", "data": { "kind": "shortcut", "id": "vscode" } }
```

| `kind`     | `id` examples | Meaning |
|------------|---------------|---------|
| `shortcut` | any shortcut id from `config` | Run that shortcut |
| `media`    | `play_pause`, `next`, `prev` | Media control |
| `alert`    | `<alert id>:<action id>` | User tapped an alert button |
| `light`    | `desk:toggle`, `desk:bri:60`, `movie:run` | Switch a light, set its brightness (1–100), run a scene |

The board only ever *names* something: an `id` is looked up in the companion's
own config (or, for `media`, must be one of the three commands). The companion
never runs, opens or passes to a shell anything the board sends, and ignores
ids it doesn't know. A failed action is logged; it doesn't drop the connection.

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
An item's `id` never changes; its position can. Text is cut to 47 bytes and the
list holds 40 items; an `add` beyond that is ignored.

These requests need **no token**. Anyone on the network can read and edit the list.

## Firmware update (HTTP)

`POST /update` with a firmware image as the body and the companion token in an
`X-Bureau-Token` header. The board writes the image to its spare firmware slot,
checks it, replies, and restarts. A wrong token gets `401`; a body that isn't
firmware for this board gets `400`. Like everything else here, it is not encrypted.

## Versioning

- Adding a new message type or a new optional field does **not** bump `v`.
- Removing or changing the meaning of a field **does** bump `v`.
- If the board gets a `hello` with a `v` it can't handle, it replies `error` `bad_version`.
