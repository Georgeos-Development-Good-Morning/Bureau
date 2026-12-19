# Example messages

One file per example: `protocol/fixtures/<type>/<case>.json`, a whole message as the
companion sends it (`{"v": 1, "type": "<type>", "data": {...}}`, see `PROTOCOL.md`). The folder
name is the message type. What the board sends is in `board/<type>/<case>.json` the same way
(`welcome`, `screen`, `paired`, `error`, `action`, `diag`, `forgot`).

These read the files, so both halves of the project agree on each message's shape:

| Reader | What it checks |
| --- | --- |
| `firmware/tests/test_fixtures.c` | Every file goes through the board's own path (`hub_message_apply`: parse, then store) and is taken whole: nothing in it is dropped. |
| `firmware/sim/sim.c` | The simulator draws its screens from them (`BUREAU_LIGHTS=color6` is `lights/color6.json`, `BUREAU_CLAUDE=mixed` is `claude/mixed.json`). |
| `companion-rs/crates/bureau-mock-board/tests/fixtures.rs` | The mock board's check for the type (`CHECKS`) finds nothing wrong; a few examples are on purpose outside the check and listed in `TOLERATED` with the problem they must raise. |
| `companion-rs/crates/bureau-core/tests/fixtures.rs` | Every file decodes as a protocol message of its folder's type and survives a round trip. |
| `companion-rs/crates/bureau-core/tests/board_slots.rs` | `<type>/full-slots.json`: each text the board keeps is exactly as long as its slot in `bureau-core/src/board_slots.rs` (and the firmware's test above checks the board keeps it whole). And every string any example carries is either such a slot or listed in its `NOT_SLOTS` (a word from a fixed set, a date, a colour): a new text field fails there until it has a slot and a `full-slots.json` value. |
| `firmware/tests/test_session.c` (`test_board_fixtures`) | `board/`: each example is built by the board's own senders (`hub_session.c`, `hub_diag_fill`) from the example's values, through the scenario that sends it, and must come out equal. For `action` this proves the envelope only: the kind and id come from the example, and the UI's id formats (`desk:rgb:FF7A00`, `seek:73`, `pr:r0:41`, `show:<id>`) are tested in `firmware/tests/test_actions.c`. |
| `companion-rs/crates/bureau-core/tests/board_fixtures.rs` | `board/`: each example goes through the companion's parser for it (`classify_reply`, `screen_change`, `read_pair_reply`, `parse_action`, `clean_diag`) and every field it reads comes out as sent (the companion does not read the size in `welcome.screen`; for `error`, only pairing codes are also read by `read_pair_reply`). |
| `companion-rs/crates/bureau-mock-board/tests/board_fixtures.rs` | `board/`: the mock board's `BOARD_CHECKS` find nothing wrong with any example, every `error` code has one, and what the mock board sends in a session passes the same checks and has the shape of one of its type's examples. |
| `companion-rs/crates/bureau-core/tests/tls_board_identities.rs` | `tls/`: real TLS 1.2 handshakes with the board's own identities through the companion's pinned verifier. |

## Changing a message

1. Change `PROTOCOL.md`.
2. Add or edit an example here that uses the new field.
3. Run `firmware/tests/build.sh` and `cd companion-rs && cargo test -p bureau-mock-board`: whichever side does
   not understand the example yet fails. Fix the parser (`firmware/main/hub_proto.c`), the
   mock board's check, and the producer.

New fields must be optional, so the older examples keep passing unchanged.

## What is not here

`hello` and `pair` (the sign-in: `firmware/tests/test_session.c`), and binary frames. The simulator still makes its stats
history, countdown dates, weather and album cover itself.
