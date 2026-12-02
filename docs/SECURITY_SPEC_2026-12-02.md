# Bureau security audit and remediation, 2026-12-02

The static audit covered firmware, the companion, OS hooks and providers, and
the release pipeline at `102f7a0cb5ca00db31529c1bfb512c44fdcb5795`. It
classified 11 findings as high, 22 as medium, and 14 as low.

## Findings

| ID | Audit finding |
| --- | --- |
| SEC-H01 | Global Claude and omp hooks could import Python from the active project. |
| SEC-H02 | CI exposed the firmware key while installing an unpinned signing dependency tree. |
| SEC-H03 | The signed-profile builder used a mutable image tag and passed an unchecked artifact to the signer. |
| SEC-H04 | Losing or corrupting the certificate pin could silently send a TLS-paired token in plaintext. |
| SEC-H05 | Re-pairing could associate one board's token with another board's certificate. |
| SEC-H06 | First-time pairing could issue a bearer token over plaintext. |
| SEC-H07 | A queued pairing reply could deliver its token after the socket descriptor was reused. |
| SEC-H08 | An unpaired companion could connect, send telemetry, and accept local actions. |
| SEC-H09 | OTA consent did not bind the uploaded digest, version, or downgrade permission. |
| SEC-H10 | Redirects could forward board and provider credentials across origins or onto HTTP. |
| SEC-H11 | Windows self-update could launch a downloaded installer without verifying its publisher. |
| SEC-M01 | Debug screenshots and touch telemetry could expose Wi-Fi password entry. |
| SEC-M02 | A wake-up touch could also activate a confirmation control. |
| SEC-M03 | Failed NVS writes could undo revocation, forgotten Wi-Fi, or security settings after a reboot. |
| SEC-M04 | Active-session revocation depended on best-effort queue delivery. |
| SEC-M05 | Automatic OTA grants could survive re-enabling confirmation. |
| SEC-M06 | A new firmware image could be confirmed before required HTTPS routes were ready. |
| SEC-M07 | Slow clients could occupy a listener, evict a companion, or hold an upload open. |
| SEC-M08 | Browser requests to OTA status could reach the authentication pause. |
| SEC-M09 | Saved Wi-Fi profiles could lose their authentication policy or truncate a 32-byte SSID. |
| SEC-M10 | Renewing the TLS identity could leave previous tokens valid. |
| SEC-M11 | A missing or invalid release checksum could allow an unchecked download. |
| SEC-M12 | Auto-OTA could accept a release with a different embedded version or an unpinned signing key. |
| SEC-M13 | HTTP redirects and timeouts could bypass response limits or exhaust worker threads. |
| SEC-M14 | Apple Home actions bypassed the shortcut launch rate limit. |
| SEC-M15 | Windows hook quoting allowed shell expansion in interpreter paths. |
| SEC-M16 | The workstation lock action could report success without locking it. |
| SEC-M17 | Default uptime labels exposed sensitive URL components. |
| SEC-M18 | Local file writers used predictable temporary names and permissive modes. |
| SEC-M19 | Transcript scanning followed symlinks and allocated unbounded lines. |
| SEC-M20 | BMP, transit, UDP, and OTA paths had resource-exhaustion cases. |
| SEC-M21 | CI lacked an independent public-key pin, and key generation could mishandle symlinks, races, or Git errors. |
| SEC-M22 | The Windows packaging toolchain resolved mutable versions during a release build. |
| SEC-L01 | Pairing and OTA expiry could wrap around on a long-running board. |
| SEC-L02 | Origin checks used HTTP defaults even on the TLS listener. |
| SEC-L03 | A controlled restart could lose pending settings, and settings access mixed atomic and ordinary operations. |
| SEC-L04 | HTTP Host checks could read a partially updated board IP. |
| SEC-L05 | An upload during rollback verification could consume its grant before failing. |
| SEC-L06 | Shopping persistence, item IDs, allocation failures, UI number bounds, weather defaults, and password-buffer lifetime needed fixes. |
| SEC-L07 | Protocol decoding left some errors, version fields, and frame sizes unchecked. |
| SEC-L08 | Transport errors could stop update checks or be recorded as user declines. |
| SEC-L09 | Untrusted device strings and exceptions could reach the terminal or logs. |
| SEC-L10 | Diagnostics, process output, spool scans, and BLE callbacks could block or exceed bounds. |
| SEC-L11 | Autostart quoting, system binary lookup, process identity, and hook path ownership needed checks. |
| SEC-L12 | Uptime URLs, non-finite transit data, mock-board logging, and optimistic light state needed validation. |
| SEC-L13 | Installer drafting, packaging contents, license paths, firmware version ordering, and native test dependencies had gaps. |
| SEC-L14 | The signed-profile boot behavior, shared authentication pause, debug transport, and CI runners were documented incorrectly. |

