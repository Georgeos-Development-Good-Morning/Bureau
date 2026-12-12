# 0005: The companion in Rust

Date: 2026-12-03.

## Context

The companion was Python (`companion/`), packaged with PyInstaller, which Trend Micro blocked;
a C# port for Windows only was started on a local branch and never merged. The owner wants one
companion for Windows, macOS, Linux and a headless Raspberry Pi 5, reading each computer through
its own OS API.

## Decision

One Rust workspace, `companion-rs/`: `bureau-core` (protocol, config, keychain naming, TLS
pinning, board link, session, reconnect policy, feeds), `bureau-providers` (OS readings),
`bureau-runtime` (the running companion both programs start: the lock, the reconnect loop,
the assembly, the internet doors), `bureau-cli` (the `bureau` binary), and from M1 a Tauri 2
tray app. It keeps the Python
companion's files and keychain entries, its `companion.lock` and its Claude spool format, so
either can run (never both). It speaks only `wss://` with the pinned certificate (ADR 0003): a
computer paired before TLS pairs again. The design and milestones are in
`docs/superpowers/specs/2026-12-03-rust-companion-design.md`.

## Status

Python removed in M4 step 7, 2026-12-05: `companion/`, the golden recorder and the parity test
are gone. The Rust mock board (`companion-rs/crates/bureau-mock-board`) is now the protocol's
reference fake board. Until M2/M3 there is no supported companion for macOS or Linux. The
Consequences below are the original ones, kept as written.

2026-12-12: the mock board's port to Rust (M4 step 6, `companion-rs/crates/bureau-mock-board`)
is done. It has its own `CHECKS` per message type and `BOARD_CHECKS` for what the board sends,
written from PROTOCOL.md, `--tls`, the update endpoints and the debug pages, and deliberately no
`bureau-core` dependency. Every end-to-end test uses it; the Python mock board went with
`companion/`.

## Consequences

- The Python companion gets bug fixes only until M4 (right after M1) deletes it; new features are built in Rust.
- The Python mock board stays the protocol's independent reference until it is ported (M4).
- The firmware's TLS identity test now handshakes through the Rust verifier.
- A fresh, unsigned Rust executable will likely need an antivirus exception, as the earlier builds did.
