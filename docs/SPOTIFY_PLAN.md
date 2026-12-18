# Plan: pick Spotify music from the board

Status: not started (written 2026-11-28).

Note (2026-12-12): the companion steps below name files of the Python companion, removed on
2026-12-05 (ADR 0005). In the Rust companion they become an integration in
`companion-rs/crates/bureau-providers/src/integration/`, a section reader in
`bureau-core/src/config/`, and checks in the Rust mock board
(`companion-rs/crates/bureau-mock-board/src/checks.rs`); AGENTS.md says where each part goes.

## Goal

Browse your Spotify playlists, liked songs and recently played on the board's Music
page, tap one to start it, and choose which Spotify Connect device plays it.

Today the board only gets what the OS media session exposes (`WindowsMedia`, AppleScript
on macOS): what's playing, play/pause, next/prev, seek, and volume on macOS. It can't
start anything specific. The Spotify Web API fills that gap.

Non-goals for the first version: search (needs text from the board, see Phase 5),
editing playlists, saving tracks, cover grids.

## Spotify rules to check first

These changed in February 2026
([announcement](https://developer.spotify.com/blog/2026-02-06-update-on-developer-access-and-platform-security),
[migration guide](https://developer.spotify.com/documentation/web-api/tutorials/february-2026-migration-guide)).
Read both again before you start, because Spotify said more changes are coming.

- **Premium is required.** A Development Mode app only works while its owner has
  Premium, and the playback endpoints need Premium anyway.
- **Limits:** one Development Mode client ID per developer and up to 5 authorised users.
  That's fine for a personal desk board.
- **Redirect URI:** `localhost` is rejected. Register `http://127.0.0.1:<port>/callback`
  ([redirect URI rules](https://developer.spotify.com/documentation/web-api/concepts/redirect_uri)).
- **Auth flow:** Authorization Code with PKCE, so no client secret is stored
  ([PKCE flow](https://developer.spotify.com/documentation/web-api/tutorials/code-pkce-flow)).
- **Playlists:** `GET /playlists/{id}/items` (renamed from `/tracks`) only returns tracks
  for playlists you own or collaborate on. That doesn't matter here: starting a playlist
  uses its `context_uri`, so followed playlists still play.
- **Endpoints this plan uses**, all on Spotify's
  [still-available list](https://developer.spotify.com/documentation/web-api/references/changes/february-2026#endpoints-still-available)
  for Development Mode (checked 2026-11-28): `GET /me/playlists`, `GET /me/tracks`,
  `GET /me/player/recently-played`, `GET /me/player/devices`, `PUT /me/player/play`,
  `PUT /me/player` (transfer), `POST /me/player/queue`. Check that list again before
  starting.
- **Active device needed:** playback needs an active Spotify Connect device (the PC app,
  a phone, a speaker). With none, `play` returns 404 `NO_ACTIVE_DEVICE`.
- **Rate limits:** a rolling 30 s window. Poll the library rarely (minutes) and devices
  only while the browse panel is open.

Scopes: `playlist-read-private`, `playlist-read-collaborative`, `user-library-read`,
`user-read-recently-played`, `user-read-playback-state`, `user-modify-playback-state`.

## Design

```mermaid
sequenceDiagram
  participant B as Board
  participant C as Companion
  participant S as Spotify Web API
  C->>S: playlists, liked, recents, devices (OAuth)
  C->>B: library {items:[{id:"p3", name:"Focus", kind:"playlist"}, ...], devices:[...]}
  B->>C: action {kind:"spotify", id:"play:p3"}
  C->>C: p3 → spotify:playlist:... (companion's own table)
  C->>S: PUT /me/player/play {context_uri, device_id?}
  C->>B: action_result, then media as usual
```

- **The companion owns all of it.** The board never handles Spotify tokens, URIs or
  HTTPS calls to Spotify (the board/companion split in `AGENTS.md`).
- **The board only names things.** The companion gives out short ids (`p0`…, `d0`…) and
  maps them back to URIs and device ids in its own table. Ids the companion doesn't know
  are ignored and answered with `action_result` `ok:false, error:"unknown id"`.
- **Capability gating:** a new `spotify` capability in `hello`. Without it the Music page
  stays as it is now. If Spotify isn't signed in, the capability is off (hidden, never
  an empty list).
- **Now playing stays on the OS media session**, which covers every app. The Web API is
  only used for browsing and picking. After a successful `play`, set
  `self._last_media = None` so the next `media` message goes out straight away.
- **Pending state:** after tapping an item the board shows it as pending until a `media`
  message names a new track or 3–4 s pass, the same rule as seek and volume.

### Protocol sketch (to finalise in PROTOCOL.md)

Companion → board, `library` (new message, sent on connect, when it changes, and at
least every 10 min):

```json
{ "v": 1, "type": "library",
  "data": { "items":   [ { "id": "p3", "kind": "playlist", "name": "Focus", "sub": "42 songs" },
                         { "id": "liked", "kind": "liked", "name": "Liked Songs" },
                         { "id": "r1", "kind": "track", "name": "...", "sub": "Artist" } ],
            "devices": [ { "id": "d0", "name": "DESKTOP-PC", "kind": "computer", "active": true } ] } }
```

- `kind`: `playlist` | `album` | `liked` | `track`. `sub` is an optional second line.
- Limits (the parser enforces them): at most 40 items and 8 devices; ids at most 8 ASCII
  chars; names copied with `hub_utf8_copy()` and truncated (64 bytes for names, 48 for `sub`).
- Every field is optional. An absent `devices` means unknown, not "none".

Board → companion, new `action` kind:

| `kind`    | `id`                         | Meaning |
|-----------|------------------------------|---------|
| `spotify` | `play:<item id>`             | Start that item (playlist/album/liked as a context, track on its own) |
| `spotify` | `device:<device id>`         | Transfer playback to that device |
| `spotify` | `queue:<item id>` (optional) | Add a track to the queue |

## Phases

### Phase 1: companion sign-in and client

- [ ] Register the app at developer.spotify.com (Premium account). Redirect
      `http://127.0.0.1:8765/callback`.
- [ ] `config.py`: `[spotify]` section with `client_id` and an optional default device
      name. Store the refresh token in the keychain as one more row of `config.SECRETS`
      (`keyring_user = "spotify-refresh-token"`, env override `BUREAU_SPOTIFY_REFRESH_TOKEN`): the table
      drives `get_secret`/`set_secret`, `secrets()`, `secret_sources()` and the `set-*` command.
- [ ] `bureau spotify-login`: PKCE sign-in. Open the browser, listen once on
      127.0.0.1, check `state`, exchange the code and save the refresh token. Never print
      either token.
- [ ] `providers/common/spotify.py`: refreshes the access token, plus `playlists()`,
      `recent()`, `devices()`, `play(uri|context, device)`, `transfer(device)`,
      `queue(uri)`. Handle 401 (refresh once), 403 (no Premium: turn the capability off
      and log it once), 404 `NO_ACTIVE_DEVICE` (`action_result` error `"no device"`) and
      429 (honour `Retry-After`).
- [ ] Token rotation: a refresh response can include a new `refresh_token`. When it
      does, write it to the keychain right away with `config.set_secret("spotify", ...)`.
      Otherwise the stored one stops working and sign-in breaks silently. Pass each new
      refresh token and access token to `redact.install([...])`, which extends the
      existing `SecretFilter`. `secrets()` only covers values known at startup, and the
      access token changes every hour.
- [ ] `bureau doctor`: report signed in / not signed in / Premium missing.
- [ ] Tests with a fake HTTP layer: token refresh, id mapping, unknown ids, every error
      path above. No real network in tests.

### Phase 2: protocol

- [ ] PROTOCOL.md: `spotify` capability, `library` message, `spotify` action kind, limits.
- [ ] `app.py`: poll the library, keep the id → URI/device table, accept `"spotify"` in
      `handle()`, add `_spotify_action()` with the same checks as `_media_action()`.
- [ ] `tools/mock_board.py`: show the library and send `play:` / `device:` actions.
- [ ] Compatibility tests: old firmware ignores `library`; a companion without Spotify
      never sends it.

### Phase 3: firmware parser

- [ ] `hub_proto.c`: pure `hub_parse_library()` with limits, UTF-8 copy and clamping; a row in
      `hub_messages.c`, and examples in `protocol/fixtures/library/`.
      Depth ≤ 16.
- [ ] Host tests and a fuzz corpus in `firmware/tests/`: too many items, long names,
      invalid UTF-8, wrong types, missing fields.
- [ ] Keep the parsed library in PSRAM. Only rebuild LVGL objects when the content
      actually changes.

### Phase 4: Music page UI

- [ ] `ui_music.c`: a "Library" button (only with the `spotify` capability) that opens a
      list panel built from `ui_comp` list rows (≥ 48 px, body text ≥ 18 px). Use a text
      list with no covers for the first version.
- [ ] A device chooser row at the top that marks the active device. Show pending until
      it's confirmed.
- [ ] Empty states: no playlists, no devices ("Open Spotify on a device"), Spotify not
      reachable (stale style, "—").
- [ ] Reuse list objects instead of rebuilding them. No new animations beyond the shared
      ones, and respect the Animations setting.
- [ ] Simulator: add a sim state with fake library data and render it with minimal caps,
      offline, an empty library, 40 items with very long names, and no devices. Inspect
      the PPMs and update `docs/preview-music.png` if it changes.

### Phase 5 (optional): search

- [ ] Only after the rest works. The board would send free text, which breaks the "only
      names things" rule, so document it as an explicit exception: the text is used only
      as a Spotify query parameter, length-limited (e.g. 64 bytes), never run or logged.
- [ ] Reuse the on-screen keyboard from Wi-Fi setup. Spotify's search `limit` is now
      at most 10, so show 10 results with a "More" row.

## Cheap stopgap (works today, no code)

On Windows a shortcut target can be a URI (`os.startfile` in
`providers/windows/__init__.py`). A shortcut set to `spotify:playlist:<id>` opens that
playlist in the desktop app with no API and no Premium. It usually opens the playlist
without starting playback.

## Done when

- `uv run pytest -q` and `firmware/tests/build.sh` pass, with new tests for the client,
  id mapping and `hub_parse_library()`.
- Sim screenshots reviewed for every state listed in Phase 4.
- On the real board: tapping a playlist starts it on the chosen device within ~2 s, and
  the Music page shows the new track.
- No token, refresh token or client details appear in logs, screenshots or commits.
