# Bureau's architecture, for newcomers

Three diagrams: what the parts are, how the companion talks to the board, and where
your first change goes. Each image has an interactive page next to it
(`bureau-*.html`): download it and open it in a browser to click a part, read what it
does and jump to its source. From the overview, `bureau-runtime` opens the sequence and
`bureau-providers` opens the change map.

## The whole system

![The board and the companion, the parts of each, and the outside services each one talks to](bureau-overview.svg)

Two halves. The board (ESP32-S3 firmware in `firmware/main/`) keeps the shopping list,
the weather, the settings and the clock, so these work with the PC off. The companion
(Rust, `companion-rs/`) sends everything that needs the computer or the internet. They
talk over one WebSocket, `wss://` on port 443, trusting the board's own certificate
alone. Only the companion talks to GitHub, STM, the Transit app, calendars, websites
and lights; the board itself reaches Open-Meteo and the time servers only. A phone
edits the shopping list on the board's page over port 80. `bureau pair` finds the board
over mDNS (`_bureau._tcp`). That step is shown in the sequence below.
[Interactive page](bureau-overview.html).

## A companion pairing, connecting and working

![Pairing once, then connect through the Board link, hello and welcome, feeds, an action and its result, and reconnect](bureau-session.svg)

Pairing happens once per computer: the person compares the certificate's fingerprint
and types the code, and the companion saves the token and the certificate. After that,
every connection reads both again, connects with the pinned verifier, sends `hello`
with its capabilities and gets `welcome`. `stats` every second is also the heartbeat.
A tap on the board sends an `action` that only names an id; the companion looks it up
in its own config, refuses ids it does not know and answers with `action_result`.
[Interactive page](bureau-session.html).

## Where a change goes

![A new message: PROTOCOL.md, an example message, then the board's parser, model setter and message row, the companion's integration and assembly line, and the checks](bureau-change.svg)

A new message starts in `PROTOCOL.md` and an example in `protocol/fixtures/`. Then
both halves change: on the board, the type and parser, the model setter and one row in
the message table. In the companion, the integration with its feed and one line in the
assembly. The mock board gets a check, and you run the tests before CI.
[Interactive page](bureau-change.html).

The rules behind these diagrams are in [AGENTS.md](../../AGENTS.md) (architecture and
"Where a change goes"), [GLOSSARY.md](../../GLOSSARY.md), [PROTOCOL.md](../../PROTOCOL.md)
and [docs/adr/](../adr/). The diagrams were drawn from the source at commit `2dcf66d`.
