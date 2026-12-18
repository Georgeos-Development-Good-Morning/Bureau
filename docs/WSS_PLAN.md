# Plan: encrypted connections (wss) and signed releases

Status: phases 1 to 5 done in code and tests on 2026-12-01, **not yet run on a board**;
phase 6 not started (it is meant for a release later). See docs/ENGINEERING_STATUS.md and
NIGHT_NOTES.md. Two changes from the text below, both recorded in ADR 0003: the hub session is
reached from two server tasks, so `hub_server.c` serialises it with a mutex; and the companion's
test identities are made per test (`mock_board.make_identity()`), not kept as files, so no key
material is committed.

## Goal

Nothing secret crosses the network in clear, and a token that does leak is not enough to
install firmware.

Today the WebSocket, the firmware update and the debug pages are plain `ws://` / `http://`
on port 80 (docs/SECURITY.md, "No transport encryption"). Anyone who can sniff the LAN sees
the token in `hello`, in the `paired` reply and in the update's `X-Bureau-Token` header. The
default firmware is unsigned, so with that token and one tap on Allow they can install their
own image, and the release images on GitHub are unsigned too, so a board running the
signed-update profile refuses the updates the companion finds there.

After this plan:

- The companion talks to the board over `wss://` and `https://` only, and trusts exactly one
  certificate: the board's own, saved when the computer was paired.
- Release images are signed with your key; your board runs the signed-update profile and
  takes only those.

Non-goals: encrypting the phone shopping page (it has no password by design, and a phone
browser would warn about the board's self-signed certificate on every visit), flash
encryption and hardware Secure Boot (they burn eFuses), and protecting against someone with
the board and a USB cable.

## Decisions

These shape every phase; change them here first if you disagree.

1. **The board makes its own identity.** On first boot it generates an ECDSA P-256 key and a
   self-signed X.509 certificate with mbedTLS (already linked: weather uses HTTPS, and its
   buffers already live in PSRAM via `CONFIG_MBEDTLS_EXTERNAL_MEM_ALLOC`). P-256 rather than
   RSA: a handshake costs a few tens of milliseconds instead of hundreds, and the key is
   121 bytes. Both go into NVS once (well under 1 KB of the 24 KB). The certificate's dates
   are fixed (2026-01-01 to 2125-12-31), never read from the clock: the board has no clock
   chip and may generate it before SNTP has answered.
2. **Trust is pinned at pairing, not delegated to a CA.** There is no certificate authority
   for `bureau.local`. `bureau pair` saves the board's certificate, and from then on the
   companion's TLS context trusts that certificate alone (`CERT_REQUIRED`, hostname checked
   against a fixed name in the certificate). That is full verification, not a bypass
   (AGENTS.md: "No TLS verification bypasses"). Any other certificate, including a new one
   after the board's identity is reset, fails the connection until you pair again.
3. **The hostname check uses a fixed name, not the address.** The board's IP comes from DHCP
   and its hostname is configurable, so the certificate carries
   `DNS:<hostname>.local` plus a fixed `DNS:bureau-board.invalid`, and the companion connects
   to whatever address it has with `server_hostname="bureau-board.invalid"`.
4. **First contact is trust-on-first-use, made visible.** The pairing exchange itself already
   runs over TLS, so the code and the new token are encrypted. What a short code cannot do is
   stop an *active* attacker who sits between the computer and the board during the
   two-minute pairing window and presents their own certificate. To narrow that, the board
   shows its certificate fingerprint on the pairing screen (four groups of four hex digits)
   and `bureau pair` prints the one it received and asks you to confirm they match. Real
   protection against an active attacker at pairing would need a PAKE (e.g. SPAKE2 keyed by
   the code); that is listed under "Later".
5. **Two servers, one per audience.** HTTPS on port 443 serves `/ws`, `/update*` and
   `/debug/*` (the companion). HTTP on port 80 keeps the phone shopping page, and during the
   migration (until phase 6) also the old plaintext paths, so an older companion keeps working.
6. **Release images are signed in CI and there is one image.** The release workflow builds the
   signed-update profile and signs it with the `BUREAU_SIGNING_KEY` secret. A board on the
   default profile accepts that image too (it checks no signatures) and runs the signed
   profile from then on; that one-way step is how a board moves over, and USB flashing still
   recovers anything (docs/SECURITY.md, "Signed firmware updates").

## Phase 1: signed releases (S)

Independent of TLS; do it first.

- `.github/workflows/release-draft.yml`: build with
  `idf.py -D SDKCONFIG_DEFAULTS="sdkconfig.defaults;sdkconfig.signed" build`, sign with
  `espsecure.py sign_data --version 2` exactly as the `firmware-sign` job in `ci.yml`
  does (key written to `$RUNNER_TEMP`, removed on exit), verify the signature, then attach
  the signed image as `bureau.bin` with its `bureau.bin.sha256`. Without the secret the job
  **fails** rather than publishing an unsigned draft. Release notes say "signed".