## Code changes

- The signed-profile jobs build with ESP-IDF 6.1.1 pinned by digest, check
  `dependencies.lock` and the generated signing flags, and pass the unsigned
  intermediate to a separate signer. That signer validates the embedded app
  metadata, installs hash-locked tools before receiving the key, and signs
  offline. It checks the RSA-3072 public-key digest when configured. Local
  key generation checks the physical directory and publishes the key with an
  atomic no-clobber link. This addresses SEC-H02, SEC-H03, and SEC-M21.
- Windows packaging uses pinned uv, Hatchling, PyInstaller, and Inno Setup.
  The installer excludes the mock board and its crypto dependency. License
  collection checks resolved source and destination paths. CI requires a
  versioned installer and matching SHA-256 sidecar and drafts from `main`.
  Firmware drafts require a version newer than published firmware. Native
  builds verify cJSON and Mbed TLS checkouts against their pinned commits.
  These changes address SEC-M22 and SEC-L13. The signed profile and protocol
  docs describe the boot abort, TLS pairing, and HTTP behavior from SEC-L14.
- The runtime changes implement isolated hook launches, atomic credential/pin
  binding (including durable migration of legacy TLS pairings and binding
  validation during token rotation), HTTP and WebSocket redirect blocking,
  fail-closed release checksums for both firmware and companion updates,
  Windows Authenticode publisher verification (keeping official Windows builds
  check-only until a pinned publisher is configured), TLS-only pairing,
  connection-generation and ownership checks on socket lifecycle/writes, OTA
  grants bound to version/SHA-256 and explicit downgrade consent,
  sensitive-screen debug suppression, wake-touch and slide-off-Allow input
  guards, NVS error propagation with retryable pending revocations, and Wi-Fi
  auth-policy persistence across setup and automatic reconnect. Verified via
  the full companion suite (791 passed, 17 skipped, 1 xpassed), `bureau doctor`,
  `uv lock --check`, all 13 firmware C host test suites (including ASan/UBSan),
  TLS handshake tests (6/6), LVGL 9.2.2 update-dialog gesture tests (4/4), and
  a full ESP-IDF 6.1.1 ESP32-S3 build (`1,872,994` bytes, `189,642` bytes DIRAM
  free).

The signing job still trusts the pinned build pipeline to produce the intended
code. The app description validates artifact identity and version. An
independent reproducible build would provide a stronger provenance check.

## Owner actions

1. Restrict the GitHub `signing` Environment to `main`. Move
   `BUREAU_SIGNING_KEY` into it and set the repository Actions variable
   `BUREAU_SIGNING_PUBKEY_SHA256` from the known-good public key. Restrict the
   `release` Environment to `main`. See [Security](SECURITY.md#ci).
2. Obtain an Authenticode code-signing certificate, sign the Windows installer
   before generating its checksum, and configure the expected publisher in
   the companion before enabling automatic installation for official builds.
3. Test `sdkconfig.signed` on physical hardware. Confirm that the signed image
   boots, an unsigned or wrong-key OTA is rejected, a same-key OTA succeeds,
   and USB recovery works.
4. Complete [WSS Plan phase 6](WSS_PLAN.md) after legacy companions migrate.
   Retire WebSocket, update, and debug routes on port 80. The shopping page
   continues to use HTTP by design.
