# Example messages tie the two halves together, not a schema

Each message's shape was kept by hand in five places (PROTOCOL.md, the companion's producer,
the mock board's check, the firmware's parser tests and the simulator's C structs). We keep
hand-written example messages in `protocol/fixtures/` that the firmware's parsers, the
simulator and the mock board's checks all read, so an example one side does not understand
fails that side's tests.

## Considered options

- **A schema (JSON Schema or similar) with generated code.** Rejected: the firmware's parsers
  are hand-written on purpose (clamping, UTF-8 copying, ids the board must be able to send
  back, depth and size limits), and a generator would be a second toolchain for ten messages.
- **Golden files generated from the companion's producers.** Rejected for now: each producer
  needs canned external input (STM feeds, GitHub's API, calendars) to produce a stable file.
  Instead the mock board's checks run on whatever the producers emit in every companion test.

## Consequences

- The chain is producer → mock board check ← example → firmware parser. A check that is too
  loose weakens it, so a new field needs a line in its check as well as an example.
- The simulator still builds its stats history, countdown dates, weather and album cover in
  C: they depend on today's date or on values the wire format derives rather than carries.
