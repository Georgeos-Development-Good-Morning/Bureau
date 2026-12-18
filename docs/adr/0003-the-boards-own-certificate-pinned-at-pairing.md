# The board's own certificate, pinned at pairing

The companion's token, its data and firmware updates crossed the LAN in clear (`ws://`, plain
HTTP). The board now makes its own ECDSA P-256 key and self-signed certificate on its first start
(`firmware/main/tls_identity.c`) and serves `/ws`, `/update*` and `/debug/*` over HTTPS on port
443. There is no certificate authority: `bureau pair` reads the certificate, the person compares
its fingerprint with the one the board shows under the pairing code, and the companion saves it.
From then on that certificate is the companion's only trust anchor (`companion-rs/crates/bureau-core/src/tls.rs`),
checked against a fixed name (`bureau-board.invalid`) that every board's certificate carries, so
the board's DHCP address doesn't matter. docs/WSS_PLAN.md has the phases.

## Considered options

- **A public CA certificate (Let's Encrypt via DNS-01).** Rejected: a `.local` name can't get
  one, it needs a domain, a DNS API token on the board or the PC, and renewals every 90 days on a
  device with no clock chip.
- **A pre-shared key (TLS-PSK) derived from the pairing token.** Rejected: the token is exactly
  what was sent in clear until now, browsers and Python's `ssl` don't support PSK cipher suites
  well, and it couples sign-in to the transport.
- **MQTT over TLS through a broker.** Rejected: a broker to run, and the same certificate
  question one hop further away.
- **A PAKE (SPAKE2) keyed by the six-digit code.** Better against an active attacker during
  pairing, but no maintained implementation in ESP-IDF's mbedTLS or Python's standard library;
  left for later. The fingerprint comparison stands in for it.
- **Pinning the public key (SPKI) instead of the certificate.** Python's `ssl` can't pin a key
  without a third-party package; pinning the whole certificate is the standard library's own
  mechanism (`load_verify_locations`). The certificate never changes unless the identity does.

## Consequences

- The certificate's dates are fixed (2026-01-01 to 2125-12-31), never read from a clock, and the
  key is made after Wi-Fi is up (the ESP32's RNG is only truly random with the radio on).
- "New identity" on the board means every computer pairs again; so does a reflash that erases NVS.
- A companion with a saved certificate never falls back to plaintext. One paired before TLS keeps
  using port 80 until it pairs again; turning port 80 off for `/ws`, `/update` and `/debug` is a
  later step (plan phase 6). The shopping page stays on plain HTTP.
- Two web servers mean two server tasks reaching the hub session, which ADR 0001 made
  single-threaded: `hub_server.c` serialises every call into the session with one mutex, and
  writes each socket from the task of the server that owns it. The session code is unchanged.
- The companion reads the token and the certificate together before every connection (the Board
  link, `board.py`), so pairing again while it runs takes effect on the next connect, and a new
  token never goes out in clear once a certificate exists. A running companion never drops a
  certificate it has had: pairing with an older, plaintext board needs a restart.
- The only unverified TLS read in the companion is `tls.peek_certificate()` at pairing, before
  anything is sent; AGENTS.md says so.

## Revisit (2026-12-12)

- Plaintext port 80 for the companion is off by default (plan phase 6, `PLAIN_*` false in
  `firmware/main/hub_routes.c`, pinned by `test_routes.c`): `/ws`, `/update*` and `/debug/*` on
  port 80 get `403` naming https and `bureau pair`. A companion paired before TLS must pair
  again. Port 80 serves the phone's shopping page only, still plain HTTP (issue #15's later phase).
- Trust on first use at pairing remains: the fingerprint comparison still stands in for a PAKE.
- The Python names above (`board.py`, `tls.peek_certificate()`) are now the Rust companion's
  Board link (`companion-rs/crates/bureau-core/src/link.rs`) and `peek::peek_certificate()`
  (`bureau-core/src/peek.rs`).