- Your board: flash a signed image of the signed profile over USB once:
  `firmware/tools/signing.sh build <key.pem>`, then
  `cd firmware/build-signed && esptool.py --chip esp32s3 -p PORT write_flash @flash_args_signed`
  (never `idf.py flash` here: it writes the unsigned app). After that, Wi-Fi updates need
  your key.
- Companion: nothing to change. `updates.py` already downloads `bureau.bin`, checks the
  SHA-256 and logs when an image is unsigned (`ota.is_signed`).
- Docs: docs/SECURITY.md (release images are now signed; the "Release assets are not signed
  with your own key" caveat goes), README's release section, docs/ENGINEERING_STATUS.md.
- Check: run "Draft release" by hand, download the asset, `signing.sh verify <pub.pem>
  bureau.bin`, then let the companion offer it to the board and install it with a tap.

## Phase 2: the board's identity (M)

- New `firmware/main/tls_identity.c/.h`: on first boot generate the key
  (`mbedtls_pk_setup` + `mbedtls_ecp_gen_key`, entropy from `esp_fill_random`), write a
  self-signed certificate (`mbedtls_x509write_crt_*`: subject `CN=<hostname>`, the two
  DNS names from decision 3, fixed dates, serial from the RNG, `basicConstraints CA:FALSE`),
  store key and certificate as DER blobs `tls_key` / `tls_crt` in the `bureau` NVS
  namespace. Later boots only read them. One write, ever, unless reset.
- Fingerprint: SHA-256 of the certificate's DER. A pure `tls_fingerprint_text()` formats the
  first 8 bytes as `AB12 CD34 EF56 7890`, with a host test in `firmware/tests/`.
- UI: Settings > Computer shows the fingerprint, and the pairing screen shows it under the
  code. A "New identity" button (with a confirm) deletes both blobs and restarts; every paired
  computer then has to pair again. Render in the simulator (minimal caps, extreme text) per
  the UI guidelines.
- `main.c`: call `tls_identity_init()` after `nvs_flash_init()`, before the server starts.
  Generation takes well under a second on the S3; measure it and log the time.

## Phase 3: HTTPS on the board (L)

- `hub_server.c`: start a second server with `httpd_ssl_start()` on port 443, using the DER
  key and certificate from phase 2. Register the same `ws_handler` (with
  `ws_origin_check`), `ota_register()` and `debug_web_register()` on it. ESP-IDF's
  `examples/protocols/https_server/wss_server` shows WebSocket over `esp_https_server`.
  The session rules stay untouched: they only see `hub_port_*` (docs/adr/0001), so the
  adapter needs to know which server owns an fd for `send_work` and `on_close`; keep that
  mapping in `hub_server.c`.
- `sdkconfig.defaults`: `CONFIG_ESP_HTTPS_SERVER_ENABLE=y`; `CONFIG_LWIP_MAX_SOCKETS` up from
  the default 10 to 16 (two servers, each its open sockets plus three of its own);
  `CONFIG_MBEDTLS_ASYMMETRIC_CONTENT_LEN=y` with a 16 KB incoming and 4 KB outgoing record
  buffer (album art arrives in large frames, the board sends little).
- Budget, measured on the build and on the board, and written into
  docs/ENGINEERING_STATUS.md: DIRAM (about 193 KB free today; the second server's task
  stack comes out of it, so start at 10 KB and shrink to what a handshake needs), PSRAM per
  TLS session, `idf.py size`, handshake time, and album-art frame time compared with `ws://`.
  The ESP32-S3 accelerates AES and SHA; P-256 is in software.
- mDNS: add a TXT record `tls=443` to `_bureau._tcp`, so the companion knows the board
  speaks TLS before it connects.
- `ota.c`: the update endpoints keep their token, grant, Origin and downgrade checks
  unchanged on both servers.

## Phase 4: the companion (M)

- `pairing.py`: read `tls` from the mDNS TXT record. If present: fetch the board's
  certificate once (`ssl.get_server_certificate`-style, nothing sent), print its fingerprint
  in the board's format and ask "Does the board show AB12 CD34 EF56 7890? [y/N]", then open
  a `wss://` connection trusting only that certificate and send `pair`. Save the token in the
  keychain as today and the certificate as `board-cert.pem` in the config folder (public,
  not a secret).
- New `bureau/tls.py`: `board_context(cert_pem) -> ssl.SSLContext` (TLS 1.2+,
  `CERT_REQUIRED`, `check_hostname=True`, `load_verify_locations(cadata=...)`), the fixed
  server name, and an `HTTPSConnection` subclass that passes that name for `urllib`.
- `config.py`: `url` is `wss://host:443/ws` when `board-cert.pem` exists, else `ws://` as
  today. `app.py` passes `ssl=` and `server_hostname=` to `websockets.connect` and keeps
  `proxy=None`.
- `ota.py`, `debug.py`, `updates.py` (through `ota`): the same switch for `https://`, with
  an opener that has `ProxyHandler({})` and the pinned HTTPS handler.
- No downgrade: with a saved certificate the companion never falls back to plaintext, even
  when TLS fails; it reports "the board's certificate changed: pair again".
  Without one, it keeps `ws://`, and `bureau doctor` says "not encrypted: run `bureau pair`
  again". Pairing again also replaces the old token, which has been sent in clear before.
- `tools/mock_board.py`: `--tls` serves with a test certificate kept in
  `companion/tests/fixtures/tls/` (test-only key, labelled as such).
- Tests: the pinned certificate is accepted; another certificate is refused; the fixed
  server name is used whatever the address; no proxy is used; no fallback to `ws://` once a
  certificate is saved; pairing saves the certificate and token; an update and a debug
  screenshot go over HTTPS to the mock board.

## Phase 5: protocol and documents (S)

- PROTOCOL.md: Transport (`wss://<hostname>.local/ws` on 443, the TXT record, pinning,
  the fixed name), Pairing (the fingerprint), Firmware update and Debug pages (HTTPS). The
  envelope and every message stay the same, so `protocol/fixtures/` doesn't change.
- docs/SECURITY.md: move transport encryption to what is protected; describe the remaining
  pairing-time risk (decision 4) and the "New identity" button.
- AGENTS.md (Security requirements), docs/ENGINEERING_STATUS.md (known trade-offs, budget),
  README.
- `docs/adr/0003-the-boards-own-certificate-pinned-at-pairing.md`: decisions 1 to 4 and the
  options turned down (a public CA via DNS-01, a pre-shared key, MQTT over TLS).

## Phase 6: plaintext off (S, a release later)

Done 2026-12-11 (fix/firmware-security) in its simplest form: the three `PLAIN_*` values (now in
`hub_routes.c`) are false, port 80 answers those paths with `403` and a reason naming https and
`bureau pair`, unconditionally. The switch and `426` below were not built.

- Mechanism (ADR 0004): the `plain` column of `ROUTES[]` in `hub_server.c` (`PLAIN_WS`,
  `PLAIN_UPDATE`, `PLAIN_DEBUG`). False means the route is not registered on port 80 and the
  gate refuses it there (403; use 426 for `/update*` by changing one line in `hub_route_gate`).

- Settings > Computer: "Encrypted connections only", saved in NVS, on by default for a board
  with no paired computers and switched on by the user otherwise. When on, port 80 answers a
  `hello` or `pair` with `error` `tls_required` and the update endpoints with `426`; the
  shopping page stays.
- A release after that removes the plaintext paths from port 80 altogether.

## Compatibility

| Companion \ Board | Board before phase 3 | Board with HTTPS |
|---|---|---|
| Companion before phase 4 | as today | as today, over port 80 (until phase 6) |
| Companion with phase 4, paired before | as today (`ws://`) | `ws://` until you pair again; `doctor` says so |
| Companion with phase 4, paired again | can't happen: no TXT record, so `pair` stays plaintext | `wss://` and `https://` only |

## Risks

- **Internal RAM.** The second server's stack and mbedTLS's working memory during a
  handshake come out of the same DIRAM budget as everything else. Measure before and after
  phase 3; shrink the stack, or drop the debug pages from port 443, if it gets tight.
- **Reconnects.** The board calls the companion away after 5 s of silence; a TLS reconnect
  must stay well inside that. Measure the handshake on weak Wi-Fi.
- **The PC's clock.** Python checks the certificate's dates against the computer's clock;
  the fixed 2026-2125 range keeps that harmless.
- **A lost signing key** means Wi-Fi updates stop until the board is reflashed over USB with
  an image signed by a new key (docs/SECURITY.md). Keep the key outside the repository and
  back it up.

## Later

- SPAKE2 (or another PAKE) keyed by the six-digit code, so an active attacker during pairing
  learns nothing and gets no token.
- Encrypting NVS (needs flash encryption: eFuses; out of scope by the project's rules).

## Done when

- A packet capture on the LAN during pairing, a session and an update shows no token, no
  payload and no album art in clear.
- A computer with another certificate, or an unsigned or wrongly signed image, is refused.
- Host tests, companion tests, `bureau doctor`, the simulator renders and `idf.py size` are
  green, and the budget numbers are in docs/ENGINEERING_STATUS.md.
