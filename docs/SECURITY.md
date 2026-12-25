# Security

Bureau is a desk display on a home or office LAN. This page says what it
protects, what it doesn't, and how to use the two features that matter most:
pairing and (optional) signed firmware updates.

## Threat model

**Assets.** The companion token (it signs a computer in and authorises firmware
updates over Wi-Fi), the Wi-Fi passwords saved on the board, the firmware
itself, and whatever the companion sends (system stats, now playing, calendar
countdown titles, Claude Code project names). The companion's own secrets
(STM key, GitHub token, calendar feed URLs) never leave the computer.

**Who we defend against.**

| Attacker | Can they… | Defence |
|---|---|---|
| A web page in a browser on the LAN (cross-site) | read or edit the shopping list, open the WebSocket, try tokens, post firmware | `Origin` must match `Host` (POSTs, WebSocket); `/update` refuses any request with `Origin`; JSON depth and size limits |
| A web page using **DNS rebinding** (its domain re-pointed at the board) | the same, "same-origin" | Shopping validates `Host`. WebSocket browser handshakes and debug routes validate the origin against the listener. Update routes reject browser requests carrying `Origin` or Fetch Metadata before checking the token. The route gate is `hub_route_gate` (docs/adr/0004). |
| Anyone on the LAN, or a web page, asking for the **debug pages** (`GET /debug/screenshot`, `/debug/perf`) | see what is on the screen (calendar titles, project names), probe the board | off by default (Settings > Computer > Debug pages, a switch someone at the desk must flip); then a paired computer's token (same constant-time check and 1 s pause as `/update`), refused when no computer is paired, `Host` must be the board's, and an `Origin` must equal `Host` (a plain browser can't send the token header cross-site anyway) |
| Another device on the LAN, not in the browser | guess the token | 32-byte random tokens from pairing; constant-time compare; 1 s lockout after each wrong token |
| …during pairing | guess the 6-digit code | only while the code is on screen (someone is at the desk), 2 min, single use, 5 wrong codes burn it and lock pairing for 60 s; 1 s pause after each wrong code. A guesser has ≤ 5 tries per code: 5 in 1,000,000 |
| …sniffing traffic | read the token, the data | a computer paired over TLS: everything to and from it is encrypted, and the board's certificate is the only one it trusts (see "Encrypted connections"). A computer paired before the board had TLS is refused on port 80 (`403`, no companion route is served there) until it pairs again; the Rust companion refuses its saved plaintext record itself ("pair again") |
| …in the middle, actively | pose as the board | after pairing: no (the companion trusts only the certificate it saved). During the two-minute pairing window: the person compares the fingerprint on the board with the one `bureau pair` prints |
| …holding a sniffed token | push firmware over Wi-Fi | with the **signed-update profile**: only images signed with your key are accepted |
| Someone with the board in their hands | anything | **not defended**: USB flashing, flash read-out |

**The debug pages** are a new read-only surface (PROTOCOL.md, "Debug pages"). A screenshot is
the whole screen, so it can show private data: calendar and agent titles, and the Wi-Fi network
names on the scan screen. Debug screenshots and touch coordinates are suppressed during Wi-Fi
password entry and pairing (screenshots return `403` while either sensitive screen is open).
The debug pages are off at first start (also on a board that
updates from older firmware), the switch is one bit saved with the other settings, and a screenshot
is never stored on the board or logged (the log says only that a request was refused or a
screenshot not sent). They carry the token like `/update` does (encrypted for a computer paired
over TLS, in clear otherwise), and a holder of a sniffed token can read the screen while the
switch is on: leave it off when not debugging.
`bureau screenshot` saves the file where you say; don't share it before looking at it.

**Not protected (known, accepted trade-offs).**

- **Port 80 is plaintext, for the shopping page only.** `/ws`, `/update*` and `/debug/*` are
  not served there (docs/WSS_PLAN.md, phase 6, 2026-12-11): a companion paired before the board
  had TLS gets `403` naming https and `bureau pair`, and must pair again. The shopping page stays
  on plain HTTP by design (no password; a phone browser would warn about the self-signed
  certificate). Anyone on the LAN can still read and edit the list.
- **A slow sender holds a server task for at most ~5 s on port 80, ~15 s on 443** (5 s for the
  TLS handshake, 5 s from its end to the WebSocket upgrade, a fresh 5 s from the upgrade for its
  `hello`; back-to-back connections can keep the TLS task busy that long each time). Each listener has one task, and the
  socket receive timeout restarts with every byte, so a peer could trickle a request (or a TLS
  ClientHello) for hours. Every socket now has an absolute 5 s deadline until it signs in (port 80
  and 443 from `on_open`; 443's handshake timed from the first 250 ms look that lists it), and a
  reply to a request that didn't sign in closes its socket. A signed-in companion or upload has no
  deadline (`hub_server.c`, `hub_sockets.c`). Many peers in turn can still keep the shopping page
  slow; that is the LAN's to defend.
- **Pairing trusts on first use.** A short code can't stop an active attacker who sits between
  the computer and the board during the pairing window and presents their own certificate; the
  fingerprint comparison is what catches that, so do look. A PAKE keyed by the code would close
  it (listed under "Later" in docs/WSS_PLAN.md).
- **The shopping list has no password**, by design (a phone on the Wi-Fi edits
  it). Anyone on the LAN can read and change it.
- **Physical access wins.** Flash encryption and hardware Secure Boot are off
  (they burn eFuses and are irreversible). Someone with the board and a USB
  cable can read the saved Wi-Fi passwords and tokens from NVS, or flash any
  firmware.
- **Without the signed-update profile**, a valid token is enough to install any
  firmware built from the Bureau project (the board checks the chip, integrity
  and project name, not who built it).
- **Older firmware is refused by mistake-proofing, not by force.** An image whose version
  (`MAJOR.MINOR.BUILD` in its app description) is lower than the running firmware's gets
  `400` unless the board approved a downgrade (`bureau update --force`). By default,
  `BUILD` is the number of whole hours from 2026-01-01 UTC to the commit timestamp.
  Two builds from the same hour compare equal and can be installed over Wi-Fi. The draft
  workflow requires a strictly newer version than every published firmware release and
  accepts a manual `build_number` override. Hardware anti-rollback (`secure_version`)
  remains disabled.
- **Firmware updates need a tap on the board** (Settings > Computer > "Confirm updates here",
  on by default; PROTOCOL.md, "Allow on the board first"). A token holder, and a sniffed or
  impersonated token, can no longer install anything without someone looking at the screen:
  Deny, or 60 s without an answer, is `403`, and after a refusal nobody can ask again for 15 s.
  A request carrying a version or SHA-256 digest binds the grant to that version or digest.
  The board checks the supplied values against the upload. Switching confirmation off is done
  on the board's own screen and lets the board issue grants automatically.
- The companion never downloads or offers board firmware by itself: `bureau check-update` only
  says whether GitHub Releases has a newer one, and a person installs it with
  `bureau update <file>`. Release images are built with the signed-update
  profile and signed with the repository's `BUREAU_SIGNING_KEY` by the "Draft release" workflow,
  from `main` only (it fails rather than draft an unsigned image), so a board running that
  profile with the same key takes them, and a board on the default profile that installs one
  moves to the signed profile. A board signed with a different key refuses them.
- An attacker on the LAN can stop a pairing in progress by sending 5 wrong
  codes (denial of service); the user waits a minute and opens a new code.
- mDNS answers can be spoofed on the LAN. A computer paired over TLS sends nothing to an
  impostor (it hasn't the board's key, so the handshake fails before `hello`). A computer paired
  before the board had TLS still sends its token to whatever answers `bureau.local` (in `hello`,
  and in `X-Bureau-Token` for `bureau update`), so any host on the LAN can collect it by
  impersonating the board, then sign in or (without the signed-update profile) install firmware:
  pair it again. During `bureau pair` an impostor could present its own certificate and relay the
  code to the real board; the fingerprint comparison is the defence (see "Pairing trusts on first
  use"). See `docs/SECURITY_REVIEW_2026-11-28.md` (C1a).
  Until then, reserve the board's address in the router and set `[board] host = "<its IP>"` in
  `config.toml`: `bureau run` and `bureau update` then don't use mDNS at all.

## Pairing

The board makes the token; nobody types or copies a secret.

1. On the board: Settings > Computer > Pair a computer. (A board that nobody can
   sign in to shows the code by itself once Wi-Fi works, once per start.)
2. On the computer: `bureau pair`. It finds the board over mDNS (`_bureau._tcp`;
   `--host` to name one), asks for the code, and stores the new token in the OS
   keychain (Windows Credential Manager, macOS Keychain, Secret Service).
3. Start Bureau from the Start menu (its settings have "Start with Windows"), or `bureau run`.

Details: [PROTOCOL.md](../PROTOCOL.md) (`pair`, `paired`). The board keeps up to
4 computers (Settings > Computer lists them, with Unpair). The menuconfig token
(`CONFIG_BUREAU_TOKEN`) still works alongside, unless it is empty or
`change-me`, which never sign anyone in. While no computer is paired and no
menuconfig token is set, updates over Wi-Fi are refused (flash over USB).

Code: `firmware/main/pair_book.c` (the rules, pure: the code, who may sign in, what a failed save
leaves; host-tested in `firmware/tests/test_security.c`), `pair.c` (lock, random numbers, NVS), `hub_session.c` (`on_pair`, `check_token`; host-tested in
`firmware/tests/test_session.c`),
`companion-rs/crates/bureau-core/src/pairing.rs`.

## Encrypted connections (TLS)

The board makes its own identity on its first start: an ECDSA P-256 key and a self-signed
certificate, kept in NVS (`tls_identity.c`; made after Wi-Fi is up, because the ESP32's random
number generator is only truly random with the radio on). Its fingerprint is in Settings >
Computer and under the pairing code.

- `bureau pair` reads the board's certificate, prints its fingerprint, and continues only when
  the person says it matches the board's screen. It then pairs over `wss://` and saves the token
  with its expected pin in the OS keychain. The public certificate is stored next to `config.toml`.
  Current firmware requires TLS to issue a new token.
- From then on the companion trusts that certificate alone (`companion-rs/crates/bureau-core/src/tls.rs`):
  `CERT_REQUIRED`, TLS 1.2 or newer, strict X.509 checks, and the hostname checked against the
  fixed `bureau-board.invalid` in every board's certificate. The WebSocket, firmware updates and
  the debug pages all go over it, on port 443; the companion never falls back to port 80.
- A different certificate fails the connection with "pair again". That happens after
  Settings > Computer > New identity (the board forgets its key and makes another; every computer
  must pair again) or if something stands in between.
- The board binds its saved pairing list to the full certificate SHA-256 in NVS. Existing
  lists without a binding are adopted only with a successfully loaded identity. A reset
  saves the empty pairing list before erasing the key. If the key is lost, the board clears
  old credentials before saving a replacement. Failed binding disables paired sign-in and
  pairing for that boot. An unreadable or invalid identity stays on flash with HTTPS disabled.
  Restart first. If needed, use New identity in Settings and pair each computer again.
  A separately configured build-time token is independent of this list.
- If the board cannot open NVS at boot, it leaves the partition intact. A trial build restarts
  for rollback. Otherwise network services stay off and the screen explains recovery. Restart
  first; after a downgrade, install the newer firmware again over USB. If the partition itself is
  damaged, "Erase saved data" on that screen (asked twice) deletes Wi-Fi, pairings, the identity,
  settings and the shopping list. The same over USB: `esptool erase-region 0x9000 0x6000`.
- The one place a certificate is read without being trusted is that first look at pairing
  (`tls.peek_certificate`): nothing is sent over it, and nothing it returns is used until the
  person confirms the fingerprint.
- The board's private key is in NVS, which is not encrypted: someone with the board and a USB
  cable can read it (see "Physical access").

## Signed firmware updates (opt-in, off by default)

The update prompt shows the signature policy compiled into the running board. The computer
supplies its name and proposed version. Its optional source header cannot establish provenance
and never changes the wording of the approval.

The shipped `sdkconfig.defaults` builds **unsigned** firmware. Updates over
Wi-Fi require a token and, by default, approval on the board. The `sdkconfig.signed` profile turns on ESP-IDF's
"Require signed app images" **without** hardware Secure Boot:

```
CONFIG_SECURE_SIGNED_APPS_NO_SECURE_BOOT=y
CONFIG_SECURE_SIGNED_ON_UPDATE_NO_SECURE_BOOT=y
CONFIG_SECURE_SIGNED_APPS_RSA_SCHEME=y          # RSA-3072 / RSA-PSS (Secure Boot V2 format); the S3's scheme
# CONFIG_SECURE_BOOT_BUILD_SIGNED_BINARIES is not set   (sign as a separate step)
```

What it does: `esp_ota_end()` verifies the new image's signature block, and only
trusts the public key found in the signature block of the firmware **currently
running**. Hardware Secure Boot stays off. You can recover the board over USB
by flashing a signed image of this profile or an image for the default profile.

Consequences to know before turning it on:

- Once a board runs signed-update firmware, updates over Wi-Fi are accepted
  **only if signed with that same key**. Lose the key and you can update that
  board over USB only.
- Flash the **signed** app when using this profile. In ESP-IDF 6.1.1,
  `check_signature_on_update_check()` calls `abort()` during startup when the
  running app lacks a valid signature block. The local signing script places
  the unsigned app under `build-signed/unsigned/`. Flash with `flash_args_signed`
  from `build-signed/`, which selects the verified `bureau-signed.bin`. The
  standard ESP-IDF flash arguments in the build tree select the unsigned app.
- To change keys: flash, over USB, an image signed with the new key.
- It protects against someone who has the token (e.g. sniffed it) pushing their
  own firmware. It does not protect against physical access (no Secure Boot).

Separate signing keeps the private key out of the source tree and developer
build directories. The CI builder hands an unsigned intermediate to a separate
signing job. Only the signed app is staged as a flashable artifact for this profile.

### How to

```bash
. $IDF_PATH/export.sh
cd firmware
tools/signing.sh keygen ~/secure/bureau-signing.pem     # once; refuses paths inside a git repo
tools/signing.sh build  ~/secure/bureau-signing.pem     # build-signed/bureau-signed.bin
# First time, over USB (writes bootloader, partition table and the SIGNED app):
(cd build-signed && esptool.py --chip esp32s3 -p PORT write_flash @flash_args_signed)
# Afterwards, over Wi-Fi:
bureau update build-signed/bureau-signed.bin
```

`tools/signing.sh sign|verify|pubkey` sign an existing `bureau.bin`, check a
signature, or export the public key (safe to share; `verify` accepts it).
`bureau update` warns when an image carries no signature. Settings > About on
the board shows "Firmware updates: Signature checked" with this profile, and
"Signature not checked" without it.

Keep the key out of the repository (`.gitignore` covers `*.pem`, `firmware/keys/`),
back it up offline, and treat it like a password.

### Checking an image from GitHub (not in use)

A board on the default profile checks no signature, so it would install whatever a companion
sends it. An image a person picked from their own disk (`bureau update <file>`) stays their
choice: unsigned developer images are allowed, with a note. The companion downloads no firmware
from GitHub. If it ever does, the image must first pass `bureau_core::firmware_signature`, which
is kept for that. The download that used it (`updates::download_image`, which also checked the
size, the published SHA-256 and the version) had no caller and was removed; it is in commit
988a5e3. What was required of such an image:

- the image is whole 4 KB sectors and its last sector starts with an RSA signature block
  (magic `0xE7`, version `0x02`) whose CRC-32 is right;
- the block's SHA-256 is that of everything before the signature sector;
- the SHA-256 of the block's public key, as a DER SubjectPublicKeyInfo, equals the digest pinned
  at build time;
- the RSA-PSS signature (SHA-256, MGF1, 32-byte salt) verifies with that key (`ring`);
- the rest of the signature sector is erased (0xFF): nothing unsigned rides along, and a second
  signature block is refused (one key per release);
- the image's own version is the release's: a valid signature proves who signed, not which
  build, so an older signed image put under a newer tag is refused.

An offer must also refuse a version not newer than the board's, and the release companion's build
should then fail when `BUREAU_SIGNING_PUBKEY_SHA256` is missing.

**Where the expected key comes from.** The same digest the release workflows check the signing
key against: the repository variable `BUREAU_SIGNING_PUBKEY_SHA256`. The companion reads it at
**build time** from the environment variable of the same name (`option_env!`, like the
self-update key `BUREAU_RELEASE_PUBKEY`). The public key itself needs no copy in the repository:
every signature block carries the key, and the pin decides whether it is ours. Without the
variable no image passes, so a forgotten setting fails closed. To set it:

```bash
tools/signing.sh pubkey ~/secure/bureau-signing.pem bureau-public.pem
digest="$(openssl pkey -pubin -in bureau-public.pem -outform DER | openssl dgst -sha256 -r | cut -d' ' -f1)"
gh variable set BUREAU_SIGNING_PUBKEY_SHA256 --body "$digest"     # the workflows' pin
BUREAU_SIGNING_PUBKEY_SHA256="$digest" cargo build --release ...  # every companion build that ships
```

Tests use two images signed by `espsecure` with throwaway keys whose private halves were
discarded (`companion-rs/crates/bureau-core/tests/fixtures/firmware_signature/`).

### CI

The profile is opt-in: `firmware/sdkconfig.signed` is never used by a plain `idf.py build`.
The `firmware-signed` job in `.github/workflows/ci.yml` builds the profile, unsigned, only for a
push to `main` that changes the firmware, or for a run started by hand with `signed` ticked (on any
branch); pull requests don't build it (since 2026-12-11). Only
on `main` (a push, or a run started by hand from `main` with `signed` ticked)
does the image go on to the `firmware-sign` job, which signs it with the
`BUREAU_SIGNING_KEY` secret (the PEM's contents), verifies it and uploads
`bureau-signed.bin`; without the secret it only prints a notice. The "Draft
release" workflow (`release-draft.yml`) follows the same rule and fails when
started from any other branch. Both sign through one reusable workflow,
`sign-firmware.yml`, so main's CI exercises what a release uses. Normal CI never
needs the secret.

The signed-profile builders use a digest-pinned ESP-IDF image and verify the
dependency lock and generated signing settings. The checkout-free signing job
checks the image's embedded project and version. It installs the PyPI
hash-locked tools in a keyless step, then signs and verifies in a container with
networking disabled. The draft job receives only the signed release image.

Repository owner setup:

1. Create the `signing` Environment in Settings > Environments. Restrict
   deployment branches to `main` and move `BUREAU_SIGNING_KEY` into that
   Environment's secrets. Restrict the Windows installer's `release`
   Environment to `main` as well. Until the key is moved and the repository secret
   deleted, a workflow pushed to any branch can read it: the restriction covers only
   the Environment's own secrets.
2. From the known-good public key, independently calculate the SHA-256 of its
   DER-encoded SubjectPublicKeyInfo. Set the 64-character hex digest as the
   repository Actions variable `BUREAU_SIGNING_PUBKEY_SHA256`.

   ```bash
   tools/signing.sh pubkey ~/secure/bureau-signing.pem bureau-public.pem
   openssl pkey -pubin -in bureau-public.pem -outform DER | openssl dgst -sha256
   ```

   The signing job logs the public-key digest and stops before signing if it
   differs from the configured value. With the variable unset, the Draft release
   workflow refuses to sign (it fails with this command); main's CI signs with a
   warning instead, so its builds keep going.

   ```bash
   gh variable set BUREAU_SIGNING_PUBKEY_SHA256 --body <the 64-character digest>
   ```

### App releases

The Windows app has its own key: Ed25519, made by `release_sign keygen`, its public half compiled
into every release build (`BUREAU_RELEASE_PUBKEY`). An installed Bureau takes an installer from
GitHub only with a manifest signed by that key (`bureau-core/src/selfupdate.rs`).

The "Draft app release" workflow (`release-app-draft.yml`, by hand, from `main` only) builds the
installer, signs its manifest, has Bureau's own verifier check the result, and attaches the files to
a draft release. A person publishes it. The job that holds the key has no checkout and signs in a
container without a network; the job that builds never sees the key.

Owner setup:

1. `gh variable set BUREAU_RELEASE_PUBKEY --body <the 64 hex digits keygen printed>`
2. `base64 -w0 bureau-release.key | gh secret set BUREAU_RELEASE_KEY --env signing`
   (the `signing` Environment, which only `main` can use)

**Trade-off.** With the key only on the publisher's computer, a stolen GitHub account could not make
an installed Bureau run anything. With it in the `signing` Environment, someone who can push to
`main` and run workflows can sign an update; people still have to confirm it in the app. The firmware
key has the same trade-off. To keep the key off GitHub, leave the secret out and sign by hand:
`release_sign sign <key> <tag> <installer>`.

Losing the key means installed apps take no more updates: each needs a new installer run by hand.
Back it up offline.

### Verified so far (2026-11-25 in a container, 2026-12-24 on a board)

- Both profiles build with ESP-IDF v6.1 (the signed profile not re-checked since the move from v5.5) (`idf.py build`, 0 warnings).
- `espsecure` signs the profile's image, and `verify_signature` accepts it with
  the right key or its public half, and rejects another key, a one-bit change
  and an unsigned image.
- On a board running the signed profile (0.2.8447), after Allow on its screen: `bureau update`
  with an unsigned image got `400`, one signed with another key `400`, and one signed with the
  right key was installed. The check is ESP-IDF's (`esp_secure_boot_verify_signature` against
  the running app's key).

## Wi-Fi credentials

Networks entered on the screen are kept in NVS (`wifi_store.c`, up to 5, SSID
≤ 32 bytes, password ≤ 64), never logged by Bureau, and wiped from the blob when
forgotten. ESP-IDF's Wi-Fi driver does write the SSID (not the password) to the USB log
as it connects. The Wi-Fi driver's own copy is kept in RAM only
(`WIFI_STORAGE_RAM`). NVS is not encrypted (see "Physical access").

## The companion's secrets

The Rust companion reads every secret (board token, STM, Transit, GitHub and Govee keys) through
one module, `bureau_core::secrets::Secrets`: its environment variable (`BUREAU_TOKEN`,
`BUREAU_GITHUB_TOKEN`, …) beats the OS keychain, values are trimmed, and one that is empty or only
spaces counts as not set. The settings window writes keys to the keychain and never reads one back.

**The GitHub token and release checks (changed 2026-12-05).** The 2026-12-02 review
(docs/REVIEW_2026-12-02.md, "Low — companion") noted that private-repo firmware updates got the
GitHub token only when config.toml had a `[github]` section, while self-update read the keychain
directly. The rule is now one rule for every release check (`bureau check-update`,
`bureau self-update` and the tray app's update check): they always read the GitHub token,
because the release repository is private and its releases can't be listed without it. Only the
GitHub tab (the feed) needs `[github]`. The release client (`bureau-runtime/src/github_http.rs`)
puts the token only in the `Authorization` header of requests to `api.github.com` and drops it on
any redirect to another host; it is never logged, and a computer with no token saved simply
checks without one.

## Addresses the companion asks

**Calendars (changed 2026-12-15).** The companion reads the calendar addresses in `[countdowns]
urls`, wherever they are: one that the person typed may be on their own network (a Nextcloud at
home), and may redirect inside it. A public one may not lead the companion inside: every redirect
is judged by the addresses its name resolves to, not by how it is written, and the connection goes
only to the addresses that were checked (`bureau-runtime/src/calendar_http.rs`, the same check as
the website checks', which follow one rule, `bureau-runtime/src/redirects.rs`: the person's own host
keeps the addresses it had on every later hop, so a name that changes its answer between two hops
cannot lead the connection elsewhere). Behind a system proxy, which looks the name up again, this holds only as far
as both get the same answer.

**Lights.** A light's address in config.toml must be on the home network (private or link-local
IPv4) or this computer; any other is refused with a note, so a light command never goes to the
internet.

## Reporting

Open a private security advisory on the GitHub repository rather than a public
issue.
