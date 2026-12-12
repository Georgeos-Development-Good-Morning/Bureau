# Lights redesign: implementation plan

Spec: `docs/superpowers/specs/2026-12-04-lights-redesign-design.md`. Order follows AGENTS.md
"a new message" (protocol, fixtures, parser, model, page, companion, mock board). Python
`companion/` is not changed except `tools/mock_board.py` (ADR 0005).

## Decisions taken while planning

- The layout (groups, order, hidden) is a pure module in `bureau-core`: `light_layout.rs`. It turns
  the `[[lights]]` list plus `[[light_groups]]` and `[light_board]` into ordered entries, validates
  them (start-up and `set_light_layout` share one function), and edits `config.toml` with
  `toml_edit`. No I/O except the one write helper; everything else is tested with plain values.
- Group state is derived in `bureau-providers/src/lights.rs` from member readings, in one pure
  function `group_state(members) -> GroupState`; `payload_at` emits entries in layout order,
  the first 6 not hidden, then `all`.
- Fan-out: `Lights::handle` resolves a group id to its reachable members and sends each the same
  request (members in parallel, each with the timeout a single light has). Result is `ok` when all
  took it, else `ActionError` "N of M failed". `toggle` on a group means `on` unless all are on.
- `hide`/`show` are handled by the runner, not by a light kind: `Lights` holds the layout behind a
  lock, `set_hidden(id, bool)` writes the file through `light_layout::write_hidden` and swaps the
  in-memory layout; the feed then sends `lights` again. "board full" is checked before writing.
- The settings window gets one command `set_light_layout(layout)`; like `set_setting` it then
  restarts the runner (`restart_if_running`), which rereads the file.
- Board: `ui_light_t` gains `group_count`, `group_on`, `group_missing` (uint8, 0 = not a group).
  The `all` list is a separate `ui_light_entry_t[UI_MAX_LIGHT_ENTRIES]` (16) set by
  `ui_set_light_entries`, RAM only. The Edit button and sheet live in `ui_lights.c`; the
  pending/timeout for a hide/show switch reuses `ui_taps` with a new tap kind.

## Steps

1. **Protocol.** `PROTOCOL.md` `lights`: the `group` object, how group fields are derived, group
   actions and `action_result` "N of M failed", the `all` list (≤ 16), verbs `hide`/`show` and
   "board full" (also in the `action` table). Fixtures in `protocol/fixtures/lights/`:
   `group-mixed`, `group-partly-missing`, `group-unreachable`, `all-six-shown`, `all-seventeen`
   (only 16 kept), `all-bad-id`. Existing fixtures stay valid.
2. **Firmware parser and model.** `ui.h`: group fields on `ui_light_t`, `ui_light_entry_t`
   `{ id[24], name[32], hidden, group }`, `UI_MAX_LIGHT_ENTRIES 16`. `hub_parse_lights` reads
   `group` (counts clamped 0–8, `on`/`missing` ≤ `count`); new pure `hub_parse_light_entries`
   (ids via the existing id copy, names via `hub_utf8_copy`, bad ids skipped, 16 max). `hub_messages.c`
   row stores both; `ui_model.c` `ui_set_light_entries`; `ui_model_forget_pc` clears entries.
   Host tests in `tests/test_hub.c` (incl. fuzz corpus) and `tests/test_model.c`; fixtures in
   `tests/test_fixtures.c`. Run `firmware/tests/build.sh` in WSL (memory: strip CRLF).
3. **Firmware taps.** `ui_taps`: a group request is settled by `on` with
   `group_on == group_count - group_missing` (on) or `group_on == 0` (off); a new `TAP_VISIBILITY`
   kind settled when `all` shows the asked `hidden`, 5 s timeout. Tests in the existing taps tests.
4. **Firmware UI.** `ui_lights.c`: group card (stacked-bulb mark, "1 of 2 on" / "1 not responding",
   taps send `:on`/`:off` per the spec, no scenes in the sheet for a group); Edit button (≥ 48 px,
   only when entries were received) opening a sheet of entries with switches, group mark,
   disabled Show + "Hide one first" at 6 shown, pending and "No response" states. Tokens and
   components from `ui_theme`/`ui_comp` only. Simulator: `BUREAU_LIGHTS=` states for 1, 5, 6
   entries, mixed group, partly missing, unreachable, edit at 6 shown, edit pending; render and
   inspect each, plus minimal caps and offline.
5. **Companion layout (`bureau-core/src/light_layout.rs`).** Types `LightGroup`, `LightBoard`,
   `Entry { id, name, group: Option<Vec<String>>, hidden }`; `parse(rest, lights) -> Result<Layout,
   String>` with every refusal in spec section 1; `entries()` in order; `shown()` first 6 not
   hidden; `write_hidden(path, id, hidden)` and `write_layout(path, &LayoutEdit)` with `toml_edit`,
   reparse via `config::parse`, `atomic::write`. Wire into `config.rs` so a bad layout stops start-up
   with the entry named. Tests: every validation rule, ordering, unknown ids ignored with a warning,
   comments kept on write.
6. **Companion lights (`bureau-providers/src/lights.rs`).** `group_state` (every row of spec
   section 2, tested one by one), `payload_at` in layout order with `group` and `all`, fan-out and
   partial failure in `handle`, `set_hidden` with "board full". `parse_request` in
   `bureau-core/src/lights.rs` accepts `hide`/`show`. Handler wiring in `bureau-cli/src/assemble.rs`.
   Tests with fake light kinds only.
7. **Settings window.** `settings.rs` `set_light_layout` (validates with `light_layout::parse`),
   tauri command in `app/src-tauri/src/commands.rs` (then `restart_if_running`), `config_view.rs`
   exposes groups/order/hidden, `app/dist/app.js` Lights page: ordered list with drag and up/down
   buttons, show/hide switches, "N shown" count, group new/rename/members/delete; no inline styles
   beyond `style.css`. Tests for the command and `set_light_layout`.
8. **Mock board.** `check_lights` validates `group` and `all` per PROTOCOL.md; pytest.
9. **Verify.** Firmware host tests (ASan/UBSan), sim renders inspected, `cargo fmt --check`,
   `clippy -D warnings`, `cargo test --workspace` (WSL, `BUREAU_KEYRING_SERVICE` set), the
   end-to-end test against the mock board, pytest, `idf.py build` + `idf.py size` (DIRAM noted).
   Security review (model fable) of the config write path and the board-supplied hide/show ids.
10. **Board test run** (needs the user's approval to flash): Rust app installed, firmware updated,
    the user's five lights with `living = lamp1 + lamp2`; check group on/off/brightness/colour,
    mixed state, one lamp unplugged, hide and show from the board and from the settings window.
