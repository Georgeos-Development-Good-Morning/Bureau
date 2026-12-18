# Lights redesign: groups, order and hiding

Approved 2026-12-04. Built in `companion-rs/` and the firmware only; the Python companion takes
bug fixes only (ADR 0005) and keeps working without these features.

## Goal

The user has five Govee lights (lamp1, lamp2, mom, dad, desk) and the board has six light slots.
They want to group lights (lamp1 + lamp2 as one card), choose the order, and hide lights from the
board without editing files.

Rule from the earlier discussion: **the companion owns which lights show, their order and groups.**
The board stores nothing about them; it asks the companion to hide or show an entry.

## Approach

The companion resolves groups and hiding and sends the board one entry per card in the existing
`lights` message. A group is an entry whose actions the companion fans out to its members. The
board learns of groups only through optional fields, so an older board shows a group as a plain
light and an older companion simply never sends groups.

Rejected: sending every light plus the group structure and letting the board aggregate. More
firmware, more RAM, and it moves ownership of groups to the board.

## 1. Config

```toml
[[lights]]            # unchanged
id = "lamp1"
...

[[light_groups]]
id = "living"         # same rules as a light id: 1–23 bytes UTF-8, no control characters
name = "Living room"
members = ["lamp1", "lamp2"]

[light_board]
order  = ["living", "desk", "mom", "dad"]
hidden = ["dad"]
```

- An **entry** is a group or a light that is in no group. A light in a group never has its own entry.
- Entries listed in `order` come first, in that order; the rest follow in file order (groups after
  lights). Ids in `order` or `hidden` that name nothing are ignored, with a warning in the log.
- The board is sent the first 6 entries that are not hidden.
- Refused at start-up, naming the entry (as other config mistakes are): a group id equal to a light
  id or another group id, a member that is not a light, a light in two groups, a group with no
  members, more than 8 members.
- `[[light_groups]]` and `[light_board]` are optional; without them nothing changes.

## 2. Protocol (`lights`, all fields optional and backward compatible)

On an entry that is a group:

| Field   | Type   | Meaning |
|---------|--------|---------|
| `group` | object | `{ "count": 2, "on": 1, "missing": 0 }`: members, members on, members not answering. |

The group's ordinary fields are derived by the companion from its reachable members:

- `on`: `true` when every reachable member is on, `false` when every reachable member is off,
  `true` with `group.on < count - missing` when they differ; `null` with `link` when no member
  answers (`link` is `"unreachable"` unless every member is still `"searching"`). `null` without
  `link` when any member can't report its state.
- `brightness`: the average of the lit members that report one; absent when none do.
- `can_on_off`: always `true` on a group (the companion switches each member its own way).
  `can_color`: when every member takes colours.
- `color` / `kelvin`: only when every lit member reports the same value (within the tolerances in
  `lights`); otherwise absent, which means unknown.
- `scenes`: never on a group (a Govee scene belongs to one light). `via`: never.

Actions on a group id (`<id>:toggle|on|off|bri:N|rgb:RRGGBB|ct:K`) go to every reachable member.
`toggle` on a group in a mixed state turns all members on. `action_result` is `ok` when every
member took it; otherwise `ok:false` with `error: "1 of 2 failed"`.

At the top of `data`:

| Field | Type  | Meaning |
|-------|-------|---------|
| `all` | array | Every entry, shown or hidden, in order, up to 16: `{ "id", "name", "hidden": bool, "group": bool }`. Sent only by companions that take `hide`/`show`. |

New action verbs, kind `light`: `<id>:hide` and `<id>:show`, for any id in `all`. The companion
writes `[light_board] hidden` in `config.toml` (with `toml_edit`, keeping comments; parsed again
before the file is replaced) and sends `lights` again. `show` when 6 entries are already shown is
refused with `action_result` `error: "board full"`.

## 3. Board: group card

A group card is a light card with these differences:

- Subtitle **"1 of 2 on"** when members differ; **"1 not responding"** when some, not all, members
  don't answer (the card still controls the others).
- A small stacked-bulb mark tells a group from a light.
- A tap sends an explicit verb, never `toggle`: `<id>:off` when every reachable member is on,
  otherwise `<id>:on` (so a mixed group turns all on, matching what the card asks for).
- A request is pending until the group reports the asked state: `on` with `group.on` equal to
  `count - missing` for on, `group.on == 0` for off. Brightness and colour confirm as for a light.
- No scenes in the colour sheet for a group.

## 4. Board: edit mode

- When the last `lights` message had `all`, the Lights page shows a small **Edit** button (≥ 48 px
  touch target). No `all`, no button.
- Edit opens a sheet listing every entry of `all` with a show/hide switch and a group mark.
- A switch sends `<id>:hide` / `<id>:show` and looks pending until a `lights` message agrees; after
  5 s without one it reads "No response" and returns to what the companion last said.
- With 6 entries shown, the switches that would show one more are disabled, with the line
  "Hide one first".
- The board keeps `all` in RAM only (16 × id + name), never in NVS.

## 5. Settings window (tray app)

The Lights page gets, above the existing found/not-found list:

- the entries in board order, reordered by drag or by up/down buttons;
- a show/hide switch per entry and a "6 shown" count;
- groups: new, rename, choose members (lights in no other group), delete.

It writes through one new settings function (`set_light_layout` in `bureau-core/src/settings.rs`)
that validates the layout with the same rules as start-up, edits `[[light_groups]]` and
`[light_board]` with `toml_edit`, parses the result with `config::parse`, and replaces the file
atomically. The running companion picks the change up and sends `lights` again.

## 6. Testing

- Firmware host tests: parsing `group` and `all` (missing, malformed, oversize, 17 entries, bad ids),
  the model, the confirmation rules for group requests and hide/show.
- Simulator renders, inspected: 1, 5 and 6 entries; a group in a mixed state; a group partly not
  responding; a group fully unreachable; edit mode with 6 shown; edit mode with a pending switch;
  minimal caps; offline.
- companion-rs: config validation, entry order, group derivation (every row of section 2), fan-out
  and partial failure, hide/show writing the file, `set_light_layout`.
- `protocol/fixtures/lights/` example with a group and `all`; `mock_board.CHECKS` updated.
- A test run on the real board with the user's five lights before the firmware is merged to `main`.

## Out of scope

Leviton (dropped), Apple Home on Windows, scenes for groups, nested groups, per-board layouts.
