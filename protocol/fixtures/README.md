# Example messages

One file per example: `protocol/fixtures/<type>/<case>.json`, a whole message as the
companion sends it (`{"v": 1, "type": "<type>", "data": {...}}`, see `PROTOCOL.md`). The folder
name is the message type.

Four things read these files, so both halves of the project agree on each message's shape:

| Reader | What it checks |
| --- | --- |
| `firmware/tests/test_fixtures.c` | Every file goes through the board's own path (`hub_message_apply`: parse, then store) and is taken whole: nothing in it is dropped. |
| `firmware/sim/sim.c` | The simulator draws its screens from them (`BUREAU_LIGHTS=color6` is `lights/color6.json`, `BUREAU_CLAUDE=mixed` is `claude/mixed.json`). |
| `companion/tests/test_fixtures.py` | The mock board's check for the type (`mock_board.CHECKS`) finds nothing wrong. The same checks run on what the companion's integrations produce in every test (`tests/conftest.py`). |
| `companion-rs/crates/bureau-mock-board/tests/fixtures.rs` | The Rust mock board's check for the type finds nothing wrong (same rule as `test_fixtures.py`, same `TOLERATED` cases). `tests/parity.rs` holds it to the Python board's verdicts on every example and tens of thousands of damaged copies, until Python is deleted. |
| `companion-rs/crates/bureau-core/tests/fixtures.rs` | Every file decodes as a protocol message of its folder's type and survives a round trip. |
| `companion-rs/crates/bureau-core/tests/tls_board_identities.rs` | `tls/`: real TLS 1.2 handshakes with the board's own identities through the companion's pinned verifier. |

## Changing a message

1. Change `PROTOCOL.md`.
2. Add or edit an example here that uses the new field.
3. Run `firmware/tests/build.sh` and `cd companion && uv run pytest -q`: whichever side does
   not understand the example yet fails. Fix the parser (`firmware/main/hub_proto.c`), the
   mock board's check, and the producer.

New fields must be optional, so the older examples keep passing unchanged.

## What is not here

Messages the board sends (`welcome`, `action`, `diag`, ...), `hello` and `pair` (the sign-in:
`firmware/tests/test_session.c`), and binary frames. The simulator still makes its stats
history, countdown dates, weather and album cover itself.
