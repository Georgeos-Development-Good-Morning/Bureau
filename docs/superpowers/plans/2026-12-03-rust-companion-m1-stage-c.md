# Rust companion M1, stage C (pair, update, check-update, board-info, self-update) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The Rust companion pairs with a board, sends firmware over Wi-Fi, checks GitHub for newer firmware, prints what the board last reported, and updates itself, each as the Python companion does it, with a pinned publisher for self-update.

**Architecture:** New modules in `bureau-core` (atomic file writes, a single unverified-certificate read, board HTTPS, mDNS, pairing, firmware upload, releases, self-update, diag file) and thin commands in `bureau-cli` that talk to a person through a small `Console` trait so tests can play the person. The board is always reached over TLS pinned to its saved certificate; GitHub is reached over reqwest with the system roots. Everything is tested against in-process fake boards and the Python mock board.

**Tech Stack:** As M1 (Rust 1.100, Tokio, rustls/ring, tokio-tungstenite, serde_json) plus `reqwest 0.13.5` (rustls without a bundled provider, system proxy) in `bureau-cli` only, and `ring` Ed25519 for release signatures.

---

---

## Ground rules for every task

(Copied from the M0 plan and updated.)

- Work on branch `dev` (stages A and B were built there). Never push without asking. Do not commit anything under `companion/` except where a task says so (Python is frozen: bug fixes only).
- **Never run cargo on Windows itself:** Trend Micro blocks cargo's build-script exes. Edit files and run git on Windows; run cargo in WSL on the same tree, with the target dir on the Linux side:
  `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo ...'`
- To run something on Windows (Windows-only tests, `bureau probe`, `run`, `doctor`, the app): cross-compile with `--target x86_64-pc-windows-gnu` and copy to `companion-rs\target\win\` (excepted from Trend Micro). Task 1 adds `scripts/win-build.sh` and `scripts/win-test.sh` for this; use them instead of hand-copying. If an exe is blocked anyway, stop and report; never work around the antivirus. CI builds the MSVC target.
- After every task, in WSL: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings`. All must be clean before the commit. (The Tauri app is outside this workspace, Task 2; it has its own commands, listed in stage E.)
- Windows-only tests (`#[cfg(windows)]`) are built in WSL with `scripts/win-test.sh <package>` and run from `target\win\`. A task that adds one says so.
- Never log or print a token, a key or a calendar URL. Tokens live in the `Token` type; `Debug` prints `Token(<redacted>)`. A webhook, API key or calendar URL in an error text is scrubbed before it is logged (stage C adds `redact`).
- The Python companion (installed `Bureau.exe`) must be **quit** before running `bureau run` on this PC: both use `%APPDATA%\bureau\companion.lock`. `probe`, `doctor` and `board-info` do not take the lock.
- Nothing the board sends is executed. `action` only names an id; the companion looks it up in its own config (AGENTS.md). No `shell=True` equivalent: no `cmd /c`, no PowerShell, no string handed to a shell. Process start is `CreateProcessW` on the configured line or `ShellExecuteW` on a configured target, never on anything from the board.
- The `windows` crate changes signatures between versions. The code below is written for windows 0.101 (the version M0's `Cargo.lock` has). If the compiler disagrees (for example `Option<u32>` against `u32`, a handle newtype, `WIN32_ERROR` against `Result`), adapt the call; do not change the behaviour. OS calls are kept in small functions so the adaptation is local, and the logic around them is pure and tested on Linux.
- Python parity: tests marked **golden** compare Rust output with files recorded from the Python companion (Task 6 sets up the recorder). The Rust tests never run Python. Re-record only when the Python behaviour is deliberately changed (it is frozen, so: almost never).
- Commit messages end with the attribution line the session gives; `git add` only the files the task names.

## What this plan is, and what it was checked against

This is the detailed plan for **stage C** of `2026-12-03-rust-companion-m1.md` (outline there at "Stage C"). Stages A and B are done: `Assembly`, `run::run(&Config)`, the dispatcher and `Poller::poll_fresh` exist. Every code block below was written and run before this plan was written, in a scratch copy of the tree at commit `8eccc5a` (`dev`): `cargo test --workspace` passes in WSL (the Rust fakes), the new Python mock-board tests pass (16), and the ignored parity tests pass against the real Python mock board (`mock_board` 1, `mock_pair_update` 5). Nothing from this plan has been written into `companion-rs/` or `companion/` yet.

Checked against: `PROTOCOL.md`, `firmware/main/ota.c`, `firmware/main/ota_ask.c`, `docs/adr/0003` (pinned certificates), and the Python originals `pairing.py`, `selfupdate.py`, `ota.py`, `updates.py`, `releases.py`, the `update`/`check-update`/`board-info` commands, the diag sink in `app.py` and the tests under `companion/tests/`.

**How the code blocks are given.** A new file is given whole: its tests in step 1, everything above the test module in step 3. A change to an existing file is a unified diff against `8eccc5a`, split into the test part (step 1) and the implementation part (step 3). The diffs are written with LF line endings; if a file in your checkout has CRLF, apply the diff by intent (the hunks are small and exact), do not convert the file. If `dev` has moved on and a hunk does not apply, merge it by hand; the surrounding lines show where it goes. Python is frozen except for bug fixes, with one exception this plan makes on purpose: the mock board (`companion/src/bureau/tools/mock_board.py`) gains an OTA endpoint, because it is the reference the Rust companion is tested against (the outline's C7).

**Dead-code warnings.** `bureau-cli` is a binary, so a module that is not used yet gives `dead_code` warnings until Task C16 wires the commands. In Tasks C7, C9, C11 and C15 run the tests, not clippy; clippy for the whole workspace runs in Task C16 and C19.

## HARDWARE: nothing in this plan flashes a board

**Sending firmware to the real board, pairing with it, or running any command of this plan against its address needs the user's explicit OK, every time, even for a "read-only" try.** AGENTS.md: never flash hardware, touch eFuses, publish releases or push without explicit approval. All tests here use the Python mock board and in-process fake boards. The real-board checkpoint at the end (Task C19) is a checklist for the user to approve and watch; an agent must not run it on its own. Likewise nothing here publishes a release: Task C14 builds the signing tool, it does not sign or upload anything.

## Decisions this plan encodes

| Question | Decision |
|---|---|
| Pairing trust | Trust on first use, exactly as Python: the unverified certificate read happens once, in `peek::peek_certificate`; the person compares the board's fingerprint (`AB12 CD34 ...`, first 8 bytes of SHA-256) with the one the board's screen shows; only then is a code sent. The token is never sent before the certificate is pinned. A guard test (`tests/unverified_tls_only_in_peek.rs`) fails the build if any other source file relaxes TLS verification. |
| What pairing saves | `board-cert.pem` (one PEM, at most 8192 bytes) first, then the keychain record `board-token` as JSON v1 `{"v":1,"token","transport":"tls","cert_sha256"}` with compact separators in that key order, through `keyring.rs`'s Python-compatible naming. If the keychain write fails the previous certificate is put back. A bare token from before TLS is sealed to its old pin first. Under `pairing.lock`. |
| `--plaintext` | Dropped (already ADR 0005). `bureau pair` speaks only `wss://`. |
| Board HTTPS | Hand-rolled over `link::connect_tls` (fixed server name `bureau-board.invalid`, trust the saved certificate alone, no proxy, no redirects). Not reqwest: reqwest cannot fix the SNI and would read the system proxy. |
| mDNS | Hand-rolled (`mdns.rs`: one query, record parsing, `_bureau._tcp`, the `tls=` TXT port). The outline named the `mdns-sd` crate; a 400-line module with fixed-packet tests avoids a dependency that listens for the life of the program. Say if you prefer the crate. |
| Firmware update flow | Check the image (magic `0xE9`, app descriptor at offset 32, at most the 7 MB slot), note if unsigned, ask the board (`POST /update/request`, poll `GET /update/status` while the person presses Allow on the board), then `POST /update` with the single-use grant, progress every 10 %, then (default on, `--no-verify` to skip) ask the board which firmware it runs after the restart; a rollback is exit 1. A board without the question (404) uploads directly, as Python does. Downgrades need `--force`. |
| Check for firmware | `check-update` ports `updates.py` (settings, skipped versions read from Python's `updates-state.json`, read-only). The background offer loop is not in stage C (M2). |
| Releases | `releases.rs` ports `releases.py`: highest published version carrying the asset, `-pre` below release, unreadable never newer, digest or sidecar `.sha256` or release notes, token to `api.github.com` only. Stricter than Python: user-info, a port other than 443, backslashes and `.`/`..` repo names are refused. |
| Self-update trust anchor | **Pinned publisher by signed manifest, not Authenticode.** The release carries `release-manifest.json` (`{"v":1,"tag","asset","size","sha256"}`) and `release-manifest.json.sig` (base64 of an Ed25519 signature of those exact bytes). The public key is compiled in (`option_env!("BUREAU_RELEASE_PUBKEY")`, 64 hex digits); there is no run-time override. A build without the key says so and offers nothing to install. The manifest and the signature must come from the same release as the installer and name it byte for byte; GitHub's digest is never what is trusted. Reason: Python has no pinned publisher (`EXPECTED_PUBLISHER` empty) and no code-signing certificate exists yet. Authenticode (`WinVerifyTrust` plus a pinned subject) can be added later on top, once a certificate exists; it is not needed for this design to be safe. |
| Who holds the release key | The user, offline. `examples/release_sign.rs` (`keygen`, `sign`) runs on the publisher's computer; CI never sees the private key in this plan. |
| GitHub token | `BUREAU_GITHUB_TOKEN` or the keychain `github-token`, read by `main.rs`, never printed, sent only to `api.github.com`. Setting it (`set-github-token`) is not in stage C. |
| Mock board parity | The Python mock board gets `--ota-port` (a separate HTTPS port, because its WebSocket server cannot read request bodies) with knobs for answer, delay, confirm, legacy board, rollback, cooldown and slot size; `--firmware` sets the version the welcome reports. The Rust parity tests run at library level with an in-memory keychain, so the real Credential Manager is never touched. |
| `board-info --live`, `signing_pubkey` RSA image check | Not in stage C. `board-info` prints the last report from `board-diag.json`. |

## The installer interface stage F must honour

Self-update starts the downloaded installer; stage F's NSIS script is written to this:

- File name: `Bureau-Setup-<version>.exe` (case-insensitive prefix `bureau-setup-`, suffix `.exe`, a version in between), attached to a GitHub release together with `release-manifest.json` and `release-manifest.json.sig` for that exact tag.
- Command line: `Bureau-Setup-<version>.exe /S /UPDATE=1`. `/S` is silent (NSIS standard). `/UPDATE=1` means: close a running Bureau first, install over the old files, start the tray again.
- The installer writes an empty file `installed.marker` next to `Bureau.exe`. Only a program with that file beside it updates itself; a cargo build or a copied exe is told to update the way it was installed (`UPDATE_HINT`).
- The program starts the installer with `Command::new(path).args(["/S", "/UPDATE=1"])`: no shell, no `cmd /c`. A test fails if the code ever mentions a shell word.
- Authenticode on the installer is optional for stage F; if it is added it goes alongside the manifest check, never instead of it.

## File map

```
companion-rs/crates/bureau-core/
  Cargo.toml                         EDIT  tokio feature io-util
  src/atomic.rs                      NEW   write a file by temp + rename (0600 on unix)
  src/tls.rs                         EDIT  der_to_pem, save_cert, forget_cert, base64_encode pub
  src/secrets.rs                     EDIT  valid_token, board_credential_json, secret_value, by_name
  src/link.rs                        EDIT  connect_pinned, connect_tls
  src/testing.rs                     EDIT  http_board, dual_board, Replay (fake boards)
  src/peek.rs                        NEW   the one unverified certificate read
  src/boardhttp.rs                   NEW   HTTPS to the board, pinned
  src/mdns.rs                        NEW   find boards on the LAN
  src/pairing.rs                     NEW   pair message, save the pairing
  src/ota.rs                         NEW   check image, ask the board, upload, confirm
  src/releases.rs                    NEW   GitHub releases (port of releases.py)
  src/updates.rs                     NEW   firmware check settings and report
  src/board_info.rs                  NEW   board-diag.json: read, describe, DiagWriter
  src/selfupdate.rs                  NEW   signed-manifest self-update
  examples/release_sign.rs           NEW   keygen / sign
  tests/unverified_tls_only_in_peek.rs  NEW
companion-rs/crates/bureau-cli/
  Cargo.toml                         EDIT  reqwest, rustls, dev-dep bureau-core/testing
  src/console.rs                     NEW   Console trait, Stdio, test Script
  src/pair.rs, firmware.rs, github_http.rs, self_update.rs   NEW
  src/assemble.rs, run.rs, main.rs   EDIT
  tests/common/mod.rs, mock_pair_update.rs   NEW;  tests/mock_board.rs  EDIT
companion/src/bureau/tools/mock_board.py     EDIT  MockOta
companion/tests/test_mock_ota.py             NEW
docs/ENGINEERING_STATUS.md                   EDIT  a short section
```

## Stage C additions to the ground rules

- Branch: stage C continues on `dev`. Task C17 is the only one that touches `companion/`.
- Test names in the commands below are module filters (`-- atomic::`). `cargo test -p bureau-core --lib` runs the unit tests alone; `cargo test --workspace` is the full run.
- Python side commands run from `companion\` with `uv`; the WSL parity run needs `UV_PROJECT_ENVIRONMENT=$HOME/venv-stagec UV_LINK_MODE=copy` so uv does not touch the Windows `.venv`.
- A scripted `Console` plays the person in tests; no test reads real stdin.
- Never print a token, a code is not a secret but is not logged either, a certificate fingerprint may be printed, a calendar or webhook URL never.

## Tasks at a glance

| Task | What | Where |
|---|---|---|
| C1 | Atomic writes, certificate and token save helpers | `atomic.rs`, `tls.rs`, `secrets.rs` |
| C2 | Pinned connection helpers and fake boards for tests | `link.rs`, `testing.rs` |
| C3 | The one unverified certificate read, and its guard test | `peek.rs`, guard test |
| C4 | Board HTTPS | `boardhttp.rs` |
| C5 | mDNS | `mdns.rs` |
| C6 | Pairing (core) | `pairing.rs` |
| C7 | `bureau pair` | `console.rs`, `pair.rs` |
| C8 | Firmware upload (core) | `ota.rs` |
| C9 | `bureau update` | `firmware.rs` |
| C10 | GitHub releases (core) | `releases.rs` |
| C11 | GitHub over reqwest | `github_http.rs`, `Cargo.toml` |
| C12 | `check-update` settings and report | `updates.rs` |
| C13 | `board-info` and the diag sink | `board_info.rs`, `assemble.rs`, `run.rs` |
| C14 | Self-update core and the signing tool | `selfupdate.rs`, `release_sign.rs` |
| C15 | `bureau self-update` | `self_update.rs` |
| C16 | Wire the commands | `main.rs` |
| C17 | Python mock board: OTA | `mock_board.py`, `test_mock_ota.py` |
| C18 | Rust parity tests against the mock | `tests/common`, `mock_pair_update.rs` |
| C19 | Final checks, cross-build, status note, real-board checkpoint | docs |

---

## Tasks

### Task C1: Atomic writes, certificate and token save helpers

Pairing must never leave half a file: the certificate and the keychain record are written by temp file, sync and rename. This task adds the writer, the PEM helpers (`der_to_pem`, `save_cert`, `forget_cert`) and the small functions that build the keychain value exactly as Python's `write_board_credential` does (`board_credential_json`), accept only tokens a header can carry (`valid_token`), and look a secret up by name (`by_name`, `secret_value`).

**Files:**
- Create: `companion-rs/crates/bureau-core/src/atomic.rs`
- Modify: `companion-rs/crates/bureau-core/src/tls.rs`
- Modify: `companion-rs/crates/bureau-core/src/secrets.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod atomic;` (after `pub mod actions;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/atomic.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_file_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board-diag.json");
        write(&path, b"one").unwrap();
        write(&path, b"two, longer").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two, longer");
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "a temporary file was left behind");
    }

    #[test]
    fn creates_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a").join("b").join("f");
        write(&path, b"x").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"x");
    }

    #[test]
    fn a_crash_mid_write_leaves_the_old_file_intact() {
        // A crash is a temporary file that was never renamed: the target is untouched, and the
        // next write is not confused by the leftover.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        write(&path, b"good").unwrap();
        fs::write(dir.path().join(".f.99999.0.tmp"), b"half a wri").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"good");
        write(&path, b"better").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"better");
    }

    #[test]
    fn a_failed_write_leaves_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a-folder");
        fs::create_dir(&target).unwrap();
        assert!(write(&target, b"x").is_err()); // cannot rename a file over a folder
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a-folder"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        write(&path, b"x").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
```

In `companion-rs/crates/bureau-core/src/tls.rs` apply these test changes (unified diff, LF line endings; apply by intent if the file uses CRLF):

```diff
--- a/companion-rs/crates/bureau-core/src/tls.rs
+++ b/companion-rs/crates/bureau-core/src/tls.rs
@@ -389,4 +389,46 @@
             "expired must fail"
         );
     }
-}
+
+    #[test]
+    fn der_to_pem_is_one_certificate_in_64_columns() {
+        let der = fixture("tls_test.crt.der");
+        let pem = der_to_pem(&der);
+        assert!(
+            pem.starts_with("-----BEGIN CERTIFICATE-----\n")
+                && pem.ends_with("-----END CERTIFICATE-----\n")
+        );
+        assert!(pem.lines().all(|l| l.len() <= 64));
+        assert!(!pem.contains('\r'));
+        assert_eq!(parse_cert_pem(&pem).unwrap().as_ref(), der.as_slice());
+        assert!(pem.len() < MAX_CERT_BYTES);
+    }
+
+    #[test]
+    fn a_saved_certificate_loads_back_and_replaces_the_old_one() {
+        let dir = tempfile::tempdir().unwrap();
+        let first = CertificateDer::from(fixture("tls_test.crt.der"));
+        let second = CertificateDer::from(fixture("tls_other.crt.der"));
+        save_cert(dir.path(), &first).unwrap();
+        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, first);
+        save_cert(dir.path(), &second).unwrap();
+        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, second);
+    }
+
+    #[test]
+    fn something_that_is_not_a_certificate_is_never_saved() {
+        let dir = tempfile::tempdir().unwrap();
+        let junk = CertificateDer::from(vec![1u8, 2, 3, 4]);
+        assert!(save_cert(dir.path(), &junk).is_err());
+        assert!(!dir.path().join(CERT_FILE).exists());
+    }
+
+    #[test]
+    fn forgetting_says_whether_there_was_one() {
+        let dir = tempfile::tempdir().unwrap();
+        assert!(!forget_cert(dir.path()).unwrap());
+        save_cert(dir.path(), &CertificateDer::from(fixture("tls_test.crt.der"))).unwrap();
+        assert!(forget_cert(dir.path()).unwrap());
+        assert!(load_cert(dir.path()).unwrap().is_none());
+    }
+}
```

In `companion-rs/crates/bureau-core/src/secrets.rs` apply these test changes (unified diff, LF line endings; apply by intent if the file uses CRLF):

```diff
--- a/companion-rs/crates/bureau-core/src/secrets.rs
+++ b/companion-rs/crates/bureau-core/src/secrets.rs
@@ -166,6 +166,16 @@
     use super::*;
 
     #[test]
+    fn secrets_are_found_by_name_and_env_beats_keychain() {
+        assert_eq!(by_name("github").map(|s| (s.env, s.keyring_user)), Some(("BUREAU_GITHUB_TOKEN", "github-token")));
+        assert!(by_name("nope").is_none());
+        assert_eq!(secret_value(Some("env".into()), Some("kc".into())), "env");
+        assert_eq!(secret_value(Some(String::new()), Some("kc".into())), "kc", "an empty variable is not set");
+        assert_eq!(secret_value(None, Some("kc".into())), "kc");
+        assert_eq!(secret_value(None, None), "");
+    }
+
+    #[test]
     fn token_debug_never_shows_the_value() {
         assert_eq!(format!("{:?}", Token::new("abcd1234")), "Token(<redacted>)");
     }
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- atomic:: tls:: secrets::'`

Expected: compile errors (`cannot find function der_to_pem`, `save_cert`, `board_credential_json`, ...; `unresolved module atomic`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/atomic.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! Replace a file in one step: write a private temporary file beside it, then rename it over the
//! target (paths.py `atomic_write_bytes`). A reader sees the old file or the new one, never half.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?
        .to_string_lossy();
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
```

`companion-rs/crates/bureau-core/src/tls.rs`: apply this diff:

```diff
--- a/companion-rs/crates/bureau-core/src/tls.rs
+++ b/companion-rs/crates/bureau-core/src/tls.rs
@@ -210,8 +210,7 @@
     )
 }
 
-#[cfg(test)]
-fn base64_encode(data: &[u8]) -> String {
+pub fn base64_encode(data: &[u8]) -> String {
     const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
     let mut out = String::new();
     for chunk in data.chunks(3) {
@@ -232,6 +231,36 @@
     out
 }
 
+/// The certificate as a PEM text: LF line ends, 64 columns, as Python's `ssl.DER_cert_to_PEM_cert`.
+pub fn der_to_pem(der: &[u8]) -> String {
+    let b64 = base64_encode(der);
+    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
+    for line in b64.as_bytes().chunks(64) {
+        pem.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
+        pem.push('\n');
+    }
+    pem.push_str("-----END CERTIFICATE-----\n");
+    pem
+}
+
+/// Saves the board's certificate next to config.toml (a public value, not a secret), replacing
+/// any earlier one. Refuses what `load_cert` would refuse, so a bad value never reaches the disk.
+pub fn save_cert(dir: &Path, der: &CertificateDer<'_>) -> Result<(), CertError> {
+    let pem = der_to_pem(der.as_ref());
+    let der = parse_cert_pem(&pem)?;
+    PinnedVerifier::new(der).map_err(|_| CertError::Malformed)?;
+    crate::atomic::write(&dir.join(CERT_FILE), pem.as_bytes()).map_err(|_| CertError::Unreadable)
+}
+
+/// Removes the saved certificate. True if there was one.
+pub fn forget_cert(dir: &Path) -> std::io::Result<bool> {
+    match std::fs::remove_file(dir.join(CERT_FILE)) {
+        Ok(()) => Ok(true),
+        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
+        Err(e) => Err(e),
+    }
+}
+
 #[cfg(test)]
 mod tests {
     use super::*;
```

`companion-rs/crates/bureau-core/src/secrets.rs`: apply this diff:

```diff
--- a/companion-rs/crates/bureau-core/src/secrets.rs
+++ b/companion-rs/crates/bureau-core/src/secrets.rs
@@ -161,6 +161,34 @@
     })
 }
 
+/// One of `SECRETS` by its name (`token`, `stm`, `transit`, `github`, `govee`).
+pub fn by_name(name: &str) -> Option<&'static Secret> {
+    SECRETS.iter().find(|s| s.name == name)
+}
+
+/// The value of a secret other than the board token: its environment variable if set and not
+/// empty, else what the keychain holds, else "" (config.get_secret).
+pub fn secret_value(env_value: Option<String>, stored: Option<String>) -> String {
+    env_value.filter(|v| !v.is_empty()).or(stored).unwrap_or_default()
+}
+
+/// A token is printable ASCII without spaces (what a header can carry, and what `resolve` accepts).
+pub fn valid_token(token: &str) -> bool {
+    !token.is_empty() && token.bytes().all(|b| (33..127).contains(&b))
+}
+
+/// The keychain value of `board-token` as `config.write_board_credential` saves it: JSON v1,
+/// compact separators, keys in this order.
+pub fn board_credential_json(token: &Token, transport: &str, cert_sha256: &str) -> String {
+    serde_json::json!({
+        "v": 1,
+        "token": token.expose(),
+        "transport": transport,
+        "cert_sha256": cert_sha256,
+    })
+    .to_string()
+}
+
 #[cfg(test)]
 mod tests {
     use super::*;
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- atomic:: tls:: secrets::'`

Expected: all tests in the three modules pass (5 in `atomic`, 4 new in `tls`, 1 new in `secrets`, plus the existing ones).

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/atomic.rs companion-rs/crates/bureau-core/src/tls.rs companion-rs/crates/bureau-core/src/secrets.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: atomic writes, certificate save helpers, keychain value for the board

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C2: Pinned connection helpers and fake boards for tests

`pairing` has a certificate the person just checked and no token yet, and firmware updates speak HTTPS rather than WebSocket, so `link.rs` gains `connect_pinned` (WebSocket from a pin alone) and `connect_tls` (the TLS stream for HTTPS), both sharing the one `tls_stream` that trusts the pin and nothing else. `testing.rs` gains the fakes the later tests need: `http_board` (one HTTP request per connection, a closure answers), `dual_board` (answers `GET /ws` as a WebSocket board that welcomes with a given firmware version, anything else as HTTP), `Replay` (a stream that replays bytes) and `HttpRequest` (lower-cased headers).

There is no new test here: the code is exercised by the tests of C3, C4, C6, C8 and C9, and the existing `link` tests must keep passing. The test helpers are `#[cfg(any(test, feature = "testing"))]`.

**Files:**
- Modify: `companion-rs/crates/bureau-core/src/link.rs`
- Modify: `companion-rs/crates/bureau-core/src/testing.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs` (testing module becomes available to unit tests)

- [ ] **Step 1: Apply the changes**

`companion-rs/crates/bureau-core/src/link.rs`:

```diff
--- a/companion-rs/crates/bureau-core/src/link.rs
+++ b/companion-rs/crates/bureau-core/src/link.rs
@@ -9,6 +9,8 @@
 use tokio_tungstenite::WebSocketStream;
 use tokio_tungstenite::tungstenite::client::IntoClientRequest;
 use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
+
+use rustls::pki_types::CertificateDer;
 
 use crate::credentials::Credentials;
 use crate::tls::{client_config, find_rustls_error, is_certificate_error, server_name};
@@ -31,7 +33,7 @@
 }
 
 /// `[fe80::1]` and `fe80::1` are the same host.
-fn bare(host: &str) -> &str {
+pub(crate) fn bare(host: &str) -> &str {
     host.strip_prefix('[')
         .and_then(|h| h.strip_suffix(']'))
         .unwrap_or(host)
@@ -50,24 +52,47 @@
 }
 
 pub async fn connect(host: &str, port: u16, creds: &Credentials) -> Result<BoardSocket, LinkError> {
-    tokio::time::timeout(CONNECT_TIMEOUT, connect_inner(host, port, creds))
+    connect_pinned(host, port, &creds.pin).await
+}
+
+/// The same connection from a pin alone: pairing has a certificate the person has just checked
+/// and no token yet.
+pub async fn connect_pinned(
+    host: &str,
+    port: u16,
+    pin: &CertificateDer<'static>,
+) -> Result<BoardSocket, LinkError> {
+    tokio::time::timeout(CONNECT_TIMEOUT, async {
+        let tls = tls_stream(host, port, pin).await?;
+        websocket(host, port, tls).await
+    })
+    .await
+    .map_err(|_| LinkError::Timeout)?
+}
+
+/// TCP straight to the board and TLS trusting the pin alone, for the HTTPS calls (updates).
+pub async fn connect_tls(
+    host: &str,
+    port: u16,
+    pin: &CertificateDer<'static>,
+) -> Result<TlsStream<TcpStream>, LinkError> {
+    tokio::time::timeout(CONNECT_TIMEOUT, tls_stream(host, port, pin))
         .await
         .map_err(|_| LinkError::Timeout)?
 }
 
-async fn connect_inner(
+async fn tls_stream(
     host: &str,
     port: u16,
-    creds: &Credentials,
-) -> Result<BoardSocket, LinkError> {
+    pin: &CertificateDer<'static>,
+) -> Result<TlsStream<TcpStream>, LinkError> {
     let host = bare(host);
     let tcp = TcpStream::connect((host, port))
         .await
         .map_err(|e| LinkError::Unreachable(e.to_string()))?;
     tcp.set_nodelay(true).ok();
-    let config =
-        client_config(creds.pin.clone()).map_err(|e| LinkError::Unreachable(e.to_string()))?;
-    let tls = TlsConnector::from(config)
+    let config = client_config(pin.clone()).map_err(|e| LinkError::Unreachable(e.to_string()))?;
+    TlsConnector::from(config)
         .connect(server_name(), tcp)
         .await
         .map_err(|e| {
@@ -78,8 +103,15 @@
             } else {
                 LinkError::Unreachable(e.to_string())
             }
-        })?;
-    let request = url(host, port)
+        })
+}
+
+async fn websocket(
+    host: &str,
+    port: u16,
+    tls: TlsStream<TcpStream>,
+) -> Result<BoardSocket, LinkError> {
+    let request = url(bare(host), port)
         .into_client_request()
         .map_err(|e| LinkError::Unreachable(e.to_string()))?;
     // As the Python companion: max_size=65536. The board never sends anything near this.
```

`companion-rs/crates/bureau-core/src/testing.rs`:

```diff
--- a/companion-rs/crates/bureau-core/src/testing.rs
+++ b/companion-rs/crates/bureau-core/src/testing.rs
@@ -59,3 +59,228 @@
         $crate::testing::manifest_dir(env!("CARGO_MANIFEST_DIR"))
     };
 }
+
+// ---- a fake board's TLS side ---------------------------------------------------------------
+
+use std::future::Future;
+use std::sync::Arc;
+
+use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivateSec1KeyDer};
+use tokio::net::{TcpListener, TcpStream};
+use tokio::task::JoinHandle;
+use tokio_rustls::TlsAcceptor;
+
+/// A connection a fake board has accepted and handshaken.
+pub type Conn = tokio_rustls::server::TlsStream<TcpStream>;
+
+fn fixture_path(name: &str, kind: &str) -> std::path::PathBuf {
+    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
+        .join("../../../protocol/fixtures/tls")
+        .join(format!("tls_{name}.{kind}.der"))
+}
+
+/// One of the two throwaway board identities in `protocol/fixtures/tls`: `"test"` or `"other"`.
+pub fn fixture_cert(name: &str) -> CertificateDer<'static> {
+    CertificateDer::from(std::fs::read(fixture_path(name, "crt")).unwrap())
+}
+
+fn fixture_key(name: &str) -> PrivateKeyDer<'static> {
+    PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(
+        std::fs::read(fixture_path(name, "key")).unwrap(),
+    ))
+}
+
+/// A server with the board's TLS settings (TLS 1.2) and that identity.
+pub fn acceptor(identity: &str) -> TlsAcceptor {
+    let config = rustls::ServerConfig::builder_with_provider(crate::tls::provider())
+        .with_protocol_versions(&[&rustls::version::TLS12])
+        .unwrap()
+        .with_no_client_auth()
+        .with_single_cert(vec![fixture_cert(identity)], fixture_key(identity))
+        .unwrap();
+    TlsAcceptor::from(Arc::new(config))
+}
+
+/// A fake board listening on loopback; every connection that completes the handshake goes to
+/// `handler` on its own task. Stops when dropped.
+pub struct TlsServer {
+    pub port: u16,
+    task: JoinHandle<()>,
+}
+
+impl Drop for TlsServer {
+    fn drop(&mut self) {
+        self.task.abort();
+    }
+}
+
+pub async fn tls_server<F, Fut>(identity: &str, handler: F) -> TlsServer
+where
+    F: Fn(Conn) -> Fut + Send + Sync + 'static,
+    Fut: Future<Output = ()> + Send + 'static,
+{
+    let acceptor = acceptor(identity);
+    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
+    let port = listener.local_addr().unwrap().port();
+    let handler = Arc::new(handler);
+    let task = tokio::spawn(async move {
+        while let Ok((tcp, _)) = listener.accept().await {
+            let (acceptor, handler) = (acceptor.clone(), handler.clone());
+            tokio::spawn(async move {
+                if let Ok(conn) = acceptor.accept(tcp).await {
+                    handler(conn).await;
+                }
+            });
+        }
+    });
+    TlsServer { port, task }
+}
+
+/// One request a fake HTTPS board received. Header names are lower-case.
+#[derive(Debug, Clone)]
+pub struct HttpRequest {
+    pub method: String,
+    pub path: String,
+    pub headers: Vec<(String, String)>,
+    pub body: Vec<u8>,
+}
+
+impl HttpRequest {
+    pub fn header(&self, name: &str) -> Option<&str> {
+        self.headers
+            .iter()
+            .find(|(n, _)| n == name)
+            .map(|(_, v)| v.as_str())
+    }
+}
+
+async fn read_http(conn: &mut Conn) -> Option<(HttpRequest, Vec<u8>)> {
+    use tokio::io::AsyncReadExt;
+    let mut buf = Vec::new();
+    let mut piece = [0u8; 8192];
+    let end = loop {
+        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
+            break at;
+        }
+        let n = conn.read(&mut piece).await.ok()?;
+        if n == 0 {
+            return None;
+        }
+        buf.extend_from_slice(&piece[..n]);
+    };
+    let head = String::from_utf8(buf[..end].to_vec()).ok()?;
+    let mut lines = head.lines();
+    let mut first = lines.next()?.split(' ');
+    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
+    let headers: Vec<(String, String)> = lines
+        .filter_map(|l| l.split_once(':'))
+        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
+        .collect();
+    let want: usize = headers
+        .iter()
+        .find(|(n, _)| n == "content-length")
+        .and_then(|(_, v)| v.parse().ok())
+        .unwrap_or(0);
+    let mut body = buf[end + 4..].to_vec();
+    while body.len() < want {
+        let n = conn.read(&mut piece).await.ok()?;
+        if n == 0 {
+            return None;
+        }
+        body.extend_from_slice(&piece[..n]);
+    }
+    let raw = buf[..end + 4].iter().copied().chain(body.iter().copied()).collect();
+    Some((HttpRequest { method, path, headers, body }, raw))
+}
+
+/// A fake HTTPS board: one request per connection, answered by `handler` with (status, body).
+pub async fn http_board<F>(identity: &str, handler: F) -> TlsServer
+where
+    F: Fn(HttpRequest) -> (u16, String) + Send + Sync + 'static,
+{
+    use tokio::io::AsyncWriteExt;
+    let handler = Arc::new(handler);
+    tls_server(identity, move |mut conn| {
+        let handler = handler.clone();
+        async move {
+            let Some((request, _)) = read_http(&mut conn).await else { return };
+            let (status, body) = handler(request);
+            let reply = format!(
+                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
+                body.len()
+            );
+            let _ = conn.write_all(reply.as_bytes()).await;
+            let _ = conn.shutdown().await;
+        }
+    })
+    .await
+}
+
+/// A connection with bytes already read from it put back in front.
+pub struct Replay<S> {
+    pre: Vec<u8>,
+    pos: usize,
+    inner: S,
+}
+
+impl<S: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for Replay<S> {
+    fn poll_read(
+        mut self: std::pin::Pin<&mut Self>,
+        cx: &mut std::task::Context<'_>,
+        buf: &mut tokio::io::ReadBuf<'_>,
+    ) -> std::task::Poll<std::io::Result<()>> {
+        if self.pos < self.pre.len() {
+            let n = (self.pre.len() - self.pos).min(buf.remaining());
+            let (start, end) = (self.pos, self.pos + n);
+            buf.put_slice(&self.pre[start..end]);
+            self.pos = end;
+            return std::task::Poll::Ready(Ok(()));
+        }
+        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
+    }
+}
+
+impl<S: tokio::io::AsyncWrite + Unpin> tokio::io::AsyncWrite for Replay<S> {
+    fn poll_write(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>, data: &[u8]) -> std::task::Poll<std::io::Result<usize>> {
+        std::pin::Pin::new(&mut self.inner).poll_write(cx, data)
+    }
+    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
+        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
+    }
+    fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
+        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
+    }
+}
+
+/// A fake board with both of the real board's doors on one TLS port, as the firmware has them:
+/// `GET /ws` upgrades to the WebSocket (answers `hello` with `welcome` naming the firmware held
+/// in `firmware`), anything else is one HTTP request answered by `http`.
+pub async fn dual_board<F>(identity: &str, http: F, firmware: Arc<std::sync::Mutex<String>>) -> TlsServer
+where
+    F: Fn(HttpRequest) -> (u16, String) + Send + Sync + 'static,
+{
+    use futures_util::{SinkExt, StreamExt};
+    use tokio::io::AsyncWriteExt;
+    use tokio_tungstenite::tungstenite::Message as Ws;
+    let http = Arc::new(http);
+    tls_server(identity, move |mut conn| {
+        let (http, firmware) = (http.clone(), firmware.clone());
+        async move {
+            let Some((request, raw)) = read_http(&mut conn).await else { return };
+            if request.path == "/ws" {
+                let Ok(mut ws) = tokio_tungstenite::accept_async(Replay { pre: raw, pos: 0, inner: conn }).await else { return };
+                let Some(Ok(Ws::Text(_))) = ws.next().await else { return };
+                let fw = firmware.lock().unwrap().clone();
+                let reply = format!(r#"{{"v":1,"type":"welcome","data":{{"firmware":"{fw}"}}}}"#);
+                let _ = ws.send(Ws::text(reply)).await;
+                let _ = ws.close(None).await;
+                return;
+            }
+            let (status, body) = http(request);
+            let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
+            let _ = conn.write_all(reply.as_bytes()).await;
+            let _ = conn.shutdown().await;
+        }
+    })
+    .await
+}
```

In `companion-rs/crates/bureau-core/src/lib.rs` change `#[cfg(feature = "testing")]` above `pub mod testing;` to `#[cfg(any(test, feature = "testing"))]`.

In `companion-rs/crates/bureau-core/Cargo.toml` add `"io-util"` to the tokio features of `[dependencies]` (the fake boards use `AsyncReadExt`/`AsyncWriteExt`).

- [ ] **Step 2: Run the existing tests**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib'`

Expected: PASS (the existing unit tests, unchanged).

- [ ] **Step 3: Lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/link.rs companion-rs/crates/bureau-core/src/testing.rs companion-rs/crates/bureau-core/src/lib.rs companion-rs/crates/bureau-core/Cargo.toml companion-rs/Cargo.lock
git commit -m "bureau-core: pinned connection helpers and fake boards for tests

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C3: The one unverified certificate read, and its guard test

`peek_certificate(host, port, limit)` connects with a verifier that accepts any certificate, reads the one the board presents, and closes without sending anything. It is called at pairing, before a single byte of token or code is sent, so the person can compare the fingerprint. It is the only place in the program that relaxes TLS; `tls.rs` has the pinned verifier that is the other custom verifier. The guard test scans every source file under `crates/*/src` and `examples` and fails if a relaxing word (`.dangerous()`, `impl ServerCertVerifier for`, and similar) appears anywhere but the two allowed places, with a control test that proves the scanner finds what it looks for.

**Files:**
- Create: `companion-rs/crates/bureau-core/src/peek.rs`
- Create: `companion-rs/crates/bureau-core/tests/unverified_tls_only_in_peek.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod peek;` (after `pub mod paths;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/peek.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{fixture_cert, tls_server};
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn returns_the_certificate_the_board_presents() {
        let server = tls_server("test", |mut conn| async move {
            let mut sink = Vec::new();
            let _ = conn.read_to_end(&mut sink).await;
        })
        .await;
        let der = peek_certificate("127.0.0.1", server.port, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(der, fixture_cert("test"));
        let other = tls_server("other", |_conn| async {}).await;
        let der = peek_certificate("127.0.0.1", other.port, Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(der, fixture_cert("other"), "it reports what it is shown, whichever it is");
    }

    #[tokio::test]
    async fn sends_nothing_after_the_handshake() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = Mutex::new(Some(tx));
        let server = tls_server("test", move |mut conn| {
            let tx = tx.lock().unwrap().take();
            async move {
                let mut got = Vec::new();
                let _ = conn.read_to_end(&mut got).await;
                if let Some(tx) = tx {
                    let _ = tx.send(got);
                }
            }
        })
        .await;
        peek_certificate("127.0.0.1", server.port, Duration::from_secs(5))
            .await
            .unwrap();
        let got = tokio::time::timeout(Duration::from_secs(5), rx).await.unwrap().unwrap();
        assert!(got.is_empty(), "the peek wrote {} bytes", got.len());
    }

    #[tokio::test]
    async fn a_closed_port_is_unreachable() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let e = peek_certificate("127.0.0.1", port, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(e, PeekError::Unreachable(_)), "{e:?}");
    }

    #[tokio::test]
    async fn a_board_that_never_answers_times_out() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let _held = tokio::spawn(async move {
            let (_s, _) = l.accept().await.unwrap();
            std::future::pending::<()>().await;
        });
        let e = peek_certificate("127.0.0.1", port, Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(matches!(e, PeekError::Timeout(_)), "{e:?}");
    }

    #[tokio::test]
    async fn something_that_is_not_tls_is_a_failed_handshake() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut s, _) = l.accept().await.unwrap();
            let _ = s.write_all(b"HTTP/1.1 400 plain\r\n\r\n").await;
        });
        let e = peek_certificate("127.0.0.1", port, Duration::from_secs(5))
            .await
            .unwrap_err();
        assert!(matches!(e, PeekError::Handshake(_)), "{e:?}");
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- peek::'`

Expected: compile errors (`unresolved module peek`, `cannot find function peek_certificate`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/peek.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! THE ONE PLACE a board's certificate is read without being trusted (ADR 0003, AGENTS.md).
//!
//! At pairing, before the computer has any pin, it must see the certificate the board presents so
//! the person can compare its fingerprint with the one on the board's screen. This connection
//! accepts any certificate, but only to look at it: nothing is sent over it (no code, no token,
//! no application data at all: the handshake ends and the socket is dropped), and what it returns
//! is not trusted until the person says the fingerprints match. Pairing then connects again
//! through `tls::client_config`, which trusts that certificate alone.
//!
//! `tests/unverified_tls_only_in_peek.rs` fails the build if anything else in the workspace
//! builds a verifier that accepts what it was not told to trust.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::tls::{provider, server_name};

#[derive(Debug, thiserror::Error)]
pub enum PeekError {
    #[error("no TLS answer within {} s", .0.as_secs())]
    Timeout(Duration),
    #[error("couldn't reach the board: {0}")]
    Unreachable(String),
    #[error("the board's TLS handshake failed: {0}")]
    Handshake(String),
    #[error("the board presented no certificate")]
    NoCertificate,
}

/// Remembers the certificate it was shown and says yes to it. It still checks that the board
/// can sign with the key in that certificate (so what is shown is what the board holds), which
/// costs nothing and is what a person comparing fingerprints assumes.
struct Peek {
    seen: Mutex<Option<CertificateDer<'static>>>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl std::fmt::Debug for Peek {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Peek")
    }
}

impl ServerCertVerifier for Peek {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        *self.seen.lock().unwrap() = Some(end_entity.clone().into_owned());
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// The certificate the board at `host:port` presents. Straight to the board, never through a
/// proxy. See the module's text for what this may and may not be used for.
pub async fn peek_certificate(
    host: &str,
    port: u16,
    limit: Duration,
) -> Result<CertificateDer<'static>, PeekError> {
    tokio::time::timeout(limit, peek(host, port))
        .await
        .map_err(|_| PeekError::Timeout(limit))?
}

async fn peek(host: &str, port: u16) -> Result<CertificateDer<'static>, PeekError> {
    let tcp = TcpStream::connect((crate::link::bare(host), port))
        .await
        .map_err(|e| PeekError::Unreachable(e.to_string()))?;
    let provider = provider();
    let verifier = Arc::new(Peek {
        seen: Mutex::new(None),
        algorithms: provider.signature_verification_algorithms,
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| PeekError::Handshake(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    let tls = TlsConnector::from(Arc::new(config))
        .connect(server_name(), tcp)
        .await
        .map_err(|e| PeekError::Handshake(e.to_string()))?;
    drop(tls); // nothing was written, and nothing is
    let seen = verifier.seen.lock().unwrap().take();
    seen.ok_or(PeekError::NoCertificate)
}
```

Create `companion-rs/crates/bureau-core/tests/unverified_tls_only_in_peek.rs`:

```rust
//! ADR 0003 / AGENTS.md: "nothing else may relax a TLS context". The one place a certificate is
//! read without being trusted is `peek.rs` (at pairing, before anything is sent); the one place a
//! custom verifier is built is `tls.rs` (it verifies fully against the pin). This scans every
//! crate's sources for the words that mean "accept more than you were told to trust".

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name != "target" && name != "tests" {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn workspace_sources() -> Vec<PathBuf> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut all = Vec::new();
    for krate in std::fs::read_dir(crates).unwrap() {
        let krate = krate.unwrap().path();
        for part in ["src", "examples"] {
            if krate.join(part).is_dir() {
                sources(&krate.join(part), &mut all);
            }
        }
    }
    all
}

/// Words that relax a TLS context, with the number of uses each allowed file may have.
const RELAXING: &[&str] = &[
    ".dangerous()",
    "impl ServerCertVerifier for",
    "danger_accept_invalid_certs",
    "danger_accept_invalid_hostnames",
    "dangerous_configuration",
    "DangerousClientConfig",
    "NoCertificateVerification",
    "tls_danger",
];

fn allowed(file: &str, word: &str) -> usize {
    match (file, word) {
        ("tls.rs", ".dangerous()" | "impl ServerCertVerifier for") => 1,
        ("peek.rs", ".dangerous()" | "impl ServerCertVerifier for") => 1,
        _ => 0,
    }
}

#[test]
fn only_tls_rs_and_peek_rs_build_a_certificate_verifier() {
    let files = workspace_sources();
    assert!(files.len() > 20, "found {} sources: wrong folder?", files.len());
    let mut problems = Vec::new();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let in_core = path.to_string_lossy().replace('\\', "/").contains("/bureau-core/src/");
        let text = std::fs::read_to_string(&path).unwrap();
        // The test modules at the bottom of tls.rs and peek.rs mention the words in prose; count
        // only what comes before them.
        let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
        for word in RELAXING {
            let found = code.matches(word).count();
            let ok = if in_core { allowed(&name, word) } else { 0 };
            if found != ok {
                problems.push(format!("{}: {found} x {word:?}, allowed {ok}", path.display()));
            }
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn the_scan_would_notice_a_second_verifier() {
    // The control: the same count over text that has one extra use.
    let tls = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tls.rs"),
    )
    .unwrap();
    let code = tls.split("#[cfg(test)]\nmod tests {").next().unwrap();
    assert_eq!(code.matches(".dangerous()").count(), 1);
    let with_extra = format!("{code}\n// x.dangerous().with_custom_certificate_verifier(v)");
    assert_eq!(with_extra.matches(".dangerous()").count(), 2);
}
```

Run the guard now as well: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --test unverified_tls_only_in_peek'`. It must pass: `peek.rs` and `tls.rs` hold exactly the allowed uses.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- peek::'`

Expected: 5 `peek` tests pass, then `cargo test -p bureau-core --test unverified_tls_only_in_peek` passes (the guard and its control).

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/peek.rs companion-rs/crates/bureau-core/tests/unverified_tls_only_in_peek.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: peek_certificate, the only unverified TLS read, with a guard test

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C4: Board HTTPS

The update endpoints are plain HTTP requests to the board, over TLS pinned to its certificate, with the token in `X-Bureau-Token`. `BoardHttp` writes the request itself so the fixed server name works and no proxy and no redirect can be involved: it sets `Host`, `User-Agent`, `Connection: close`, the token and `Content-Length` itself, refuses header text with control characters, caps the reply at 2048 bytes, and when the board answers 4xx and closes while the body is still being sent (the board does this on a refused upload) it recovers that answer instead of reporting a broken pipe.

**Files:**
- Create: `companion-rs/crates/bureau-core/src/boardhttp.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod boardhttp;` (after `pub mod board_info;`, the list is alphabetical-ish). (If `board_info` is not there yet, put it after `atomic`.)

Create `companion-rs/crates/bureau-core/src/boardhttp.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::Token;
    use crate::testing::{Conn, fixture_cert, tls_server};
    use std::sync::{Arc, Mutex};

    fn board(port: u16, identity: &str) -> BoardHttp {
        BoardHttp::new(
            "127.0.0.1",
            port,
            Credentials {
                token: Token::new("s3cret-token"),
                pin: fixture_cert(identity),
            },
        )
    }

    /// The request head (lowercased header names), and the body when it has a Content-Length.
    async fn read_request(conn: &mut Conn) -> (String, Vec<u8>) {
        let mut buf = Vec::new();
        let mut piece = [0u8; 4096];
        let end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at;
            }
            let n = conn.read(&mut piece).await.unwrap();
            assert!(n > 0, "the client closed before finishing its headers");
            buf.extend_from_slice(&piece[..n]);
        };
        let mut head = String::from_utf8(buf[..end].to_vec()).unwrap();
        head.push_str("\r\n"); // so every header line ends the same way
        let mut body = buf[end + 4..].to_vec();
        let want: usize = head
            .lines()
            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
            .unwrap_or(0);
        while body.len() < want {
            let n = conn.read(&mut piece).await.unwrap();
            assert!(n > 0, "the client closed before finishing its body");
            body.extend_from_slice(&piece[..n]);
        }
        (head, body)
    }

    async fn reply(conn: &mut Conn, status_line: &str, extra: &str, body: &str) {
        let text = format!(
            "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{body}",
            body.len()
        );
        conn.write_all(text.as_bytes()).await.unwrap();
        conn.flush().await.unwrap();
    }

    const LIMIT: Duration = Duration::from_secs(5);

    #[tokio::test]
    async fn a_get_carries_the_token_and_reads_the_answer() {
        let seen = Arc::new(Mutex::new(String::new()));
        let log = seen.clone();
        let server = tls_server("test", move |mut conn| {
            let log = log.clone();
            async move {
                let (head, _) = read_request(&mut conn).await;
                *log.lock().unwrap() = head;
                reply(&mut conn, "200 OK", "Content-Type: application/json\r\n", "{\"state\":\"asking\"}\n").await;
            }
        })
        .await;
        let r = board(server.port, "test")
            .get("/update/status", &[("X-Bureau-Grant", "0123456789abcdef")], LIMIT)
            .await
            .unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, b"{\"state\":\"asking\"}\n".as_slice()));
        let head = seen.lock().unwrap().clone();
        assert!(head.starts_with("GET /update/status HTTP/1.1\r\n"), "{head}");
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("\r\nx-bureau-token: s3cret-token\r\n"), "{head}");
        assert!(lower.contains("\r\nx-bureau-grant: 0123456789abcdef\r\n"), "{head}");
        assert!(lower.contains(&format!("\r\nhost: 127.0.0.1:{}\r\n", server.port)), "{head}");
        assert!(lower.contains("\r\nconnection: close\r\n"), "{head}");
        assert!(!lower.contains("content-length"), "a GET has no body: {head}");
    }

    #[tokio::test]
    async fn a_post_sends_the_body_and_reports_progress() {
        let got = Arc::new(Mutex::new((String::new(), Vec::new())));
        let log = got.clone();
        let server = tls_server("test", move |mut conn| {
            let log = log.clone();
            async move {
                let (head, body) = read_request(&mut conn).await;
                *log.lock().unwrap() = (head, body);
                reply(&mut conn, "200 OK", "", "updated; the board is restarting\n").await;
            }
        })
        .await;
        let image: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let mut marks = Vec::new();
        let r = board(server.port, "test")
            .request(
                "POST",
                "/update",
                &[("Content-Type", "application/octet-stream"), ("X-Bureau-Token", "ignored"), ("Host", "evil")],
                &image,
                LIMIT,
                &mut |n| marks.push(n),
            )
            .await
            .unwrap();
        assert_eq!(r.status, 200);
        let (head, body) = got.lock().unwrap().clone();
        assert_eq!(body, image);
        let lower = head.to_ascii_lowercase();
        assert!(lower.contains("\r\ncontent-length: 100000\r\n"), "{head}");
        assert!(lower.contains("content-type: application/octet-stream"), "{head}");
        assert_eq!(lower.matches("x-bureau-token").count(), 1, "{head}");
        assert!(lower.contains("s3cret-token") && !lower.contains("ignored") && !lower.contains("evil"), "{head}");
        assert_eq!(marks.last(), Some(&100_000));
        assert!(marks.windows(2).all(|w| w[0] < w[1]), "{marks:?}");
    }

    #[tokio::test]
    async fn error_statuses_are_answers_not_errors() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            reply(&mut conn, "401 Unauthorized", "", "bad token").await;
        })
        .await;
        let r = board(server.port, "test").get("/update/request", &[], LIMIT).await.unwrap();
        assert_eq!((r.status, r.body.as_slice()), (401, b"bad token".as_slice()));
    }

    #[tokio::test]
    async fn a_redirect_is_returned_not_followed() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            reply(&mut conn, "302 Found", "Location: http://elsewhere.invalid/\r\n", "moved").await;
        })
        .await;
        let r = board(server.port, "test").get("/update", &[], LIMIT).await.unwrap();
        assert_eq!((r.status, r.body.len()), (302, 0));
    }

    #[tokio::test]
    async fn a_chunked_answer_is_decoded() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            conn.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n5;ext=1\r\npedia\r\n0\r\n\r\n")
                .await
                .unwrap();
        })
        .await;
        let r = board(server.port, "test").get("/x", &[], LIMIT).await.unwrap();
        assert_eq!(r.body, b"Wikipedia");
    }

    #[tokio::test]
    async fn a_long_body_is_cut_at_the_limit() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            reply(&mut conn, "200 OK", "", &"x".repeat(10_000)).await;
        })
        .await;
        let r = board(server.port, "test").get("/x", &[], LIMIT).await.unwrap();
        assert_eq!(r.body.len(), BODY_LIMIT);
    }

    #[tokio::test]
    async fn an_answer_that_is_not_http_is_refused() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            conn.write_all(b"SSH-2.0-OpenSSH\r\n\r\n").await.unwrap();
        })
        .await;
        let e = board(server.port, "test").get("/x", &[], LIMIT).await.unwrap_err();
        assert!(matches!(e, HttpError::BadReply(_)), "{e:?}");
    }

    #[tokio::test]
    async fn another_boards_certificate_stops_everything_before_a_byte_is_sent() {
        let bytes_after_handshake = Arc::new(Mutex::new(0usize));
        let count = bytes_after_handshake.clone();
        let server = tls_server("other", move |mut conn| {
            let count = count.clone();
            async move {
                let mut sink = Vec::new();
                let _ = conn.read_to_end(&mut sink).await;
                *count.lock().unwrap() += sink.len();
            }
        })
        .await;
        let e = board(server.port, "test").get("/update/request", &[], LIMIT).await.unwrap_err();
        assert!(matches!(e, HttpError::Link(LinkError::Certificate)), "{e:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*bytes_after_handshake.lock().unwrap(), 0, "the token must not leave");
    }

    #[tokio::test]
    async fn a_board_that_never_answers_times_out() {
        let server = tls_server("test", |mut conn| async move {
            let _ = read_request(&mut conn).await;
            std::future::pending::<()>().await;
        })
        .await;
        let e = board(server.port, "test")
            .get("/x", &[], Duration::from_millis(300))
            .await
            .unwrap_err();
        assert!(matches!(e, HttpError::Timeout(_)), "{e:?}");
    }

    #[tokio::test]
    async fn a_refusal_before_the_whole_image_is_read_is_reported() {
        // The board answers 400 after the headers, then reads on until the sender is done
        // (as a polite server does).
        let server = tls_server("test", |mut conn| async move {
            let mut piece = [0u8; 4096];
            let mut head = Vec::new();
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = conn.read(&mut piece).await.unwrap();
                head.extend_from_slice(&piece[..n]);
            }
            reply(&mut conn, "400 Bad Request", "", "wrong size for a firmware file").await;
            while conn.read(&mut piece).await.is_ok_and(|n| n > 0) {}
        })
        .await;
        let image = vec![0xE9u8; 3_000_000];
        let r = board(server.port, "test")
            .request("POST", "/update", &[], &image, LIMIT, &mut |_| {})
            .await
            .unwrap();
        assert_eq!((r.status, r.body.as_slice()), (400, b"wrong size for a firmware file".as_slice()));
    }

    #[tokio::test]
    async fn a_board_that_hangs_up_on_an_image_never_hangs_the_sender() {
        // An impolite board (the firmware's refusal closes the socket with the image unread):
        // either its answer is recovered or the broken connection is reported, within the limit.
        let server = tls_server("test", |mut conn| async move {
            let mut piece = [0u8; 4096];
            let mut head = Vec::new();
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = conn.read(&mut piece).await.unwrap();
                head.extend_from_slice(&piece[..n]);
            }
            reply(&mut conn, "403 Forbidden", "", "not allowed on the board (ask again)").await;
        })
        .await;
        let image = vec![0xE9u8; 3_000_000];
        let r = board(server.port, "test")
            .request("POST", "/update", &[], &image, LIMIT, &mut |_| {})
            .await;
        match r {
            Ok(reply) => assert_eq!(reply.status, 403),
            Err(e) => assert!(matches!(e, HttpError::Io(_)), "{e:?}"),
        }
    }

    #[tokio::test]
    async fn bad_requests_never_reach_the_network() {
        let b = BoardHttp::new(
            "127.0.0.1",
            1,
            Credentials {
                token: Token::new("t"),
                pin: fixture_cert("test"),
            },
        );
        for (path, header) in [
            ("no-slash", ("A", "b")),
            ("/a b", ("A", "b")),
            ("/a\r\nX: y", ("A", "b")),
            ("/ok", ("A\r\nB", "c")),
            ("/ok", ("A", "b\r\nInjected: 1")),
            ("/ok", ("A:B", "c")),
        ] {
            let e = b.get(path, &[header], LIMIT).await.unwrap_err();
            assert!(matches!(e, HttpError::BadRequest(_)), "{path:?} {header:?}: {e:?}");
        }
        let e = b.request("post", "/ok", &[], &[], LIMIT, &mut |_| {}).await.unwrap_err();
        assert!(matches!(e, HttpError::BadRequest(_)));
    }

    #[test]
    fn the_host_header_brackets_ipv6_and_drops_the_zone_and_the_default_port() {
        let c = |host: &str, port| {
            BoardHttp::new(host, port, Credentials { token: Token::new("t"), pin: fixture_cert("test") }).authority()
        };
        assert_eq!(c("bureau.local", 443), "bureau.local");
        assert_eq!(c("bureau.local", 8443), "bureau.local:8443");
        assert_eq!(c("fe80::1%eth0", 8443), "[fe80::1]:8443");
        assert_eq!(c("[fe80::1]", 443), "[fe80::1]");
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- boardhttp::'`

Expected: compile errors (`unresolved module boardhttp`, `cannot find type BoardHttp`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/boardhttp.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! HTTPS calls to the board (the firmware update): TCP straight to it, TLS trusting the pinned
//! certificate alone (`link::connect_tls`), the token in `X-Bureau-Token`, no redirects followed,
//! no proxy. A small HTTP/1.1 client on purpose: the pinned verifier checks the fixed name
//! `bureau-board.invalid` whatever address was dialled, which a general HTTP client's TLS layer
//! would not do, and the board's server needs nothing more than `Connection: close`.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::credentials::Credentials;
use crate::link::{self, LinkError};

/// What is kept of an answer's body (a message or a few dozen bytes of JSON).
pub const BODY_LIMIT: usize = 2048;
const HEADER_LIMIT: usize = 16 * 1024;
const WRITE_CHUNK: usize = 16 * 1024;
/// After the board answers before it has read the whole image (a refusal), how long the rest of
/// the answer is waited for once the connection breaks.
const EARLY_ANSWER: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum HttpError {
    #[error(transparent)]
    Link(#[from] LinkError),
    #[error("the board didn't finish answering within {} s", .0.as_secs())]
    Timeout(Duration),
    #[error("the connection broke: {0}")]
    Io(String),
    #[error("not sent: {0}")]
    BadRequest(&'static str),
    #[error("the board's answer wasn't usable HTTP: {0}")]
    BadReply(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    /// At most `BODY_LIMIT` bytes; empty for a redirect.
    pub body: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct BoardHttp {
    host: String,
    port: u16,
    creds: Credentials,
}

fn clean(text: &str) -> bool {
    !text.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0))
}

/// Headers the client sets itself; a caller's copy is ignored.
fn is_ours(name: &str) -> bool {
    ["host", "content-length", "connection", "transfer-encoding", "x-bureau-token"]
        .iter()
        .any(|n| name.eq_ignore_ascii_case(n))
}

impl BoardHttp {
    pub fn new(host: &str, port: u16, creds: Credentials) -> Self {
        Self {
            host: host.to_string(),
            port,
            creds,
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    fn authority(&self) -> String {
        let bare = link::bare(&self.host);
        let name = if bare.contains(':') {
            format!("[{}]", bare.split('%').next().unwrap_or(bare))
        } else {
            bare.to_string()
        };
        if self.port == 443 {
            name
        } else {
            format!("{name}:{}", self.port)
        }
    }

    fn head(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body_len: Option<usize>,
    ) -> Result<String, HttpError> {
        if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(HttpError::BadRequest("invalid method"));
        }
        if !path.starts_with('/') || !clean(path) || path.contains(' ') {
            return Err(HttpError::BadRequest("invalid path"));
        }
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: bureau/{}\r\nAccept: */*\r\nConnection: close\r\nX-Bureau-Token: {}\r\n",
            self.authority(),
            env!("CARGO_PKG_VERSION"),
            self.creds.token.expose()
        );
        for (name, value) in headers {
            if name.is_empty() || !clean(name) || name.contains(':') || !clean(value) {
                return Err(HttpError::BadRequest("invalid header"));
            }
            if !is_ours(name) {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
        }
        if let Some(n) = body_len {
            head.push_str(&format!("Content-Length: {n}\r\n"));
        }
        head.push_str("\r\n");
        Ok(head)
    }

    /// One request, one answer, within `limit` in all. `body` goes out in pieces; `progress`
    /// is told how many bytes of it the connection has accepted. HTTP error statuses are
    /// returned, not raised: the caller decides what 401 or 403 means.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        limit: Duration,
        progress: &mut (dyn FnMut(usize) + Send),
    ) -> Result<Reply, HttpError> {
        let head = self.head(method, path, headers, (!body.is_empty() || method == "POST").then_some(body.len()))?;
        tokio::time::timeout(limit, self.exchange(head, body, progress))
            .await
            .map_err(|_| HttpError::Timeout(limit))?
    }

    /// `request` without a body or progress.
    pub async fn get(&self, path: &str, headers: &[(&str, &str)], limit: Duration) -> Result<Reply, HttpError> {
        self.request("GET", path, headers, &[], limit, &mut |_| {}).await
    }

    async fn exchange(
        &self,
        head: String,
        body: &[u8],
        progress: &mut (dyn FnMut(usize) + Send),
    ) -> Result<Reply, HttpError> {
        let mut tls = link::connect_tls(&self.host, self.port, &self.creds.pin).await?;
        let io = |e: std::io::Error| HttpError::Io(e.to_string());
        tls.write_all(head.as_bytes()).await.map_err(io)?;
        let mut sent = 0;
        for chunk in body.chunks(WRITE_CHUNK) {
            if let Err(e) = tls.write_all(chunk).await {
                // The board may have refused the image after reading its headers and hung up:
                // its answer is the more useful thing to report than the broken pipe.
                use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset};
                if matches!(e.kind(), BrokenPipe | ConnectionReset | ConnectionAborted)
                    && let Ok(Ok(reply)) = tokio::time::timeout(EARLY_ANSWER, read_reply(&mut tls)).await
                {
                    return Ok(reply);
                }
                return Err(io(e));
            }
            sent += chunk.len();
            progress(sent);
        }
        tls.flush().await.map_err(io)?;
        read_reply(&mut tls).await
    }
}

/// Bytes read so far from a connection, and the means to read more.
struct Reader<'a, S> {
    stream: &'a mut S,
    buf: Vec<u8>,
}

impl<S: AsyncRead + Unpin> Reader<'_, S> {
    /// Reads more. False at the end of the stream.
    async fn fill(&mut self) -> Result<bool, HttpError> {
        let mut piece = [0u8; 4096];
        let n = self
            .stream
            .read(&mut piece)
            .await
            .map_err(|e| HttpError::Io(e.to_string()))?;
        self.buf.extend_from_slice(&piece[..n]);
        Ok(n > 0)
    }

    /// Up to and excluding the next CRLF, removed from the buffer.
    async fn line(&mut self) -> Result<String, HttpError> {
        loop {
            if let Some(at) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&self.buf[..at]).into_owned();
                self.buf.drain(..at + 2);
                return Ok(line);
            }
            if self.buf.len() > HEADER_LIMIT || !self.fill().await? {
                return Err(HttpError::BadReply("a line was cut short"));
            }
        }
    }
}

async fn read_reply<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Reply, HttpError> {
    let mut r = Reader { stream, buf: Vec::new() };
    let status_line = r.line().await?;
    let mut parts = status_line.split(' ');
    let version = parts.next().unwrap_or("");
    let status: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .filter(|s| (100..=599).contains(s))
        .ok_or(HttpError::BadReply("no status line"))?;
    if !version.starts_with("HTTP/1.") {
        return Err(HttpError::BadReply("not HTTP/1.x"));
    }
    let (mut length, mut chunked) = (None::<usize>, false);
    let mut header_bytes = 0;
    loop {
        let line = r.line().await?;
        if line.is_empty() {
            break;
        }
        header_bytes += line.len();
        if header_bytes > HEADER_LIMIT {
            return Err(HttpError::BadReply("headers too long"));
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                length = Some(value.parse().map_err(|_| HttpError::BadReply("bad Content-Length"))?);
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                chunked = value.to_ascii_lowercase().contains("chunked");
            }
        }
    }
    if (300..400).contains(&status) || status == 204 || status == 304 {
        return Ok(Reply { status, body: Vec::new() });
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let size_line = r.line().await?;
            let size_text = size_line.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size_text, 16)
                .map_err(|_| HttpError::BadReply("bad chunk size"))?;
            if size == 0 {
                break;
            }
            while r.buf.len() < size && r.fill().await? {}
            let take = size.min(r.buf.len());
            body.extend_from_slice(&r.buf[..take]);
            if body.len() >= BODY_LIMIT || take < size {
                break; // enough is kept; the rest is not read
            }
            r.buf.drain(..take);
            let _ = r.line().await?; // the CRLF after the data
        }
    } else {
        let want = length.map_or(BODY_LIMIT, |n| n.min(BODY_LIMIT));
        while r.buf.len() < want && r.fill().await? {}
        body.extend_from_slice(&r.buf[..want.min(r.buf.len())]);
        if length.is_some_and(|n| body.len() < n.min(BODY_LIMIT)) {
            return Err(HttpError::BadReply("the answer was cut short"));
        }
    }
    body.truncate(BODY_LIMIT);
    Ok(Reply { status, body })
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- boardhttp::'`

Expected: 13 `boardhttp` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/boardhttp.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: HTTPS to the board over the pinned certificate

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C5: mDNS

`bureau pair` finds boards by asking the LAN for `_bureau._tcp.local` (one query, parse the answer records: PTR, SRV, TXT, A/AAAA, compression pointers, the `tls=` port in TXT). `discover(timeout)` does it on the real multicast group; `discover_via(target, timeout)` takes a unicast target so a test can play the board.

**Files:**
- Create: `companion-rs/crates/bureau-core/src/mdns.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod mdns;` (after `pub mod lock;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/mdns.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> Vec<u8> {
        let mut out: Vec<u8> = n.split('.').flat_map(|p| [vec![p.len() as u8], p.as_bytes().to_vec()].concat()).collect();
        out.push(0);
        out
    }

    fn record(owner: &[u8], rtype: u16, rdata: &[u8]) -> Vec<u8> {
        let mut r = owner.to_vec();
        r.extend_from_slice(&rtype.to_be_bytes());
        r.extend_from_slice(&0x8001u16.to_be_bytes());
        r.extend_from_slice(&120u32.to_be_bytes());
        r.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        r.extend_from_slice(rdata);
        r
    }

    fn header(flags: u16, qd: u16, an: u16, ar: u16) -> Vec<u8> {
        [0, flags, qd, an, 0, ar].iter().flat_map(|f: &u16| f.to_be_bytes()).collect()
    }

    /// What an ESP-IDF mdns responder sends: PTR, SRV (with a compressed name) and A.
    fn esp_response() -> Vec<u8> {
        let mut p = header(0x8400, 0, 1, 2);
        let service = name("_bureau._tcp.local");
        let inst_ptr = [b"\x06Bureau".to_vec(), (0xC000u16 | 12).to_be_bytes().to_vec()].concat();
        let ptr = record(&service, 12, &inst_ptr);
        let inst_at = 12 + service.len() + 10;
        p.extend(&ptr);
        let srv_rdata = [vec![0, 0, 0, 0, 0, 80], name("bureau.local")].concat();
        p.extend(record(&(0xC000u16 | inst_at as u16).to_be_bytes(), 33, &srv_rdata));
        p.extend(record(&name("bureau.local"), 1, &[192, 168, 1, 42]));
        p
    }

    #[test]
    fn the_query_is_a_unicast_ptr_for_the_service() {
        let q = build_query(7);
        assert_eq!(&q[..12], &[0, 7, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&q[12..], [name("_bureau._tcp.local"), vec![0, 12, 0x80, 0x01]].concat());
    }

    #[test]
    fn a_boards_answer_is_read_through_a_compressed_name() {
        let records = parse_records(&esp_response());
        assert!(records.contains(&Record { name: "_bureau._tcp.local".into(), data: Data::Ptr("Bureau._bureau._tcp.local".into()) }));
        assert!(records.contains(&Record { name: "bureau.local".into(), data: Data::A(Ipv4Addr::new(192, 168, 1, 42)) }));
        assert_eq!(
            boards_from(&records),
            [Found { name: "Bureau".into(), host: "bureau.local".into(), port: 80, address: "192.168.1.42".into(), tls_port: 0 }]
        );
    }

    #[test]
    fn the_tls_txt_entry_gives_the_encrypted_port() {
        let inst = "Bureau._bureau._tcp.local";
        let mut p = header(0x8400, 0, 1, 3);
        p.extend(record(&name("_bureau._tcp.local"), 12, &name(inst)));
        p.extend(record(&name(inst), 33, &[vec![0, 0, 0, 0, 0, 80], name("bureau.local")].concat()));
        p.extend(record(&name(inst), 16, b"\x07tls=443\x05x=yes\x04junk"));
        p.extend(record(&name("bureau.local"), 1, &[192, 168, 1, 42]));
        let boards = boards_from(&parse_records(&p));
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].tls_port, 443);
    }

    #[test]
    fn a_nonsense_tls_port_means_no_tls() {
        for text in ["", "0", "65536", "44x", "-1"] {
            assert_eq!(tls_port(Some(&text.to_string())), 0, "{text:?}");
        }
        assert_eq!(tls_port(Some(&"8443".to_string())), 8443);
        assert_eq!(tls_port(None), 0);
    }

    #[test]
    fn malformed_packets_give_nothing() {
        let query_not_answer = [header(0, 0, 1, 0), b"\x03abc\0".to_vec()].concat();
        let self_pointer = [header(0x8400, 0, 1, 0), vec![0xC0, 0x0C]].concat();
        let label_past_end = [header(0x8400, 0, 1, 0), b"\x3fabc".to_vec()].concat();
        let truncated = [header(0x8400, 0, 5, 0), vec![0, 0, 0, 0]].concat();
        let reserved_label = [header(0x8400, 0, 1, 0), vec![0x80]].concat();
        for packet in [vec![], vec![0; 11], query_not_answer, self_pointer, label_past_end, truncated, reserved_label] {
            assert!(parse_records(&packet).is_empty(), "{packet:?}");
            assert!(boards_from(&parse_records(&packet)).is_empty());
        }
    }

    #[test]
    fn corrupted_answers_never_panic() {
        // A tiny deterministic generator: no extra crate for a fuzz loop.
        let mut seed = 5u64;
        let mut next = move |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % n
        };
        let good = esp_response();
        for _ in 0..3000 {
            let mut b = good.clone();
            for _ in 0..=next(6) {
                let at = next(b.len());
                b[at] = next(256) as u8;
            }
            b.truncate(next(b.len() + 1));
            let _ = boards_from(&parse_records(&b));
        }
    }

    #[test]
    fn names_from_the_network_are_made_printable() {
        let inst = "Evil\x1b[31m._bureau._tcp.local";
        let mut p = header(0x8400, 0, 1, 0);
        p.extend(record(&name("_bureau._tcp.local"), 12, &name(inst)));
        let boards = boards_from(&parse_records(&p));
        assert_eq!(boards[0].name, "Evil[31m");
    }

    #[tokio::test]
    async fn discover_reads_what_a_responder_sends_back() {
        let responder = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = responder.local_addr().unwrap();
        tokio::spawn(async move {
            let mut q = [0u8; 512];
            let (n, from) = responder.recv_from(&mut q).await.unwrap();
            assert_eq!(&q[..n][12..n], &build_query(0)[12..]);
            responder.send_to(&esp_response(), from).await.unwrap();
        });
        let boards = discover_via(target, Duration::from_millis(500)).await;
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].address, "192.168.1.42");
    }

    #[tokio::test]
    async fn discover_with_no_answer_is_empty() {
        let quiet = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let boards = discover_via(quiet.local_addr().unwrap(), Duration::from_millis(200)).await;
        assert!(boards.is_empty());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- mdns::'`

Expected: compile errors (`unresolved module mdns`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/mdns.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! Finding a board on the network: a one-shot mDNS query for `_bureau._tcp` (RFC 6762), as
//! pairing.py does it. No daemon, no extra crate: one UDP query to the multicast group, then
//! read the answers for a moment. Everything in an answer comes from any host on the LAN, so
//! parsing is bounded and never panics, and names are made printable before they are shown.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::time::Instant;

use crate::text::printable;

pub const SERVICE: &str = "_bureau._tcp.local";
pub const MDNS_GROUP: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
const MAX_NAME: usize = 255; // bytes in a DNS name (RFC 1035)
const MAX_RECORDS: usize = 64; // records read from one answer...
const MAX_ALL_RECORDS: usize = 512; // ...and from every answer to one query

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The mDNS instance name, e.g. "Bureau".
    pub name: String,
    /// e.g. "bureau.local".
    pub host: String,
    /// The plain port the record names (80); pairing uses the TLS port.
    pub port: u16,
    /// IPv4 address, empty when unknown.
    pub address: String,
    /// Its HTTPS port from the `tls` TXT entry; 0 when it doesn't say (older firmware).
    pub tls_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    Ptr(String),
    Srv { port: u16, target: String },
    A(Ipv4Addr),
    Txt(BTreeMap<String, String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub name: String, // lower case
    pub data: Data,
}

fn encode_name(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in name.trim_end_matches('.').split('.') {
        out.push(label.len() as u8); // every label here is a short constant
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out
}

/// A PTR query for `_bureau._tcp.local` asking for a unicast answer (the QU bit).
pub fn build_query(txid: u16) -> Vec<u8> {
    let mut q = Vec::new();
    for field in [txid, 0, 1, 0, 0, 0] {
        q.extend_from_slice(&field.to_be_bytes());
    }
    q.extend_from_slice(&encode_name(SERVICE));
    q.extend_from_slice(&12u16.to_be_bytes());
    q.extend_from_slice(&0x8001u16.to_be_bytes());
    q
}

struct Bad;

fn be16(buf: &[u8], at: usize) -> Result<u16, Bad> {
    let b = buf.get(at..at + 2).ok_or(Bad)?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

/// A possibly compressed name starting at `pos`: (name, position after it).
fn read_name(buf: &[u8], mut pos: usize) -> Result<(String, usize), Bad> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    let (mut jumps, mut size) = (0, 0);
    loop {
        let n = *buf.get(pos).ok_or(Bad)? as usize;
        if n & 0xC0 == 0xC0 {
            let low = *buf.get(pos + 1).ok_or(Bad)? as usize;
            end.get_or_insert(pos + 2);
            pos = ((n & 0x3F) << 8) | low;
            jumps += 1;
            if jumps > 20 {
                return Err(Bad); // a pointer loop
            }
            continue;
        }
        if n & 0xC0 != 0 {
            return Err(Bad); // a reserved label type
        }
        pos += 1;
        if n == 0 {
            break;
        }
        size += n + 1;
        if size > MAX_NAME {
            return Err(Bad); // pointers could otherwise build a name of kilobytes for each record
        }
        let label = buf.get(pos..pos + n).ok_or(Bad)?;
        labels.push(String::from_utf8_lossy(label).into_owned());
        pos += n;
    }
    Ok((labels.join("."), end.unwrap_or(pos)))
}

/// A TXT record's `key=value` strings (printable, short). Anything odd is skipped.
fn txt(rdata: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < rdata.len() && out.len() < 16 {
        let n = rdata[i] as usize;
        let item: String = rdata[(i + 1).min(rdata.len())..(i + 1 + n).min(rdata.len())]
            .iter()
            .map(|&b| if b < 128 { b as char } else { '\u{FFFD}' })
            .collect();
        i += 1 + n;
        if let Some((k, v)) = item.split_once('=') {
            out.insert(printable(k, 16).to_lowercase(), printable(v, 32));
        }
    }
    out
}

/// Every PTR, SRV, A and TXT record of an mDNS response; anything malformed gives nothing.
pub fn parse_records(packet: &[u8]) -> Vec<Record> {
    parse(packet).unwrap_or_default()
}

fn parse(packet: &[u8]) -> Result<Vec<Record>, Bad> {
    if packet.len() < 12 {
        return Err(Bad);
    }
    if be16(packet, 2)? & 0x8000 == 0 {
        return Err(Bad); // a query, not a response
    }
    let (qd, an, ns, ar) = (be16(packet, 4)?, be16(packet, 6)?, be16(packet, 8)?, be16(packet, 10)?);
    let mut pos = 12;
    for _ in 0..qd {
        pos = read_name(packet, pos)?.1 + 4;
    }
    let mut out = Vec::new();
    let count = (usize::from(an) + usize::from(ns) + usize::from(ar)).min(MAX_RECORDS);
    for _ in 0..count {
        let (name, after) = read_name(packet, pos)?;
        if after + 10 > packet.len() {
            break;
        }
        let rtype = be16(packet, after)?;
        let rdlen = usize::from(be16(packet, after + 8)?);
        let rdata_at = after + 10;
        pos = rdata_at + rdlen;
        if pos > packet.len() {
            break;
        }
        let name = name.to_lowercase();
        let data = match rtype {
            12 => Some(Data::Ptr(read_name(packet, rdata_at)?.0)),
            33 if rdlen >= 7 => Some(Data::Srv {
                port: be16(packet, rdata_at + 4)?,
                target: read_name(packet, rdata_at + 6)?.0,
            }),
            1 if rdlen == 4 => {
                let b = &packet[rdata_at..pos];
                Some(Data::A(Ipv4Addr::new(b[0], b[1], b[2], b[3])))
            }
            16 => Some(Data::Txt(txt(&packet[rdata_at..pos]))),
            _ => None,
        };
        if let Some(data) = data {
            out.push(Record { name, data });
        }
    }
    Ok(out)
}

fn tls_port(text: Option<&String>) -> u16 {
    text.filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|t| t.parse::<u32>().ok())
        .filter(|n| (1..65536).contains(n))
        .map_or(0, |n| n as u16)
}

pub fn boards_from(records: &[Record]) -> Vec<Found> {
    let service = SERVICE.to_lowercase();
    let mut found: Vec<Found> = Vec::new();
    for ptr in records {
        let Data::Ptr(instance) = &ptr.data else { continue };
        if ptr.name != service {
            continue;
        }
        let key = instance.to_lowercase();
        let (port, target) = records
            .iter()
            .rev() // a later record for a name replaces an earlier one, as a dict does
            .find_map(|r| match &r.data {
                Data::Srv { port, target } if r.name == key => Some((*port, target.clone())),
                _ => None,
            })
            .unwrap_or((80, String::new()));
        let host = match target.trim_end_matches('.') {
            "" => format!("{}.local", instance.split('.').next().unwrap_or("").to_lowercase()),
            t => t.to_string(),
        };
        let name = key
            .ends_with(&format!(".{service}"))
            .then(|| instance[..instance.len() - service.len() - 1].to_string())
            .unwrap_or_else(|| instance.clone());
        let address = records
            .iter()
            .rev()
            .find_map(|r| match &r.data {
                Data::A(ip) if r.name == host.to_lowercase() => Some(ip.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        let tls = records.iter().rev().find_map(|r| match &r.data {
            Data::Txt(t) if r.name == key => Some(tls_port(t.get("tls"))),
            _ => None,
        });
        let board = Found {
            name: printable(&name, 63),
            host: printable(&host, 255),
            port,
            address: printable(&address, 15),
            tls_port: tls.unwrap_or(0),
        };
        match found.iter_mut().find(|f| f.host == board.host) {
            Some(existing) => *existing = board, // one board per host; the later answer wins
            None => found.push(board),
        }
    }
    found
}

/// Boards answering on this network (empty when none, or when mDNS is blocked).
pub async fn discover(timeout: Duration) -> Vec<Found> {
    discover_via(MDNS_GROUP, timeout).await
}

/// `discover` with the query sent to `target` (the multicast group; a test's own responder).
pub async fn discover_via(target: SocketAddr, timeout: Duration) -> Vec<Found> {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0").await else {
        return Vec::new(); // not port 5353: responders then answer us directly
    };
    let _ = socket.set_multicast_ttl_v4(255);
    let txid = 1 + (std::process::id() as u16 % 0xFFFE);
    if socket.send_to(&build_query(txid), target).await.is_err() {
        return Vec::new();
    }
    let deadline = Instant::now() + timeout;
    let mut records = Vec::new();
    let mut packet = vec![0u8; 9000];
    while let Ok(Ok((n, _))) = tokio::time::timeout_at(deadline, socket.recv_from(&mut packet)).await {
        records.extend(parse_records(&packet[..n]));
        if records.len() >= MAX_ALL_RECORDS {
            break; // someone on the LAN flooding answers
        }
    }
    boards_from(&records)
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- mdns::'`

Expected: 9 `mdns` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/mdns.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: find boards with mDNS

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C6: Pairing (core)

`request_token` opens the pinned WebSocket (`connect_pinned`), sends `pair` with the code, and returns the 64-hex token from `paired`, or a `PairError` that explains the board's refusals (`bad_code`, `pair_closed`, `pair_locked`, `bad_version`, `hello_required`) in words. `save_pairing` is the careful part: under `pairing.lock` it seals a legacy bare token to its old pin, sets an unreadable certificate aside as a backup, saves the new certificate **before** the record, writes the keychain record, and puts the previous certificate back if the keychain fails. (A test note: `Keyring::set` copies an existing entry to its compound name first, so one `set` is two writes.)

**Files:**
- Create: `companion-rs/crates/bureau-core/src/pairing.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod pairing;` (after `pub mod mdns;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/pairing.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::resolve;
    use crate::keyring::MemoryStore;
    use crate::testing::{Conn, fixture_cert, tls_server};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    const GOOD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const LIMIT: Duration = Duration::from_secs(5);

    #[test]
    fn the_pair_message_is_exactly_what_the_python_companion_sends() {
        assert_eq!(
            pair_message("012345", "laptop", "0.1.0", "macos").encode(),
            r#"{"v":1,"type":"pair","data":{"code":"012345","companion":{"name":"laptop","version":"0.1.0","os":"macos"}}}"#
        );
    }

    #[test]
    fn a_code_is_six_digits() {
        assert!(is_code("012345"));
        for bad in ["12345", "1234567", "12345a", "12 456", "", "١٢٣٤٥٦"] {
            assert!(!is_code(bad), "{bad:?}");
        }
    }

    // ---- the exchange against a fake board ----------------------------------------------

    /// A board that reads the first frame, records it, and answers with `answer` (None: hangs up).
    async fn fake_board(
        identity: &str,
        answer: Option<&'static str>,
    ) -> (crate::testing::TlsServer, Arc<Mutex<Vec<String>>>) {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let log = frames.clone();
        let server = tls_server(identity, move |conn: Conn| {
            let log = log.clone();
            async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else { return };
                if let Some(Ok(Ws::Text(t))) = ws.next().await {
                    log.lock().unwrap().push(t.to_string());
                    if let Some(a) = answer {
                        let _ = ws.send(Ws::text(a)).await;
                    }
                }
                let _ = ws.close(None).await;
            }
        })
        .await;
        (server, frames)
    }

    async fn pair(server: &crate::testing::TlsServer, pin: &str, code: &str) -> Result<Token, PairError> {
        request_token("127.0.0.1", server.port, &fixture_cert(pin), code, "laptop", "0.3.0", "windows", LIMIT).await
    }

    #[tokio::test]
    async fn the_code_goes_out_and_the_token_comes_back() {
        let reply = format!(r#"{{"v":1,"type":"paired","data":{{"token":"{GOOD}","board":{{"name":"bureau"}}}}}}"#);
        let reply: &'static str = Box::leak(reply.into_boxed_str());
        let (server, frames) = fake_board("test", Some(reply)).await;
        let token = pair(&server, "test", "482913").await.unwrap();
        assert_eq!(token.expose(), GOOD);
        assert_eq!(format!("{token:?}"), "Token(<redacted>)");
        let sent = frames.lock().unwrap().clone();
        assert_eq!(
            sent,
            [r#"{"v":1,"type":"pair","data":{"code":"482913","companion":{"name":"laptop","version":"0.3.0","os":"windows"}}}"#]
        );
    }

    #[tokio::test]
    async fn the_boards_refusals_are_explained() {
        for code in ["bad_code", "pair_closed", "pair_locked", "bad_version", "hello_required"] {
            let reply: &'static str = Box::leak(format!(r#"{{"v":1,"type":"error","data":{{"code":"{code}"}}}}"#).into_boxed_str());
            let (server, _) = fake_board("test", Some(reply)).await;
            let e = pair(&server, "test", "482913").await.unwrap_err();
            let PairError::Refused { code: got, message } = &e else { panic!("{e:?}") };
            assert_eq!(got, code);
            assert!(message.len() > 20, "{message}");
        }
        let (server, _) = fake_board("test", Some(r#"{"v":1,"type":"error","data":{"code":"pair_storage"}}"#)).await;
        let e = pair(&server, "test", "482913").await.unwrap_err();
        assert!(matches!(&e, PairError::Refused { code, .. } if code == "board_error"), "{e:?}");
    }

    #[tokio::test]
    async fn a_board_that_hangs_up_after_a_wrong_guess_says_wait() {
        let (server, _) = fake_board("test", None).await;
        let e = pair(&server, "test", "000000").await.unwrap_err();
        assert!(matches!(&e, PairError::Refused { code, .. } if code == "busy"), "{e:?}");
        assert!(e.to_string().contains("wait"), "{e}");
    }

    #[tokio::test]
    async fn an_answer_that_is_not_a_pairing_is_not_believed() {
        let short = r#"{"v":1,"type":"paired","data":{"token":"abc"}}"#;
        let upper = r#"{"v":1,"type":"paired","data":{"token":"0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF"}}"#;
        let wrong_type = r#"{"v":1,"type":"welcome","data":{}}"#;
        for answer in [short, upper, wrong_type, "not json"] {
            let (server, _) = fake_board("test", Some(answer)).await;
            let e = pair(&server, "test", "482913").await.unwrap_err();
            assert!(matches!(e, PairError::BadReply(_)), "{answer}: {e:?}");
        }
    }

    #[tokio::test]
    async fn a_code_that_is_not_six_digits_never_leaves_this_computer() {
        let (server, frames) = fake_board("test", None).await;
        let e = pair(&server, "test", "12345").await.unwrap_err();
        assert!(matches!(e, PairError::Refused { .. }), "{e:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(frames.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn another_certificate_than_the_one_checked_gets_no_code() {
        // The person checked the fingerprint of "test"; something else answers as "other".
        let (server, frames) = fake_board("other", Some(r#"{"v":1,"type":"error","data":{"code":"bad_code"}}"#)).await;
        let e = pair(&server, "test", "482913").await.unwrap_err();
        assert!(matches!(e, PairError::Changed), "{e:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(frames.lock().unwrap().is_empty(), "the code must not be sent to a board that wasn't checked");
    }

    // ---- saving --------------------------------------------------------------------------

    /// A keychain that can be told to fail, and that notes whether the certificate was already
    /// on disk each time something was written.
    struct Probe {
        inner: MemoryStore,
        writes: AtomicUsize,
        fail_from: usize,
        cert_path: PathBuf,
        cert_was_saved: Mutex<Vec<bool>>,
    }

    impl Probe {
        fn new(dir: &Path, fail_from: usize) -> Self {
            Self {
                inner: MemoryStore::default(),
                writes: AtomicUsize::new(0),
                fail_from,
                cert_path: dir.join(CERT_FILE),
                cert_was_saved: Mutex::new(Vec::new()),
            }
        }
    }

    impl CredentialStore for Arc<Probe> {
        fn read(&self, target: &str) -> std::io::Result<Option<crate::keyring::StoredCred>> {
            self.inner.read(target)
        }
        fn write(&self, target: &str, user: &str, value: &str) -> std::io::Result<()> {
            let n = self.writes.fetch_add(1, Ordering::SeqCst);
            self.cert_was_saved.lock().unwrap().push(self.cert_path.exists());
            if n >= self.fail_from {
                return Err(std::io::Error::other("the keychain is locked"));
            }
            self.inner.write(target, user, value)
        }
        fn delete(&self, target: &str) -> std::io::Result<()> {
            self.inner.delete(target)
        }
    }

    fn ring(probe: &Arc<Probe>) -> Keyring<Arc<Probe>> {
        Keyring::new(probe.clone(), "bureau")
    }

    fn stored(probe: &Arc<Probe>) -> Option<String> {
        ring(probe).get("board-token").unwrap()
    }

    #[test]
    fn a_pairing_saves_the_certificate_then_a_record_bound_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        let (pin, token) = (fixture_cert("test"), Token::new(GOOD));
        save_pairing(dir.path(), &token, &pin, &ring(&probe)).unwrap();
        let raw = stored(&probe).unwrap();
        assert_eq!(
            raw,
            format!(r#"{{"v":1,"token":"{GOOD}","transport":"tls","cert_sha256":"{}"}}"#, sha256_hex(&pin))
        );
        let saved = load_cert(dir.path()).unwrap().unwrap().1;
        assert_eq!(saved, pin);
        // The next `bureau run` accepts exactly this pair.
        let creds = resolve(Some(&raw), Some(saved), None).unwrap();
        assert_eq!(creds.token.expose(), GOOD);
        assert_eq!(*probe.cert_was_saved.lock().unwrap(), [true], "the pin must exist before the token is written");
    }

    #[test]
    fn pairing_again_replaces_both() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        save_pairing(dir.path(), &Token::new(GOOD), &fixture_cert("test"), &ring(&probe)).unwrap();
        let second = "f".repeat(64);
        save_pairing(dir.path(), &Token::new(second.clone()), &fixture_cert("other"), &ring(&probe)).unwrap();
        let raw = stored(&probe).unwrap();
        assert!(raw.contains(&second) && raw.contains(&sha256_hex(&fixture_cert("other"))), "{raw}");
        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, fixture_cert("other"));
    }

    #[test]
    fn a_keychain_that_refuses_puts_the_previous_certificate_back() {
        let dir = tempfile::tempdir().unwrap();
        let ok = Arc::new(Probe::new(dir.path(), usize::MAX));
        save_pairing(dir.path(), &Token::new(GOOD), &fixture_cert("test"), &ring(&ok)).unwrap();
        let locked = Arc::new(Probe::new(dir.path(), 0));
        let e = save_pairing(dir.path(), &Token::new("f".repeat(64)), &fixture_cert("other"), &ring(&locked)).unwrap_err();
        assert!(matches!(e, SaveError::Keychain(_)), "{e:?}");
        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, fixture_cert("test"));
        assert!(!e.to_string().contains(&"f".repeat(64)));
    }

    #[test]
    fn a_first_pairing_that_fails_leaves_no_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let locked = Arc::new(Probe::new(dir.path(), 0));
        let e = save_pairing(dir.path(), &Token::new(GOOD), &fixture_cert("test"), &ring(&locked)).unwrap_err();
        assert!(matches!(e, SaveError::Keychain(_)), "{e:?}");
        assert!(!dir.path().join(CERT_FILE).exists());
    }

    #[test]
    fn an_old_bare_token_is_sealed_to_its_pin_before_the_pin_changes() {
        let dir = tempfile::tempdir().unwrap();
        let old = fixture_cert("test");
        tls::save_cert(dir.path(), &old).unwrap();
        // Keyring::set first copies an existing entry to its compound name, so one `set` is
        // two writes: the seal is writes 0 and 1, the new record starts at write 2 and fails.
        let probe = Arc::new(Probe::new(dir.path(), 2));
        probe.inner.write("bureau", "board-token", "old-bare-token").unwrap();
        let e = save_pairing(dir.path(), &Token::new(GOOD), &fixture_cert("other"), &ring(&probe)).unwrap_err();
        assert!(matches!(e, SaveError::Keychain(_)), "{e:?}");
        let raw = stored(&probe).unwrap();
        assert_eq!(
            raw,
            format!(r#"{{"v":1,"token":"old-bare-token","transport":"tls","cert_sha256":"{}"}}"#, sha256_hex(&old)),
            "the old token is now bound to the old pin"
        );
        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, old);
    }

    #[test]
    fn an_unreadable_saved_certificate_is_set_aside_then_removed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CERT_FILE), "garbage").unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        save_pairing(dir.path(), &Token::new(GOOD), &fixture_cert("test"), &ring(&probe)).unwrap();
        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, fixture_cert("test"));
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".backup"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn an_unreadable_saved_certificate_comes_back_if_pairing_fails() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CERT_FILE), "garbage").unwrap();
        let locked = Arc::new(Probe::new(dir.path(), 0));
        let e = save_pairing(dir.path(), &Token::new(GOOD), &fixture_cert("test"), &ring(&locked)).unwrap_err();
        assert!(matches!(e, SaveError::Keychain(_)), "{e:?}");
        assert_eq!(std::fs::read(dir.path().join(CERT_FILE)).unwrap(), b"garbage");
    }

    #[test]
    fn two_pairings_at_once_do_not_interleave() {
        let dir = tempfile::tempdir().unwrap();
        let _held = InstanceLock::acquire(&dir.path().join(LOCK_NAME)).unwrap().unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        let e = save_pairing(dir.path(), &Token::new(GOOD), &fixture_cert("test"), &ring(&probe)).unwrap_err();
        assert!(matches!(e, SaveError::Busy), "{e:?}");
        assert!(!dir.path().join(CERT_FILE).exists());
        assert_eq!(probe.writes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_token_with_odd_characters_is_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        let e = save_pairing(dir.path(), &Token::new("has space"), &fixture_cert("test"), &ring(&probe)).unwrap_err();
        assert!(matches!(e, SaveError::Prepare(_)), "{e:?}");
        assert!(!dir.path().join(CERT_FILE).exists());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- pairing::'`

Expected: compile errors (`unresolved module pairing`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/pairing.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! `bureau pair`, the parts that touch the board and the disk (pairing.py): the `pair` exchange
//! over the pinned connection, and saving what it returns.
//!
//! Trust on first use, exactly as the Python companion does it: the person compares the
//! fingerprint of the certificate the board presented (`peek`) with the one on the board's
//! screen; only then is that certificate the pin, and only over a connection that trusts it
//! alone is the code sent. The certificate is saved before the token, and the token's record
//! binds to it (`cert_sha256`), so a half-finished pairing never leaves a token that could go
//! to a board that was not checked.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::CertificateDer;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::keyring::{CredentialStore, Keyring};
use crate::link::{self, LinkError};
use crate::lock::InstanceLock;
use crate::protocol::Message;
use crate::secrets::{
    BoardCredential, SECRETS, Token, Transport, board_credential_json, parse_board_credential,
    valid_token,
};
use crate::tls::{self, CERT_FILE, load_cert, sha256_hex};

pub const PAIR_TIMEOUT: Duration = Duration::from_secs(10);
pub const LOCK_NAME: &str = "pairing.lock";

/// What the board's `error` codes mean to a person (pairing.py ERRORS).
fn explain(code: &str) -> Option<&'static str> {
    Some(match code {
        "bad_code" => "that code is wrong. Check the code on the board's screen and run `bureau pair` again.",
        "pair_closed" => "the board isn't showing a pairing code (or it expired). On the board open Settings > Computer > Pair a computer, then run `bureau pair` again.",
        "pair_locked" => "too many wrong codes: the board stopped pairing for a minute. Wait, open Pair a computer again for a new code, and retry.",
        "bad_version" => "the board speaks another protocol version; update the board or the companion.",
        "hello_required" => "the board's firmware is too old to pair; set a token with `bureau set-token` instead.",
        _ => return None,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum PairError {
    /// The board said no (`code` is its error code), or the code never left this computer.
    #[error("{message}")]
    Refused { code: String, message: String },
    /// The board's certificate isn't the one the person checked a moment ago.
    #[error("the board's certificate changed during pairing")]
    Changed,
    #[error("{0}")]
    Unreachable(String),
    #[error("{0}")]
    BadReply(&'static str),
}

pub fn is_code(code: &str) -> bool {
    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
}

pub fn pair_message(code: &str, name: &str, version: &str, os: &str) -> Message {
    let data = serde_json::json!({
        "code": code,
        "companion": {"name": name, "version": version, "os": os},
    });
    Message::new("pair", data.as_object().cloned().unwrap_or_default())
}

fn refused(code: &str, message: &str) -> PairError {
    PairError::Refused { code: code.into(), message: message.into() }
}

fn map_link(e: LinkError) -> PairError {
    match e {
        LinkError::Certificate => PairError::Changed,
        other => PairError::Unreachable(other.to_string()),
    }
}

/// Sends `pair` over a connection that trusts `pin` alone and returns the token from `paired`.
pub async fn request_token(
    host: &str,
    port: u16,
    pin: &CertificateDer<'static>,
    code: &str,
    name: &str,
    version: &str,
    os: &str,
    limit: Duration,
) -> Result<Token, PairError> {
    if !is_code(code) {
        return Err(refused("bad_code", "the code is six digits"));
    }
    let mut ws = link::connect_pinned(host, port, pin).await.map_err(map_link)?;
    let frame = pair_message(code, name, version, os).encode();
    ws.send(Ws::text(frame))
        .await
        .map_err(|e| PairError::Unreachable(e.to_string()))?;
    let text = tokio::time::timeout(limit, async {
        loop {
            match ws.next().await {
                Some(Ok(Ws::Ping(_) | Ws::Pong(_))) => {}
                Some(Ok(Ws::Text(t))) => return Ok(t.to_string()),
                Some(Ok(Ws::Binary(_))) => return Err(PairError::BadReply("unexpected answer from the board")),
                // The board hangs up without a word right after a wrong guess (rate limit).
                _ => return Err(refused("busy", "the board hung up: wait a second and try again")),
            }
        }
    })
    .await
    .map_err(|_| PairError::Unreachable("the board didn't answer".into()))??;
    let reply = Message::decode(&text).map_err(|_| PairError::BadReply("unexpected answer from the board"))?;
    if reply.kind == "error" {
        let code = reply.data.get("code").and_then(|c| c.as_str()).unwrap_or("");
        return Err(match explain(code) {
            Some(text) => refused(code, text),
            None => refused("board_error", "the board refused the pairing request"),
        });
    }
    let token = reply.data.get("token").and_then(|t| t.as_str()).unwrap_or("");
    let is_hex64 = token.len() == 64 && token.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if reply.kind != "paired" || !is_hex64 {
        return Err(PairError::BadReply("unexpected answer from the board"));
    }
    Ok(Token::new(token))
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("another process is saving board credentials; run `bureau pair` again")]
    Busy,
    #[error("paired, but the board credentials couldn't be prepared ({0}). Check the config folder and keychain, then run `bureau pair` again.")]
    Prepare(String),
    #[error("paired, but the token couldn't be saved to the OS keychain ({0}). Fix the keychain and run `bureau pair` again.")]
    Keychain(String),
}

fn store_record<S: CredentialStore>(
    keyring: &Keyring<S>,
    token: &Token,
    transport: &str,
    digest: &str,
) -> std::io::Result<()> {
    keyring.set(SECRETS[0].keyring_user, &board_credential_json(token, transport, digest))
}

/// A token saved before the board had TLS is sealed to the pin it was used with, before that pin
/// is replaced: whatever happens next, the old token cannot meet a certificate it was not
/// saved with (and an unusable pin leaves it unusable).
fn seal_legacy<S: CredentialStore>(
    keyring: &Keyring<S>,
    previous: Option<&CertificateDer<'static>>,
    invalid_pin: bool,
) -> Result<(), SaveError> {
    let prepare = |e: std::io::Error| SaveError::Prepare(e.to_string());
    let Some(raw) = keyring.get(SECRETS[0].keyring_user).map_err(prepare)? else {
        return Ok(());
    };
    let Ok(old @ BoardCredential { transport: Transport::Legacy, .. }) = parse_board_credential(&raw) else {
        return Ok(()); // not a bare token (or malformed, which already fails closed)
    };
    if old.token.is_empty() || !valid_token(old.token.expose()) {
        return Ok(()); // an invalid token already fails closed
    }
    let (transport, digest) = match (invalid_pin, previous) {
        (true, _) => ("tls", "0".repeat(64)),
        (false, Some(pin)) => ("tls", sha256_hex(pin)),
        (false, None) => ("plaintext", String::new()),
    };
    store_record(keyring, &old.token, transport, &digest).map_err(prepare)
}

/// Saves the pairing: the certificate next to config.toml first, then the keychain record
/// (JSON v1, `transport: tls`, bound to the certificate). If the keychain refuses, the
/// previous certificate is put back.
pub fn save_pairing<S: CredentialStore>(
    dir: &Path,
    token: &Token,
    pin: &CertificateDer<'static>,
    keyring: &Keyring<S>,
) -> Result<(), SaveError> {
    if !valid_token(token.expose()) {
        return Err(SaveError::Prepare("the token has invalid characters".into()));
    }
    let prepare = |e: String| SaveError::Prepare(e);
    let _lock = match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(lock)) => lock,
        Ok(None) => return Err(SaveError::Busy),
        Err(e) => return Err(prepare(e.to_string())),
    };
    let path = dir.join(CERT_FILE);
    let (previous, invalid_pin) = match load_cert(dir) {
        Ok(found) => (found.map(|(_, der)| der), false),
        Err(_) if std::fs::symlink_metadata(&path).is_ok() => (None, true),
        Err(e) => return Err(prepare(e.to_string())),
    };
    seal_legacy(keyring, previous.as_ref(), invalid_pin)?;
    // A saved certificate that cannot be read is set aside, not overwritten, until this works.
    let backup: Option<PathBuf> = if invalid_pin {
        let b = dir.join(format!(".{CERT_FILE}.{}.backup", std::process::id()));
        std::fs::rename(&path, &b).map_err(|e| prepare(e.to_string()))?;
        Some(b)
    } else {
        None
    };
    let put_back = || match (&backup, &previous) {
        (Some(b), _) => {
            if std::fs::rename(b, &path).is_err() {
                tracing::warn!("the previous certificate couldn't be restored");
            }
        }
        (None, Some(old)) => {
            if tls::save_cert(dir, old).is_err() {
                tracing::warn!("the previous certificate couldn't be restored");
            }
        }
        (None, None) => {
            let _ = tls::forget_cert(dir);
        }
    };
    if let Err(e) = tls::save_cert(dir, pin) {
        put_back();
        return Err(prepare(e.to_string()));
    }
    if let Err(e) = store_record(keyring, token, "tls", &sha256_hex(pin)) {
        put_back();
        return Err(SaveError::Keychain(e.to_string()));
    }
    if let Some(b) = backup
        && std::fs::remove_file(b).is_err()
    {
        tracing::warn!("the previous unusable certificate remains in a backup file");
    }
    Ok(())
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- pairing::'`

Expected: 17 `pairing` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/pairing.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: pairing request and careful save

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C7: bureau pair

The command flow: find the board (mDNS, or `--host`), `peek_certificate`, validate it with `client_config`, **show the fingerprint**, ask `Does the board's screen show the same fingerprint? [y/N]`, ask for the code (six digits, checked before sending), `request_token`, `save_pairing`, then print the notes (what to put in `config.toml`). Exit codes 0 / 1 / 2. A "no" at the fingerprint saves nothing and sends nothing. `Console` is the small trait that lets tests play the person.

**Files:**
- Create: `companion-rs/crates/bureau-cli/src/console.rs`
- Create: `companion-rs/crates/bureau-cli/src/pair.rs`

`console.rs` has no test module of its own (its `Script` is test support, used by the tests of C7, C9 and C15), so it is created whole in step 3.

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-cli/src/main.rs` add the line `mod console;` after `mod assemble;` (order does not matter, rustfmt does not reorder `mod` lines). In `companion-rs/crates/bureau-cli/src/main.rs` add the line `mod pair;` after `mod doctor;` (order does not matter, rustfmt does not reorder `mod` lines).

In `companion-rs/crates/bureau-cli/Cargo.toml` add under `[dev-dependencies]`: `bureau-core = { path = "../bureau-core", features = ["testing"] }`.

Create `companion-rs/crates/bureau-cli/src/pair.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::credentials::resolve;
    use bureau_core::keyring::MemoryStore;
    use bureau_core::testing::{Conn, TlsServer, fixture_cert, tls_server};
    use futures_util::{SinkExt, StreamExt};
    use std::sync::{Arc, Mutex};
    use tokio_tungstenite::tungstenite::Message as Ws;

    const GOOD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// A board that pairs with code 482913 and records the frames it was sent.
    async fn board(identity: &str) -> (TlsServer, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let server = tls_server(identity, move |conn: Conn| {
            let log = log.clone();
            async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else { return };
                let Some(Ok(Ws::Text(t))) = ws.next().await else { return };
                log.lock().unwrap().push(t.to_string());
                let reply = if t.contains("\"482913\"") {
                    format!(r#"{{"v":1,"type":"paired","data":{{"token":"{GOOD}"}}}}"#)
                } else {
                    r#"{"v":1,"type":"error","data":{"code":"bad_code"}}"#.to_string()
                };
                let _ = ws.send(Ws::text(reply)).await;
                let _ = ws.close(None).await;
            }
        })
        .await;
        (server, seen)
    }

    fn found(port: u16, name: &str) -> Found {
        Found { name: name.into(), host: "bureau.local".into(), port: 80, address: "127.0.0.1".into(), tls_port: port }
    }

    fn opts(port: u16) -> Options<'static> {
        Options {
            host: None,
            port: None,
            name: None,
            cfg_host: "bureau.local",
            cfg_tls_port: port,
            version: "0.3.0",
            os: "windows",
            computer: "LAPTOP",
        }
    }

    fn finder(boards: Vec<Found>) -> impl Fn() -> BoxFuture<'static, Vec<Found>> + Sync {
        move || {
            let b = boards.clone();
            Box::pin(async move { b })
        }
    }

    fn ring() -> Keyring<MemoryStore> {
        Keyring::new(MemoryStore::default(), "bureau")
    }

    #[tokio::test]
    async fn a_pairing_from_start_to_finish_saves_a_token_bound_to_the_certificate_that_was_checked() {
        let (server, seen) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        let mut con = Script::typing(&["y", "482 913"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        let code = run(&opts(server.port), dir.path(), &keys, &mut con, &find).await;
        let out = con.output();
        assert_eq!(code, 0, "{out}");
        assert!(out.contains("found Bureau at bureau.local (127.0.0.1)"), "{out}");
        assert!(out.contains(&format!("The board's fingerprint here: {}", fingerprint(&fixture_cert("test")))), "{out}");
        assert!(out.contains("paired over an encrypted connection"), "{out}");
        // What was saved is what `bureau run` accepts, and only that certificate.
        let raw = keys.get("board-token").unwrap().unwrap();
        let pin = tls::load_cert(dir.path()).unwrap().unwrap().1;
        assert_eq!(pin, fixture_cert("test"));
        assert_eq!(resolve(Some(&raw), Some(pin), None).unwrap().token.expose(), GOOD);
        assert!(!out.contains(GOOD), "the token is never printed");
        let frames = seen.lock().unwrap();
        assert_eq!(frames.len(), 1);
        assert!(frames[0].contains(r#""code":"482913""#) && frames[0].contains(r#""name":"LAPTOP""#), "{}", frames[0]);
    }

    #[tokio::test]
    async fn a_person_who_does_not_confirm_the_fingerprint_sends_no_code() {
        let (server, seen) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        for answer in ["", "n", "no", "maybe"] {
            let mut con = Script::typing(&[answer, "482913"]);
            let find = finder(vec![found(server.port, "Bureau")]);
            assert_eq!(run(&opts(server.port), dir.path(), &keys, &mut con, &find).await, 1, "{answer:?}");
            assert!(con.output().contains("not paired. If the fingerprints differ"), "{}", con.output());
            assert_eq!(con.asked.len(), 1, "never asked for the code");
        }
        assert!(seen.lock().unwrap().is_empty());
        assert!(keys.get("board-token").unwrap().is_none());
        assert!(!dir.path().join(tls::CERT_FILE).exists());
    }

    #[tokio::test]
    async fn a_wrong_code_saves_nothing() {
        let (server, _) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        let mut con = Script::typing(&["yes", "000000"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        assert_eq!(run(&opts(server.port), dir.path(), &keys, &mut con, &find).await, 1);
        assert!(con.output().contains("pairing failed: that code is wrong"), "{}", con.output());
        assert!(keys.get("board-token").unwrap().is_none());
        assert!(!dir.path().join(tls::CERT_FILE).exists());
    }

    #[tokio::test]
    async fn a_code_that_is_not_six_digits_is_not_sent() {
        let (server, seen) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let mut con = Script::typing(&["y", "12345"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        assert_eq!(run(&opts(server.port), dir.path(), &ring(), &mut con, &find).await, 2);
        assert!(con.output().contains("the code is the six digits"), "{}", con.output());
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn two_boards_ask_which_and_a_bad_answer_stops() {
        let (server, _) = board("test").await;
        let boards = vec![found(server.port, "Bureau"), found(server.port, "Other")];
        for (answer, code) in [("3", 2), ("x", 2), ("0", 2), ("-1", 2)] {
            let mut con = Script::typing(&[answer]);
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(run(&opts(server.port), dir.path(), &ring(), &mut con, &finder(boards.clone())).await, code, "{answer}");
            assert!(con.output().contains("  1. Bureau at bureau.local (127.0.0.1)") && con.output().contains("no such board"));
        }
        let mut con = Script::typing(&["2", "y", "482913"]); // choose the second
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(run(&opts(server.port), dir.path(), &ring(), &mut con, &finder(boards.clone())).await, 0);
        let mut con = Script::typing(&["", "y", "482913"]); // Enter picks the first
        assert_eq!(run(&opts(server.port), dir.path(), &ring(), &mut con, &finder(boards)).await, 0);
    }

    #[tokio::test]
    async fn no_encryption_means_no_pairing() {
        // Something answers on the port but it is not TLS; and nothing answers at all.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let _ = s.write_all(b"HTTP/1.1 400 plain\r\n\r\n").await;
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        let mut con = Script::typing(&["y", "482913"]);
        assert_eq!(run(&opts(port), dir.path(), &keys, &mut con, &finder(vec![found(port, "Bureau")])).await, 1);
        assert!(con.output().contains("not pairing without encryption"), "{}", con.output());
        assert_eq!(con.asked.len(), 0, "no fingerprint to compare, so nothing is asked");
        assert!(keys.get("board-token").unwrap().is_none());
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut con = Script::typing(&[]);
        assert_eq!(run(&opts(dead), dir.path(), &keys, &mut con, &finder(vec![found(dead, "Bureau")])).await, 1);
    }

    #[tokio::test]
    async fn the_address_given_on_the_command_line_skips_the_search() {
        let (server, _) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let mut o = opts(server.port);
        o.host = Some("127.0.0.1");
        o.name = Some("Desk PC");
        let never = || -> BoxFuture<'static, Vec<Found>> { panic!("must not look for boards") };
        let mut con = Script::typing(&["y", "482913"]);
        assert_eq!(run(&o, dir.path(), &ring(), &mut con, &never).await, 0, "{}", con.output());
        assert!(!con.output().contains("looking for boards"));
    }

    #[tokio::test]
    async fn notes_say_what_to_put_in_config_toml() {
        let (server, _) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let mut o = opts(1); // config says another port...
        o.cfg_host = "other.local"; // ...and another host
        let mut con = Script::typing(&["y", "482913"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        assert_eq!(run(&o, dir.path(), &ring(), &mut con, &find).await, 0, "{}", con.output());
        let out = con.output();
        assert!(out.contains(&format!("set [board] tls_port = {} in config.toml", server.port)), "{out}");
        assert!(out.contains("config.toml says host = \"other.local\" but this board is bureau.local"), "{out}");
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- pair::'`

Expected: compile errors (`unresolved module pair`, `cannot find trait Console`).

- [ ] **Step 3: Write the implementation**

Create `companion-rs/crates/bureau-cli/src/console.rs`:

```rust
//! What the commands that talk to a person (pair, update, self-update) say and ask, behind one
//! small trait so a test can play the person.

use std::io::{BufRead, Write};

pub trait Console: Send {
    /// Shows `prompt` without a newline and returns the line typed (empty at end of input).
    fn ask(&mut self, prompt: &str) -> String;
    fn say(&mut self, line: &str);
    /// A line that is rewritten in place (upload progress).
    fn progress(&mut self, text: &str);
}

pub struct Stdio;

impl Console for Stdio {
    fn ask(&mut self, prompt: &str) -> String {
        print!("{prompt}");
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        line.trim_end_matches(['\r', '\n']).to_string()
    }

    fn say(&mut self, line: &str) {
        println!("{line}");
    }

    fn progress(&mut self, text: &str) {
        print!("\r{text}   ");
        let _ = std::io::stdout().flush();
    }
}

/// A person who types the answers they were given, in order, and a record of what was said.
#[cfg(test)]
#[derive(Default)]
pub struct Script {
    pub answers: std::collections::VecDeque<String>,
    pub asked: Vec<String>,
    pub said: Vec<String>,
    pub progressed: Vec<String>,
}

#[cfg(test)]
impl Script {
    pub fn typing(answers: &[&str]) -> Self {
        Self { answers: answers.iter().map(|a| a.to_string()).collect(), ..Self::default() }
    }

    pub fn output(&self) -> String {
        self.said.join("\n")
    }
}

#[cfg(test)]
impl Console for Script {
    fn ask(&mut self, prompt: &str) -> String {
        self.asked.push(prompt.to_string());
        self.answers.pop_front().unwrap_or_default()
    }

    fn say(&mut self, line: &str) {
        self.said.push(line.to_string());
    }

    fn progress(&mut self, text: &str) {
        self.progressed.push(text.to_string());
    }
}
```

`companion-rs/crates/bureau-cli/src/pair.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! `bureau pair` (pairing.py `run`): find the board, show its certificate's fingerprint for the
//! person to compare with the board's screen, ask for the code, trade it for a token over a
//! connection that trusts that certificate alone, and save both.
//!
//! Trust on first use, and nothing weaker: there is no `--plaintext` (a board that can't speak
//! TLS is told to update first). The certificate is read unverified in exactly one place
//! (`bureau_core::peek`), nothing is sent over that connection, and the code goes only over the
//! one `peek`'s fingerprint was confirmed for.

use std::path::Path;
use std::time::Duration;

use bureau_core::keyring::{CredentialStore, Keyring};
use bureau_core::mdns::Found;
use bureau_core::pairing::{PairError, is_code, request_token, save_pairing};
use bureau_core::peek::peek_certificate;
use bureau_core::text::printable;
use bureau_core::tls::{self, fingerprint};
use futures_util::future::BoxFuture;

use crate::console::Console;

const PEEK_LIMIT: Duration = Duration::from_secs(5);
const PAIR_LIMIT: Duration = Duration::from_secs(10);

pub type Finder<'a> = &'a (dyn Fn() -> BoxFuture<'static, Vec<Found>> + Sync);

pub struct Options<'a> {
    /// `--host`: skip looking for boards.
    pub host: Option<&'a str>,
    /// `--port`: the board's HTTPS port (what the connection to the board uses).
    pub port: Option<u16>,
    /// `--name`: what the board shows for this computer.
    pub name: Option<&'a str>,
    pub cfg_host: &'a str,
    pub cfg_tls_port: u16,
    pub version: &'a str,
    pub os: &'a str,
    pub computer: &'a str,
}

fn describe(b: &Found) -> String {
    let mut s = format!("{} at {}", b.name, b.host);
    if !b.address.is_empty() {
        s.push_str(&format!(" ({})", b.address));
    }
    s
}

/// The `bureau pair` command; returns the exit code.
pub async fn run<S: CredentialStore>(
    o: &Options<'_>,
    dir: &Path,
    keyring: &Keyring<S>,
    con: &mut dyn Console,
    find: Finder<'_>,
) -> i32 {
    let mut host = o.host.map(str::to_string);
    let (mut tls_port, mut found_host) = (o.port.unwrap_or(o.cfg_tls_port), String::new());
    if host.is_none() {
        con.say("looking for boards on this network...");
        let boards = find().await;
        let chosen = match boards.len() {
            0 => None,
            1 => Some(boards[0].clone()),
            _ => {
                for (i, b) in boards.iter().enumerate() {
                    con.say(&format!("  {}. {}", i + 1, describe(b)));
                }
                let pick = con.ask("which one? [1] ");
                let pick = if pick.trim().is_empty() { "1" } else { pick.trim() };
                match pick.parse::<usize>() {
                    Ok(n) if (1..=boards.len()).contains(&n) && pick.bytes().all(|b| b.is_ascii_digit()) => {
                        Some(boards[n - 1].clone())
                    }
                    _ => {
                        con.say("no such board");
                        return 2;
                    }
                }
            }
        };
        match chosen {
            Some(b) => {
                host = Some(if b.address.is_empty() { b.host.clone() } else { b.address.clone() });
                if o.port.is_none() && b.tls_port != 0 {
                    tls_port = b.tls_port;
                }
                found_host = b.host.clone();
                con.say(&format!("found {}", describe(&b)));
            }
            None => {
                host = Some(o.cfg_host.to_string());
                con.say(&format!("no board answered; trying {} (use --host to pick another)", o.cfg_host));
            }
        }
    }
    let host = host.unwrap_or_default();

    con.say("On the board: Settings > Computer > Pair a computer.");
    let pin = match peek_certificate(&host, tls_port, PEEK_LIMIT).await {
        Ok(der) if tls::client_config(der.clone()).is_ok() => der,
        Ok(_) => {
            con.say(&format!("the board at {host}:{tls_port} presented a certificate that can't be used: not pairing."));
            return 1;
        }
        Err(e) => {
            con.say(&format!(
                "couldn't make an encrypted connection to {host}:{tls_port} ({}): not pairing without encryption. \
Check the board's address and network (a board from before TLS needs updating first: `bureau update`).",
                printable(&e.to_string(), 120)
            ));
            return 1;
        }
    };
    con.say(&format!("The board's fingerprint here: {}", fingerprint(&pin)));
    let same = con.ask("Does the board's screen show the same fingerprint? [y/N] ");
    if !matches!(same.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        con.say(
            "not paired. If the fingerprints differ, something on this network may be standing between \
this computer and the board: pair from another network, or check the board's address.",
        );
        return 1;
    }
    let typed = con.ask("Code shown on the board: ");
    let code: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if !is_code(&code) {
        con.say("the code is the six digits on the board's screen");
        return 2;
    }
    let name = o.name.unwrap_or(o.computer);
    let token = match request_token(&host, tls_port, &pin, &code, name, o.version, o.os, PAIR_LIMIT).await {
        Ok(t) => t,
        Err(PairError::Refused { message, .. }) => {
            con.say(&format!("pairing failed: {message}"));
            return 1;
        }
        Err(PairError::Changed) => {
            con.say("pairing failed: the board's certificate changed during pairing");
            return 1;
        }
        Err(PairError::BadReply(m)) => {
            con.say(&format!("pairing failed: the board's answer made no sense ({m})"));
            return 1;
        }
        Err(PairError::Unreachable(m)) => {
            con.say(&format!("couldn't reach the board at {host}:{tls_port}: {}", printable(&m, 120)));
            return 1;
        }
    };
    if let Err(e) = save_pairing(dir, &token, &pin, keyring) {
        con.say(&e.to_string());
        return 1;
    }
    con.say(
        "paired over an encrypted connection; the token is in the OS keychain and the board's certificate \
next to config.toml.",
    );
    if tls_port != o.cfg_tls_port {
        con.say(&format!("note: this board speaks TLS on port {tls_port}: set [board] tls_port = {tls_port} in config.toml."));
    }
    if !found_host.is_empty() && !found_host.eq_ignore_ascii_case(o.cfg_host) {
        con.say(&format!(
            "note: config.toml says host = \"{}\" but this board is {found_host}: set [board] host = \"{found_host}\".",
            o.cfg_host
        ));
    }
    con.say("Start the companion with `bureau run`.");
    0
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- pair::'`

Expected: 8 `pair` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau'
git add companion-rs/crates/bureau-cli/src/console.rs companion-rs/crates/bureau-cli/src/pair.rs companion-rs/crates/bureau-cli/src/main.rs companion-rs/crates/bureau-cli/Cargo.toml
git commit -m "bureau-cli: bureau pair

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C8: Firmware upload (core)

`ota.rs` is the client half of `firmware/main/ota.c` and `ota_ask.c`: `check_image` (non-empty, magic `0xE9`, at most the 7 MB slot), `image_version` (app descriptor at offset 32), `ask_board` (`POST /update/request` with `X-Bureau-Computer/Version/Sha256/Force/Source`, then poll `GET /update/status` with `X-Bureau-Grant` until allowed, denied, expired or cancelled; statuses 401, 403, 400, 404 = board from before the question, 409 busy, 429 cooldown, 503), `post_image` (`POST /update` with the single-use grant, progress callback, long timeout) and `board_firmware` (a hello/welcome probe to see which firmware the board runs after it restarts, retrying until a deadline).

**Files:**
- Create: `companion-rs/crates/bureau-core/src/ota.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod ota;` (after `pub mod mdns;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/ota.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::Token;
    use crate::testing::{HttpRequest, fixture_cert, http_board};
    use std::sync::{Arc, Mutex};

    const GRANT: &str = "0123456789abcdef";

    fn creds(identity: &str) -> Credentials {
        Credentials { token: Token::new("s3cret-token"), pin: fixture_cert(identity) }
    }

    fn board(port: u16) -> BoardHttp {
        BoardHttp::new("127.0.0.1", port, creds("test"))
    }

    /// A fake image: magic, then an app descriptor with `version` at the offset the board uses.
    fn image(version: &str, len: usize) -> Vec<u8> {
        let mut im = vec![0u8; len.max(DESC_OFFSET + 80)];
        im[0] = ESP_IMAGE_MAGIC;
        im[DESC_OFFSET..DESC_OFFSET + 4].copy_from_slice(&APP_DESC_MAGIC.to_le_bytes());
        im[DESC_OFFSET + 16..DESC_OFFSET + 16 + version.len()].copy_from_slice(version.as_bytes());
        im
    }

    #[test]
    fn the_version_is_read_from_the_app_descriptor() {
        assert_eq!(image_version(&image("0.3.17", 200)).as_deref(), Some("0.3.17"));
        assert_eq!(image_version(&image("0.3.17+dirty-1_b", 200)).as_deref(), Some("0.3.17+dirty-1_b"));
        let mut no_magic = image("0.3.17", 200);
        no_magic[DESC_OFFSET] ^= 1;
        assert_eq!(image_version(&no_magic), None);
        assert_eq!(image_version(&image("0.3 17", 200)), None, "a space is not a version");
        assert_eq!(image_version(&image("", 200)), None);
        assert_eq!(image_version(&[0xE9; 10]), None);
        let mut not_esp = image("0.3.17", 200);
        not_esp[0] = 0;
        assert_eq!(image_version(&not_esp), None);
    }

    #[test]
    fn a_signature_sector_is_recognised_only_where_the_signer_puts_it() {
        let mut im = vec![0u8; 3 * SIG_SECTOR];
        assert!(!is_signed(&im));
        im[2 * SIG_SECTOR] = SIG_MAGIC;
        im[2 * SIG_SECTOR + 1] = SIG_RSA;
        assert!(is_signed(&im));
        im.push(0);
        assert!(!is_signed(&im), "not a whole number of sectors");
        assert!(!is_signed(&[SIG_MAGIC, SIG_RSA]));
    }

    #[test]
    fn what_may_be_sent_is_checked_first() {
        assert_eq!(check_image(&[]), Err(ImageProblem::Empty));
        assert_eq!(check_image(b"MZ"), Err(ImageProblem::NotFirmware));
        assert_eq!(check_image(&image("1.0.0", 300)), Ok(()));
        let mut big = vec![0u8; SLOT_BYTES + 1];
        big[0] = ESP_IMAGE_MAGIC;
        assert_eq!(check_image(&big), Err(ImageProblem::TooBig(SLOT_BYTES + 1)));
        big.pop();
        assert_eq!(check_image(&big), Ok(()));
    }

    #[test]
    fn the_hash_is_sha256_in_lower_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    // ---- asking ---------------------------------------------------------------------------

    fn params() -> AskParams {
        AskParams {
            version: "0.3.17".into(),
            computer: "Laptop".into(),
            force: false,
            source: String::new(),
            sha256: Some("a".repeat(64)),
        }
    }

    async fn ask(port: u16, p: &AskParams) -> (Asked, usize) {
        let waits = Arc::new(Mutex::new(0usize));
        let w = waits.clone();
        let no = AtomicBool::new(false);
        let got = ask_board(&board(port), &creds("test"), p, Duration::from_millis(10), &mut move || *w.lock().unwrap() += 1, &no).await;
        let n = *waits.lock().unwrap();
        (got, n)
    }

    /// A board that answers the request with `first` and then each poll from `states`.
    async fn asking(first: (u16, &'static str), states: Vec<&'static str>) -> (crate::testing::TlsServer, Arc<Mutex<Vec<HttpRequest>>>) {
        let log = Arc::new(Mutex::new(Vec::<HttpRequest>::new()));
        let seen = log.clone();
        let polls = Arc::new(Mutex::new(0usize));
        let server = http_board("test", move |r| {
            seen.lock().unwrap().push(r.clone());
            match r.path.as_str() {
                "/update/request" => (first.0, first.1.to_string()),
                "/update/status" => {
                    let mut n = polls.lock().unwrap();
                    let state = states.get(*n).copied().unwrap_or("asking");
                    *n += 1;
                    (200, format!(r#"{{"state":"{state}"}}"#))
                }
                _ => (404, String::new()),
            }
        })
        .await;
        (server, log)
    }

    fn asking_reply(state: &str, wait: &str) -> String {
        format!(r#"{{"id":"{GRANT}","state":"{state}"{wait}}}"#)
    }

    #[tokio::test]
    async fn the_board_is_asked_with_who_and_what() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let (server, log) = asking((200, body), vec![]).await;
        let (got, _) = ask(server.port, &params()).await;
        assert_eq!(got, Asked::Allowed(GRANT.into()));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 1);
        let r = &log[0];
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/update/request"));
        assert_eq!(r.header("x-bureau-token"), Some("s3cret-token"));
        assert_eq!(r.header("x-bureau-computer"), Some("Laptop"));
        assert_eq!(r.header("x-bureau-version"), Some("0.3.17"));
        assert_eq!(r.header("x-bureau-sha256"), Some("a".repeat(64).as_str()));
        assert_eq!(r.header("x-bureau-force"), None);
        assert_eq!(r.header("x-bureau-source"), None);
        assert_eq!(r.header("content-length"), Some("0"));
    }

    #[tokio::test]
    async fn force_and_source_are_only_sent_when_asked_for() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let (server, log) = asking((200, body), vec![]).await;
        let mut p = params();
        p.force = true;
        p.source = "github".into();
        p.computer = "Zoë".into();
        ask(server.port, &p).await;
        let r = log.lock().unwrap()[0].clone();
        assert_eq!(r.header("x-bureau-force"), Some("1"));
        assert_eq!(r.header("x-bureau-source"), Some("github"));
        assert_eq!(r.header("x-bureau-computer"), Some("Zo?"), "headers are ASCII");
    }

    #[tokio::test]
    async fn the_person_taps_allow_while_it_waits() {
        let body: &'static str = Box::leak(asking_reply("asking", r#","wait_s":60"#).into_boxed_str());
        let (server, log) = asking((200, body), vec!["asking", "asking", "allowed"]).await;
        let (got, waits) = ask(server.port, &params()).await;
        assert_eq!(got, Asked::Allowed(GRANT.into()));
        assert_eq!(waits, 1, "the person is told once");
        let log = log.lock().unwrap();
        assert_eq!(log.iter().filter(|r| r.path == "/update/status").count(), 3);
        let poll = log.iter().find(|r| r.path == "/update/status").unwrap();
        assert_eq!(poll.method, "GET");
        assert_eq!(poll.header("x-bureau-grant"), Some(GRANT));
    }

    #[tokio::test]
    async fn the_board_can_say_no_or_nobody() {
        let body: &'static str = Box::leak(asking_reply("asking", "").into_boxed_str());
        let (server, _) = asking((200, body), vec!["denied"]).await;
        assert_eq!(ask(server.port, &params()).await.0, Asked::Denied);
        let (server, _) = asking((200, body), vec!["timeout"]).await;
        assert_eq!(ask(server.port, &params()).await.0, Asked::Timeout);
        let (server, _) = asking((200, body), vec!["rubbish"]).await;
        assert!(matches!(ask(server.port, &params()).await.0, Asked::Error(m) if m.contains("forgot")));
    }

    #[tokio::test(start_paused = false)]
    async fn nobody_answering_ends_when_the_boards_own_limit_and_the_slack_are_up() {
        // wait_s is clamped to at least 1 s; the slack is 15 s, so shrink time instead of waiting.
        let body: &'static str = Box::leak(asking_reply("asking", r#","wait_s":1"#).into_boxed_str());
        let (server, _) = asking((200, body), vec![]).await;
        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let no = AtomicBool::new(false);
        let got = tokio::time::timeout(
            Duration::from_secs(60),
            ask_board(&board(server.port), &creds("test"), &params(), Duration::from_secs(1), &mut || {}, &no),
        )
        .await
        .unwrap();
        assert_eq!(got, Asked::Timeout);
        assert!(started.elapsed() >= Duration::from_secs(16), "waited {:?}", started.elapsed());
    }

    #[tokio::test]
    async fn the_boards_other_answers_are_named() {
        for (status, want) in [(404, Asked::Unsupported), (409, Asked::Busy), (429, Asked::Cooldown)] {
            let (server, _) = asking((status, ""), vec![]).await;
            assert_eq!(ask(server.port, &params()).await.0, want, "{status}");
        }
        let (server, _) = asking((401, "bad s3cret-token"), vec![]).await;
        let (got, _) = ask(server.port, &params()).await;
        let Asked::Error(m) = got else { panic!("{got:?}") };
        assert!(m.contains("401") && !m.contains("s3cret-token"), "{m}");
    }

    #[tokio::test]
    async fn an_answer_that_makes_no_sense_is_not_believed() {
        for body in ["not json", "[]", r#"{"id":"x","state":"asking"}"#, r#"{"id":"0123456789ABCDEF","state":"allowed"}"#, r#"{"state":"allowed"}"#] {
            let (server, _) = asking((200, body), vec![]).await;
            assert!(matches!(ask(server.port, &params()).await.0, Asked::Error(_)), "{body}");
        }
    }

    #[tokio::test]
    async fn a_board_that_is_gone_is_unreachable_and_nothing_is_queued() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let (got, _) = ask(port, &params()).await;
        let Asked::Unreachable(m) = got else { panic!("{got:?}") };
        assert!(m.contains("127.0.0.1"), "{m}");
    }

    #[tokio::test]
    async fn headers_that_could_split_a_request_never_leave() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let (server, log) = asking((200, body), vec![]).await;
        let mut p = params();
        p.computer = "a\r\nX-Evil: 1".into();
        assert!(matches!(ask(server.port, &p).await.0, Asked::Error(_)));
        let mut p = params();
        p.sha256 = Some("xyz".into());
        assert!(matches!(ask(server.port, &p).await.0, Asked::Error(_)));
        assert!(log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn another_certificate_is_not_asked_anything() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let log = Arc::new(Mutex::new(0));
        let n = log.clone();
        let server = http_board("other", move |_| {
            *n.lock().unwrap() += 1;
            (200, body.to_string())
        })
        .await;
        let (got, _) = ask(server.port, &params()).await;
        let Asked::Error(m) = got else { panic!("{got:?}") };
        assert!(m.contains("pair again"), "{m}");
        assert_eq!(*log.lock().unwrap(), 0, "no request, so no token, reached it");
    }

    #[tokio::test]
    async fn cancelling_stops_the_wait() {
        let body: &'static str = Box::leak(asking_reply("asking", "").into_boxed_str());
        let (server, _) = asking((200, body), vec![]).await;
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let mut on_wait = move || c.store(true, Ordering::Relaxed);
        let got = ask_board(&board(server.port), &creds("test"), &params(), Duration::from_millis(10), &mut on_wait, &cancel).await;
        assert_eq!(got, Asked::Cancelled);
        let before = AtomicBool::new(true);
        let none = ask_board(&board(server.port), &creds("test"), &params(), Duration::from_millis(10), &mut || {}, &before).await;
        assert_eq!(none, Asked::Cancelled);
    }

    // ---- uploading ------------------------------------------------------------------------

    async fn upload(port: u16, im: &[u8], grant: &str, force: bool) -> (Upload, Vec<usize>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let no = AtomicBool::new(false);
        let got = post_image(&board(port), &creds("test"), im, grant, force, Duration::from_secs(20), &mut move |n| s.lock().unwrap().push(n), &no).await;
        let v = seen.lock().unwrap().clone();
        (got, v)
    }

    #[tokio::test]
    async fn the_image_the_person_chose_is_sent_whole_with_the_grant() {
        let log = Arc::new(Mutex::new(Vec::<HttpRequest>::new()));
        let seen = log.clone();
        let server = http_board("test", move |r| {
            seen.lock().unwrap().push(r);
            (200, "ok, restarting".to_string())
        })
        .await;
        let im = image("0.3.18", 100_000);
        let (got, progress) = upload(server.port, &im, GRANT, true).await;
        assert_eq!(got, Upload::Installed("ok, restarting".into()));
        let r = log.lock().unwrap()[0].clone();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/update"));
        assert_eq!(r.body, im);
        assert_eq!(r.header("x-bureau-grant"), Some(GRANT));
        assert_eq!(r.header("x-bureau-force"), Some("1"));
        assert_eq!(r.header("x-bureau-token"), Some("s3cret-token"));
        assert_eq!(r.header("content-type"), Some("application/octet-stream"));
        assert_eq!(progress.last(), Some(&im.len()), "progress ends at the whole image");
        assert!(progress.windows(2).all(|w| w[0] <= w[1]));
    }

    #[tokio::test]
    async fn a_legacy_board_gets_the_image_without_a_grant() {
        let log = Arc::new(Mutex::new(Vec::<HttpRequest>::new()));
        let seen = log.clone();
        let server = http_board("test", move |r| {
            seen.lock().unwrap().push(r);
            (200, String::new())
        })
        .await;
        let (got, _) = upload(server.port, &image("0.1.0", 500), "", false).await;
        assert_eq!(got, Upload::Installed("done".into()));
        let r = log.lock().unwrap()[0].clone();
        assert_eq!(r.header("x-bureau-grant"), None);
        assert_eq!(r.header("x-bureau-force"), None);
    }

    #[tokio::test]
    async fn the_boards_refusals_and_failures_are_told_apart() {
        for (status, kind) in [(400, "rejected"), (401, "rejected"), (403, "rejected"), (409, "rejected"), (500, "failed"), (503, "failed")] {
            let server = http_board("test", move |_| (status, "no way s3cret-token".to_string())).await;
            let (got, _) = upload(server.port, &image("1", 300), GRANT, false).await;
            let (name, text) = match got {
                Upload::Rejected(t) => ("rejected", t),
                Upload::Failed(t) => ("failed", t),
                other => panic!("{other:?}"),
            };
            assert_eq!(name, kind, "{status}");
            assert!(text.contains(&status.to_string()) && !text.contains("s3cret-token"), "{text}");
        }
    }

    #[tokio::test]
    async fn a_bad_grant_is_not_sent() {
        let server = http_board("test", |_| panic!("must not be reached")).await;
        let (got, _) = upload(server.port, &image("1", 300), "../x", false).await;
        assert_eq!(got, Upload::Failed("invalid update grant".into()));
    }

    #[tokio::test]
    async fn a_connection_that_breaks_mid_upload_is_a_failure_not_an_install() {
        use tokio::io::AsyncReadExt;
        let server = crate::testing::tls_server("test", |mut conn| async move {
            let mut piece = [0u8; 1024];
            let _ = conn.read(&mut piece).await;
            // hang up without answering
        })
        .await;
        let (got, _) = upload(server.port, &image("1", 200_000), GRANT, false).await;
        assert!(matches!(got, Upload::Failed(_)), "{got:?}");
    }

    // ---- after the install ----------------------------------------------------------------

    async fn welcoming(firmware: Option<&'static str>) -> crate::testing::TlsServer {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Ws;
        crate::testing::tls_server("test", move |conn| async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else { return };
            let Some(Ok(Ws::Text(_))) = ws.next().await else { return };
            let data = match firmware {
                Some(f) => serde_json::json!({"firmware": f}),
                None => serde_json::json!({}),
            };
            let m = Message::new("welcome", data.as_object().unwrap().clone());
            let _ = ws.send(Ws::text(m.encode())).await;
            let _ = ws.close(None).await;
        })
        .await
    }

    #[tokio::test]
    async fn after_an_install_the_board_says_which_firmware_it_runs() {
        let server = welcoming(Some("0.3.18")).await;
        let got = board_firmware("127.0.0.1", server.port, &creds("test"), "0.3.0", "PC", Duration::from_secs(5), Duration::from_millis(50)).await;
        assert_eq!(got, Ok(Some("0.3.18".into())));
        let server = welcoming(None).await;
        let got = board_firmware("127.0.0.1", server.port, &creds("test"), "0.3.0", "PC", Duration::from_secs(5), Duration::from_millis(50)).await;
        assert_eq!(got, Ok(None));
    }

    #[tokio::test]
    async fn a_board_that_never_comes_back_is_reported_after_the_time_given() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let started = std::time::Instant::now();
        let got = board_firmware("127.0.0.1", port, &creds("test"), "0.3.0", "PC", Duration::from_millis(400), Duration::from_millis(100)).await;
        assert!(got.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- ota::'`

Expected: compile errors (`unresolved module ota`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/ota.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! Send new firmware to the board over Wi-Fi (ota.py): the same three-step conversation, none of
//! which holds a connection open while someone decides.
//!
//! 1. `POST /update/request` says who is asking and which version; the board puts "Allow?" on
//!    its screen and answers with an id.
//! 2. `GET /update/status` (about once a second) until the answer is allow, deny or nobody.
//! 3. `POST /update` with the image and that id (`X-Bureau-Grant`): the board writes it to its
//!    spare slot and restarts into it. If the new firmware can't get back onto Wi-Fi the board
//!    returns to the old one at its next restart (the bootloader's rollback; nothing here).
//!
//! A board from before the question answers 404 to step 1: the image is then sent as before.
//! Nothing is ever queued: if the board can't be reached this says so.
//!
//! Every call is `boardhttp`: straight to the board, TLS trusting the pinned certificate alone,
//! the token in `X-Bureau-Token`. Nothing here opens a socket of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use crate::boardhttp::{BoardHttp, HttpError};
use crate::credentials::Credentials;
use crate::link::{self, LinkError};
use crate::protocol::{Hello, Message, Reply, classify_reply, hello};
use crate::text::{printable, scrub};

pub const ESP_IMAGE_MAGIC: u8 = 0xE9;
/// Each of the board's two firmware slots (partitions.csv); a bigger image can't be installed.
pub const SLOT_BYTES: usize = 7 * 1024 * 1024;
const SIG_SECTOR: usize = 4096;
const SIG_MAGIC: u8 = 0xE7;
const SIG_RSA: u8 = 0x02;
/// esp_image_header_t (24) + the first esp_image_segment_header_t (8): then esp_app_desc_t.
const DESC_OFFSET: usize = 24 + 8;
const APP_DESC_MAGIC: u32 = 0xABCD_5432;

pub const CALL_TIMEOUT: Duration = Duration::from_secs(10);
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(180);
pub const POLL: Duration = Duration::from_secs(1);
/// Beyond the board's own limit (`wait_s`), in case a poll or two was slow.
const ASK_SLACK: Duration = Duration::from_secs(15);
pub const NO_ANSWER: &str = "nobody answered on the board";
pub const REFUSED: &str = "refused on the board";

/// True if the image ends with the Secure Boot V2 signature sector that
/// `firmware/tools/signing.sh sign` appends. Only the board can tell whether the key is right.
pub fn is_signed(image: &[u8]) -> bool {
    image.len() >= 2 * SIG_SECTOR
        && image.len() % SIG_SECTOR == 0
        && image[image.len() - SIG_SECTOR] == SIG_MAGIC
        && image[image.len() - SIG_SECTOR + 1] == SIG_RSA
}

/// The firmware version inside an image (its esp_app_desc_t), if it has one.
pub fn image_version(image: &[u8]) -> Option<String> {
    if image.len() < DESC_OFFSET + 80 || image[0] != ESP_IMAGE_MAGIC {
        return None;
    }
    let magic = u32::from_le_bytes(image[DESC_OFFSET..DESC_OFFSET + 4].try_into().ok()?);
    if magic != APP_DESC_MAGIC {
        return None;
    }
    let raw = &image[DESC_OFFSET + 16..DESC_OFFSET + 48];
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    let text: String = raw[..end]
        .iter()
        .map(|b| if b.is_ascii() { *b as char } else { '?' })
        .collect();
    let ok = (1..=31).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+_-".contains(&b));
    ok.then_some(text)
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum ImageProblem {
    #[error("the file is empty")]
    Empty,
    #[error("it doesn't look like ESP32 firmware (expected bureau.bin from the firmware build)")]
    NotFirmware,
    #[error("it is {0} bytes: bigger than the board's {SLOT_BYTES}-byte firmware slot")]
    TooBig(usize),
}

pub fn check_image(image: &[u8]) -> Result<(), ImageProblem> {
    match image.first() {
        None => Err(ImageProblem::Empty),
        Some(&b) if b != ESP_IMAGE_MAGIC => Err(ImageProblem::NotFirmware),
        _ if image.len() > SLOT_BYTES => Err(ImageProblem::TooBig(image.len())),
        _ => Ok(()),
    }
}

pub fn sha256_hex(image: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, image);
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// What the request to install firmware says about itself (the `X-Bureau-*` headers).
#[derive(Debug, Clone, Default)]
pub struct AskParams {
    pub version: String,
    pub computer: String,
    pub force: bool,
    /// `"github"` words the board's question as an update found online.
    pub source: String,
    pub sha256: Option<String>,
}

/// How a request to install firmware ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// Send the image with this grant.
    Allowed(String),
    Denied,
    Timeout,
    Busy,
    Cooldown,
    /// A board from before the question: it doesn't ask, the image is sent as before.
    Unsupported,
    Unreachable(String),
    Error(String),
    Cancelled,
}

impl Asked {
    /// What to tell the person for the endings that stop an update (None for those that go on).
    pub fn problem(&self) -> Option<String> {
        Some(match self {
            Asked::Denied => REFUSED.into(),
            Asked::Timeout => NO_ANSWER.into(),
            Asked::Busy => "another update is waiting for an answer on the board".into(),
            Asked::Cooldown => "the board refused a moment ago; try again in a little while".into(),
            Asked::Unreachable(m) | Asked::Error(m) => m.clone(),
            Asked::Cancelled => "cancelled".into(),
            Asked::Allowed(_) | Asked::Unsupported => return None,
        })
    }
}

fn is_grant(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn ascii(text: &str) -> String {
    text.chars().map(|c| if c.is_ascii() { c } else { '?' }).collect()
}

fn wait_seconds(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => match n.as_f64() {
            Some(w) if w.is_finite() => w.clamp(1.0, 120.0),
            _ => 60.0,
        },
        _ => 60.0,
    }
}

/// A board's text, made safe to show: the token scrubbed out, control characters dropped.
fn board_text(creds: &Credentials, text: &str) -> String {
    printable(&scrub(text, &[creds.token.expose()]), 200).trim().to_string()
}

fn failure(http: &BoardHttp, creds: &Credentials, e: &HttpError) -> String {
    match e {
        HttpError::Link(LinkError::Certificate) => e.to_string(),
        other => board_text(creds, &other.to_string()).replace('\n', " ").trim().to_string()
            + &format!(" ({})", http.host()),
    }
}

fn cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

fn with_grant<'a>(headers: &'a [(&'a str, String)], grant: Option<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut v: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
    if let Some(g) = grant {
        v.push(("X-Bureau-Grant", g));
    }
    v
}

/// Steps 1 and 2: asks the board and waits for the tap. `on_wait` is called once, when the
/// question is on the board's screen. `poll` is how often the answer is looked for.
pub async fn ask_board(
    http: &BoardHttp,
    creds: &Credentials,
    p: &AskParams,
    poll: Duration,
    on_wait: &mut (dyn FnMut() + Send),
    cancel: &AtomicBool,
) -> Asked {
    let odd = |s: &str| s.chars().any(|c| c.is_control());
    if odd(&p.version) || odd(&p.computer) || odd(&p.source) {
        return Asked::Error("invalid character in update request header".into());
    }
    let mut headers: Vec<(&str, String)> = Vec::new();
    if let Some(sha) = &p.sha256 {
        if !is_sha256(sha) {
            return Asked::Error("invalid update SHA-256".into());
        }
        headers.push(("X-Bureau-Sha256", sha.clone()));
    }
    if !p.computer.is_empty() {
        headers.push(("X-Bureau-Computer", ascii(&p.computer)));
    }
    if !p.version.is_empty() {
        headers.push(("X-Bureau-Version", ascii(&p.version)));
    }
    if p.force {
        headers.push(("X-Bureau-Force", "1".into()));
    }
    if !p.source.is_empty() {
        headers.push(("X-Bureau-Source", p.source.clone()));
    }
    if cancelled(cancel) {
        return Asked::Cancelled;
    }
    let first = http
        .request("POST", "/update/request", &with_grant(&headers, None), &[], CALL_TIMEOUT, &mut |_| {})
        .await;
    let reply = match first {
        Ok(r) => r,
        Err(e @ HttpError::Link(LinkError::Certificate)) => return Asked::Error(e.to_string()),
        Err(e) => {
            return Asked::Unreachable(format!("can't reach the board at {} ({})", http.host(), failure(http, creds, &e)));
        }
    };
    if cancelled(cancel) {
        return Asked::Cancelled;
    }
    let body = String::from_utf8_lossy(&reply.body).into_owned();
    match reply.status {
        404 => return Asked::Unsupported,
        409 => return Asked::Busy,
        429 => return Asked::Cooldown,
        200 => {}
        status => {
            return Asked::Error(format!("the board answered {status} {}", board_text(creds, &body)));
        }
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&body) else {
        return Asked::Error("the board's answer made no sense".into());
    };
    let (Some(Value::String(grant)), Some(Value::String(state))) = (obj.get("id"), obj.get("state")) else {
        return Asked::Error("the board's answer made no sense".into());
    };
    if !is_grant(grant) {
        return Asked::Error("the board returned an invalid update grant".into());
    }
    let grant = grant.clone();
    let mut state = state.clone();
    let wait = Duration::from_secs_f64(wait_seconds(obj.get("wait_s")));
    let deadline = tokio::time::Instant::now() + wait + ASK_SLACK;
    let mut told = false;
    while !cancelled(cancel) {
        match state.as_str() {
            "allowed" => return Asked::Allowed(grant),
            "denied" => return Asked::Denied,
            "timeout" => return Asked::Timeout,
            "asking" => {}
            _ => return Asked::Error("the board forgot the question; try again".into()),
        }
        if tokio::time::Instant::now() >= deadline {
            return Asked::Timeout;
        }
        if !told {
            told = true;
            on_wait();
        }
        tokio::time::sleep(poll).await;
        if cancelled(cancel) {
            break;
        }
        let status = http
            .request("GET", "/update/status", &with_grant(&headers, Some(&grant)), &[], CALL_TIMEOUT, &mut |_| {})
            .await;
        let reply = match status {
            Ok(r) => r,
            Err(e) => return Asked::Unreachable(format!("lost the board while waiting ({})", failure(http, creds, &e))),
        };
        let body = String::from_utf8_lossy(&reply.body).into_owned();
        if reply.status != 200 {
            return Asked::Error(format!("the board answered {} {}", reply.status, board_text(creds, &body)));
        }
        state = match serde_json::from_str::<Value>(&body) {
            Ok(v) => match v.get("state") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => "None".into(),
            },
            Err(_) => return Asked::Error("the board's answer made no sense".into()),
        };
    }
    Asked::Cancelled
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upload {
    Installed(String),
    /// The board said no (4xx).
    Rejected(String),
    /// Transport failure or 5xx.
    Failed(String),
    Cancelled,
}

/// Step 3. A board's refusal and a broken connection are told apart.
pub async fn post_image(
    http: &BoardHttp,
    creds: &Credentials,
    image: &[u8],
    grant: &str,
    force: bool,
    timeout: Duration,
    progress: &mut (dyn FnMut(usize) + Send),
    cancel: &AtomicBool,
) -> Upload {
    let mut headers = vec![("Content-Type", "application/octet-stream")];
    if force {
        headers.push(("X-Bureau-Force", "1")); // install even if older than the board's firmware
    }
    if !grant.is_empty() {
        if !is_grant(grant) {
            return Upload::Failed("invalid update grant".into());
        }
        headers.push(("X-Bureau-Grant", grant));
    }
    if cancelled(cancel) {
        return Upload::Cancelled;
    }
    let reply = match http.request("POST", "/update", &headers, image, timeout, progress).await {
        Ok(r) => r,
        Err(e) => return Upload::Failed(format!("update failed: {}", failure(http, creds, &e))),
    };
    let text = board_text(creds, &String::from_utf8_lossy(&reply.body));
    match reply.status {
        200..=299 => Upload::Installed(if text.is_empty() { "done".into() } else { text }),
        400..=499 => Upload::Rejected(format!("the board refused the update: {} {text}", reply.status)),
        status => Upload::Failed(format!("update failed: the board answered {status} {text}")),
    }
}

/// After an install: does the board come back, and on which firmware? Signs in with `hello`
/// over the pinned connection until it is welcomed or `within` is up. `Ok(None)`: it came back
/// but told no version. This changes nothing on the board; it is only a read of `welcome`.
pub async fn board_firmware(
    host: &str,
    port: u16,
    creds: &Credentials,
    version: &str,
    computer: &str,
    within: Duration,
    retry_every: Duration,
) -> Result<Option<String>, String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as Ws;
    let deadline = tokio::time::Instant::now() + within;
    let mut last: String;
    loop {
        let attempt = async {
            let mut ws = link::connect(host, port, creds).await.map_err(|e| e.to_string())?;
            let frame = hello(&Hello {
                token: creds.token.expose(),
                version,
                os: std::env::consts::OS,
                computer,
                capabilities: &[],
                yield_: true,
            })
            .encode();
            ws.send(Ws::text(frame)).await.map_err(|e| e.to_string())?;
            let text = loop {
                match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
                    Ok(Some(Ok(Ws::Ping(_) | Ws::Pong(_)))) => {}
                    Ok(Some(Ok(Ws::Text(t)))) => break t.to_string(),
                    _ => return Err("no welcome".to_string()),
                }
            };
            let _ = ws.close(None).await;
            match Message::decode(&text).map(|m| classify_reply(&m, &[creds.token.expose()])) {
                Ok(Reply::Welcome(w)) => Ok(w.firmware),
                // Another companion has it: the token works and the board is up, but this
                // says nothing about the firmware.
                Ok(Reply::Busy { .. }) => Ok(None),
                Ok(Reply::Refused { code }) => Err(format!("the board refused the sign-in: {code}")),
                _ => Err("an answer that wasn't welcome".to_string()),
            }
        };
        match attempt.await {
            Ok(found) => return Ok(found),
            Err(e) => last = e,
        }
        if tokio::time::Instant::now() + retry_every >= deadline {
            return Err(last);
        }
        tokio::time::sleep(retry_every).await;
    }
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- ota::'`

Expected: 22 `ota` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/ota.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: firmware upload client (ask, send, confirm)

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C9: bureau update and the firmware part of check-update

`firmware::update` is the whole command: check the image, note if it is unsigned, ask the board (printing "waiting for you to press Allow on the board"), send with progress every 10 %, then confirm that the board comes back reporting the new firmware (a rollback is reported as a failure, exit 1). `check_update` ports Python's `check-update`. Tests use `dual_board`, so a single fake board answers both the HTTPS calls and the hello/welcome probe. **Tests never touch a real board.**

**Files:**
- Create: `companion-rs/crates/bureau-cli/src/firmware.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-cli/src/main.rs` add the line `mod firmware;` after `mod doctor;` (order does not matter, rustfmt does not reorder `mod` lines).

Create `companion-rs/crates/bureau-cli/src/firmware.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::releases::{Fetched, GetError};
    use bureau_core::secrets::Token;
    use bureau_core::testing::{HttpRequest, dual_board, fixture_cert};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    const GRANT: &str = "0123456789abcdef";

    fn creds() -> Credentials {
        Credentials { token: Token::new("s3cret-token"), pin: fixture_cert("test") }
    }

    /// A fake image the board's checks would accept: magic, app descriptor with the version.
    fn image(version: &str, len: usize) -> Vec<u8> {
        let mut im = vec![0u8; len];
        im[0] = 0xE9;
        im[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
        im[48..48 + version.len()].copy_from_slice(version.as_bytes());
        im
    }

    struct Fx {
        dir: tempfile::TempDir,
        file: std::path::PathBuf,
    }

    fn fx(bytes: &[u8]) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bureau.bin");
        std::fs::write(&file, bytes).unwrap();
        Fx { dir, file }
    }

    fn params<'a>(f: &'a Fx, port: u16, verify: bool) -> UpdateParams<'a> {
        UpdateParams {
            host: "127.0.0.1",
            port,
            file: &f.file,
            force: false,
            verify,
            computer: "LAPTOP",
            version: "0.3.0",
            poll: Duration::from_millis(10),
            verify_within: Duration::from_secs(5),
            verify_every: Duration::from_millis(50),
        }
    }

    type Log = Arc<Mutex<Vec<HttpRequest>>>;

    /// A board that asks, is allowed (after `polls` polls), takes the image, and then runs
    /// `after_install` as its firmware (an old version = it rolled back).
    async fn board(polls: usize, after_install: &'static str) -> (bureau_core::testing::TlsServer, Log) {
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let firmware = Arc::new(Mutex::new("0.3.17".to_string()));
        let (l, fw) = (log.clone(), firmware.clone());
        let n = Mutex::new(0usize);
        let server = dual_board(
            "test",
            move |r| {
                l.lock().unwrap().push(r.clone());
                match (r.method.as_str(), r.path.as_str()) {
                    ("POST", "/update/request") => (200, format!(r#"{{"id":"{GRANT}","state":"asking","wait_s":60}}"#)),
                    ("GET", "/update/status") => {
                        let mut n = n.lock().unwrap();
                        *n += 1;
                        let state = if *n > polls { "allowed" } else { "asking" };
                        (200, format!(r#"{{"state":"{state}"}}"#))
                    }
                    ("POST", "/update") => {
                        *fw.lock().unwrap() = after_install.to_string();
                        (200, "ok, restarting".to_string())
                    }
                    _ => (404, String::new()),
                }
            },
            firmware,
        )
        .await;
        (server, log)
    }

    fn paths(log: &Log) -> Vec<String> {
        log.lock().unwrap().iter().map(|r| format!("{} {}", r.method, r.path)).collect()
    }

    #[tokio::test]
    async fn the_whole_conversation_ends_with_the_board_on_the_new_firmware() {
        let im = image("0.3.18", 300_000);
        let f = fx(&im);
        let (server, log) = board(2, "0.3.18").await;
        let mut con = Script::default();
        let code = update(&params(&f, server.port, true), &creds(), &mut con, &AtomicBool::new(false)).await;
        let out = con.output();
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            paths(&log).iter().filter(|p| !p.contains("/ws")).cloned().collect::<Vec<_>>(),
            ["POST /update/request", "GET /update/status", "GET /update/status", "GET /update/status", "POST /update"]
        );
        for want in [
            "note: this image is not signed",
            "waiting for you to tap Allow on the board (60 s)...",
            "allowed on the board.",
            "sending 293 KB to 127.0.0.1; the screen shows progress...",
            "ok, restarting",
            "waiting for the board to restart...",
            "the board is back on firmware 0.3.18.",
        ] {
            assert!(out.contains(want), "{want:?} not in\n{out}");
        }
        let upload = log.lock().unwrap().iter().find(|r| r.path == "/update").cloned().unwrap();
        assert_eq!(upload.body, im, "the image the person chose, whole");
        assert_eq!(upload.header("x-bureau-grant"), Some(GRANT));
        assert_eq!(upload.header("x-bureau-token"), Some("s3cret-token"));
        let first = log.lock().unwrap()[0].clone();
        assert_eq!(first.header("x-bureau-version"), Some("0.3.18"));
        assert_eq!(first.header("x-bureau-sha256"), Some(sha256_hex(&im).as_str()));
        assert_eq!(first.header("x-bureau-computer"), Some("LAPTOP"));
        assert!(con.progressed.first().is_some_and(|p| p == "sending... 0%") && con.progressed.last().is_some_and(|p| p == "sending... 100%"), "{:?}", con.progressed);
        assert!(con.progressed.windows(2).all(|w| w[0] != w[1]), "each step once");
        assert!(!out.contains("s3cret-token"));
    }

    #[tokio::test]
    async fn a_board_that_rolls_back_is_not_called_a_success() {
        let f = fx(&image("0.3.18", 5000));
        let (server, _) = board(0, "0.3.17").await; // comes back on the old firmware
        let mut p = params(&f, server.port, true);
        p.verify_within = Duration::from_millis(400);
        let mut con = Script::default();
        assert_eq!(update(&p, &creds(), &mut con, &AtomicBool::new(false)).await, 1);
        assert!(con.output().contains("the board runs 0.3.17, not 0.3.18"), "{}", con.output());
    }

    #[tokio::test]
    async fn verification_can_be_turned_off() {
        let f = fx(&image("0.3.18", 5000));
        let (server, log) = board(0, "0.3.17").await;
        let mut con = Script::default();
        assert_eq!(update(&params(&f, server.port, false), &creds(), &mut con, &AtomicBool::new(false)).await, 0);
        assert!(!paths(&log).iter().any(|p| p.contains("/ws")));
        assert!(!con.output().contains("waiting for the board to restart"));
    }

    #[tokio::test]
    async fn the_boards_no_stops_the_update_before_a_byte_is_sent() {
        let f = fx(&image("0.3.18", 5000));
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let server = dual_board(
            "test",
            move |r| {
                l.lock().unwrap().push(r.clone());
                match r.path.as_str() {
                    "/update/request" => (200, format!(r#"{{"id":"{GRANT}","state":"asking"}}"#)),
                    _ => (200, r#"{"state":"denied"}"#.to_string()),
                }
            },
            Arc::new(Mutex::new(String::new())),
        )
        .await;
        let mut con = Script::default();
        assert_eq!(update(&params(&f, server.port, true), &creds(), &mut con, &AtomicBool::new(false)).await, 1);
        assert!(con.output().contains("update not started: refused on the board"), "{}", con.output());
        assert!(!paths(&log).contains(&"POST /update".to_string()));
    }

    #[tokio::test]
    async fn an_older_board_that_does_not_ask_gets_the_image_directly() {
        let f = fx(&image("0.3.18", 5000));
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let server = dual_board(
            "test",
            move |r| {
                l.lock().unwrap().push(r.clone());
                if r.path == "/update/request" { (404, String::new()) } else { (200, "done".into()) }
            },
            Arc::new(Mutex::new("0.3.18".to_string())),
        )
        .await;
        let mut con = Script::default();
        assert_eq!(update(&params(&f, server.port, true), &creds(), &mut con, &AtomicBool::new(false)).await, 0, "{}", con.output());
        assert!(con.output().contains("from before updates asked for a tap; sending directly."), "{}", con.output());
        let up = log.lock().unwrap().iter().find(|r| r.path == "/update").cloned().unwrap();
        assert_eq!(up.header("x-bureau-grant"), None);
    }

    #[tokio::test]
    async fn the_boards_refusal_of_the_image_is_reported() {
        let f = fx(&image("0.3.18", 5000));
        let server = dual_board(
            "test",
            |r| match r.path.as_str() {
                "/update/request" => (200, format!(r#"{{"id":"{GRANT}","state":"allowed"}}"#)),
                _ => (403, "image is not signed with this board's key".to_string()),
            },
            Arc::new(Mutex::new(String::new())),
        )
        .await;
        let mut con = Script::default();
        assert_eq!(update(&params(&f, server.port, true), &creds(), &mut con, &AtomicBool::new(false)).await, 1);
        assert!(con.output().contains("the board refused the update: 403 image is not signed"), "{}", con.output());
    }

    #[tokio::test]
    async fn files_that_are_not_firmware_are_never_sent() {
        let (server, log) = board(0, "x").await;
        for (bytes, want) in [
            (b"MZ not firmware".to_vec(), "doesn't look like ESP32 firmware"),
            (Vec::new(), "doesn't look like ESP32 firmware"),
            ({ let mut v = vec![0u8; 7 * 1024 * 1024 + 1]; v[0] = 0xE9; v }, "bigger than the board's"),
        ] {
            let f = fx(&bytes);
            let mut con = Script::default();
            assert_eq!(update(&params(&f, server.port, true), &creds(), &mut con, &AtomicBool::new(false)).await, 1);
            assert!(con.output().contains(want), "{}", con.output());
        }
        let mut con = Script::default();
        let gone = fx(b"x");
        let mut p = params(&gone, server.port, true);
        let missing = gone.dir.path().join("nope.bin");
        p.file = &missing;
        assert_eq!(update(&p, &creds(), &mut con, &AtomicBool::new(false)).await, 1);
        assert!(con.output().starts_with("can't read "), "{}", con.output());
        assert!(log.lock().unwrap().is_empty(), "nothing reached the board");
    }

    #[tokio::test]
    async fn a_board_that_is_off_is_told_so_and_nothing_is_queued() {
        let f = fx(&image("0.3.18", 5000));
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut con = Script::default();
        assert_eq!(update(&params(&f, port, true), &creds(), &mut con, &AtomicBool::new(false)).await, 1);
        assert!(con.output().contains("Nothing was sent or queued: check that it is on and on this network"), "{}", con.output());
    }

    #[tokio::test]
    async fn another_certificate_gets_neither_the_token_nor_the_image() {
        let f = fx(&image("0.3.18", 5000));
        let log: Log = Arc::new(Mutex::new(Vec::new()));
        let l = log.clone();
        let server = dual_board("other", move |r| { l.lock().unwrap().push(r); (200, String::new()) }, Arc::new(Mutex::new(String::new()))).await;
        let mut con = Script::default();
        assert_eq!(update(&params(&f, server.port, true), &creds(), &mut con, &AtomicBool::new(false)).await, 1);
        assert!(con.output().contains("pair again"), "{}", con.output());
        assert!(log.lock().unwrap().is_empty());
    }

    // ---- check-update -----------------------------------------------------------------------

    struct Github(HashMap<String, Vec<u8>>);

    impl Get for Github {
        fn get<'a>(&'a self, url: &'a str, _h: &'a [(&'a str, String)], _m: usize, _t: Duration) -> Fetched<'a> {
            let a = self.0.get(url).cloned();
            Box::pin(async move { a.ok_or(GetError::Status(404)) })
        }
    }

    fn github(tag: &str) -> Github {
        let rel = serde_json::json!([{"tag_name": tag, "assets": [{"name": "bureau.bin", "size": 5,
            "browser_download_url": format!("https://github.com/Georgeos-Development-Good-Morning/Bureau/releases/download/{tag}/bureau.bin"),
            "digest": format!("sha256:{}", "1".repeat(64))}]}]);
        let mut m = HashMap::new();
        m.insert("https://api.github.com/repos/Georgeos-Development-Good-Morning/Bureau/releases?per_page=30".to_string(), serde_json::to_vec(&rel).unwrap());
        Github(m)
    }

    #[tokio::test]
    async fn check_update_reads_the_boards_version_from_its_last_report() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(board_info::diag_path(dir.path()), r#"{"firmware":"0.3.17","received_at":1}"#).unwrap();
        let cfg = bureau_core::config::parse("").unwrap();
        let mut con = Script::default();
        let code = check_update(dir.path(), &cfg, &github("v0.3.18"), "", None, &mut con).await;
        assert_eq!(code, 0);
        assert_eq!(con.said, [
            "releases from Georgeos-Development-Good-Morning/Bureau",
            "board runs 0.3.17 (its last report to the companion)",
            "v0.3.18 is available (the board runs 0.3.17)",
            "not installed: the companion offers it to the board, and the board asks you first",
        ]);
    }

    #[tokio::test]
    async fn check_update_without_any_version_says_how_to_give_one() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = bureau_core::config::parse("").unwrap();
        let mut con = Script::default();
        let code = check_update(dir.path(), &cfg, &github("v0.3.18"), "", None, &mut con).await;
        assert_eq!(code, 1);
        assert!(con.output().contains("board's version unknown (run the companion for a minute, or pass --board-version)"), "{}", con.output());
        let mut con = Script::default();
        assert_eq!(check_update(dir.path(), &cfg, &github("v0.3.18"), "", Some("0.3.18"), &mut con).await, 0);
        assert!(con.output().contains("board runs 0.3.18 (given)"), "{}", con.output());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- firmware::'`

Expected: compile errors (`unresolved module firmware`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-cli/src/firmware.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! `bureau update <bureau.bin>` and `bureau check-update` (ota.py `send_update`, updates.py
//! `check_update_main`).
//!
//! `update` sends the image the person chose, and only after the board's own "Allow?" has been
//! tapped. It never decides anything for the board: the board's bootloader rolls back to the
//! old firmware by itself if the new one can't get onto Wi-Fi within 30 s. What is added over
//! the Python command is the end of the story: after the board restarts, ask it which firmware
//! it runs, so "installed" and "rolled back" don't look the same.
//!
//! These commands flash a real board. They are never run by a test against real hardware: tests
//! use a fake board in this process (bureau-core's `testing::dual_board`) or the Python mock
//! board, and a person runs them against hardware only when they have said so.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bureau_core::board_info;
use bureau_core::boardhttp::BoardHttp;
use bureau_core::config::Config;
use bureau_core::credentials::Credentials;
use bureau_core::ota::{
    self, AskParams, Asked, ImageProblem, Upload, ask_board, board_firmware, check_image, image_version, is_signed,
    post_image, sha256_hex,
};
use bureau_core::releases::Get;
use bureau_core::text::{clip_utf8, printable};
use bureau_core::updates::{self, Settings};

use crate::console::Console;

pub struct UpdateParams<'a> {
    pub host: &'a str,
    pub port: u16,
    pub file: &'a Path,
    pub force: bool,
    /// Ask the board which firmware it runs once it has restarted.
    pub verify: bool,
    pub computer: &'a str,
    /// This companion's version, for the sign-in that verifies.
    pub version: &'a str,
    pub poll: Duration,
    pub verify_within: Duration,
    pub verify_every: Duration,
}

impl UpdateParams<'_> {
    pub const POLL: Duration = ota::POLL;
    /// The board restarts, may roll back after 30 s, and restarts again: look for a minute and a half.
    pub const VERIFY_WITHIN: Duration = Duration::from_secs(90);
    pub const VERIFY_EVERY: Duration = Duration::from_secs(3);
}

fn percent(sent: usize, total: usize) -> usize {
    if total == 0 { 100 } else { sent * 100 / total }
}

/// Waits for the board to say it runs `expected`. `Ok(true)`: it does (or it came back and
/// doesn't say, which is told); `Ok(false)`: it came back on something else.
async fn confirm(p: &UpdateParams<'_>, creds: &Credentials, expected: &str, con: &mut dyn Console) -> bool {
    con.say("waiting for the board to restart...");
    let deadline = tokio::time::Instant::now() + p.verify_within;
    let mut last: Option<String> = None;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match board_firmware(p.host, p.port, creds, p.version, p.computer, left, p.verify_every).await {
            Ok(Some(fw)) if fw == expected => {
                con.say(&format!("the board is back on firmware {fw}."));
                return true;
            }
            Ok(Some(fw)) => last = Some(fw),
            Ok(None) => {
                con.say("the board is back (it didn't say which firmware it runs).");
                return true;
            }
            Err(e) => {
                con.say(&format!("couldn't confirm the new firmware: {}. Check the board's screen.", printable(&e, 120)));
                return last.is_none();
            }
        }
        if tokio::time::Instant::now() + p.verify_every >= deadline {
            break;
        }
        tokio::time::sleep(p.verify_every).await;
    }
    let seen = last.unwrap_or_default();
    con.say(&format!(
        "the board runs {seen}, not {expected}: the new firmware did not stay. If it couldn't get onto Wi-Fi the board \
goes back to the old one by itself; check its screen."
    ));
    false
}

/// `bureau update`: returns the exit code.
pub async fn update(p: &UpdateParams<'_>, creds: &Credentials, con: &mut dyn Console, cancel: &AtomicBool) -> i32 {
    let image = match std::fs::read(p.file) {
        Ok(i) => i,
        Err(e) => {
            con.say(&format!("can't read {}: {e}", p.file.display()));
            return 1;
        }
    };
    if let Err(problem) = check_image(&image) {
        let name = p.file.display();
        con.say(&match problem {
            ImageProblem::Empty | ImageProblem::NotFirmware => {
                format!("{name} doesn't look like ESP32 firmware (expected bureau.bin from the firmware build)")
            }
            other => format!("{name}: {other}"),
        });
        return 1;
    }
    if !is_signed(&image) {
        con.say("note: this image is not signed. Boards running signed-update firmware refuse it (see docs/SECURITY.md); others accept it.");
    }
    let http = BoardHttp::new(p.host, p.port, creds.clone());
    let version = image_version(&image);
    let ask = AskParams {
        version: version.clone().unwrap_or_default(),
        computer: clip_utf8(p.computer, 31).to_string(),
        force: p.force,
        source: String::new(),
        sha256: Some(sha256_hex(&image)),
    };
    let mut announce = String::new();
    let asked = {
        let mut on_wait = || announce = "waiting for you to tap Allow on the board (60 s)...".to_string();
        let got = ask_board(&http, creds, &ask, p.poll, &mut on_wait, cancel).await;
        got
    };
    if !announce.is_empty() {
        con.say(&announce);
    }
    let grant = match &asked {
        Asked::Allowed(g) => {
            con.say("allowed on the board.");
            g.clone()
        }
        Asked::Unsupported => {
            con.say("note: this board's firmware is from before updates asked for a tap; sending directly.");
            String::new()
        }
        Asked::Unreachable(m) => {
            con.say(&format!(
                "{m}. Nothing was sent or queued: check that it is on and on this network, then run the command again."
            ));
            return 1;
        }
        other => {
            con.say(&format!("update not started: {}", other.problem().unwrap_or_default()));
            return 1;
        }
    };
    con.say(&format!("sending {:.0} KB to {}; the screen shows progress...", image.len() as f64 / 1024.0, http.host()));
    let total = image.len();
    let mut shown = usize::MAX;
    let result = {
        let mut on_progress = |sent: usize| {
            let step = percent(sent, total) / 10 * 10;
            if step != shown {
                shown = step;
                con.progress(&format!("sending... {step}%"));
            }
        };
        post_image(&http, creds, &image, &grant, p.force, ota::UPLOAD_TIMEOUT, &mut on_progress, cancel).await
    };
    match result {
        Upload::Installed(text) => {
            con.say(&text);
            match (p.verify, version) {
                (true, Some(expected)) => {
                    if confirm(p, creds, &expected, con).await { 0 } else { 1 }
                }
                _ => 0,
            }
        }
        Upload::Rejected(m) | Upload::Failed(m) => {
            con.say(&m);
            1
        }
        Upload::Cancelled => {
            con.say("cancelled");
            1
        }
    }
}

/// `bureau check-update`: what GitHub has against what the board runs; installs nothing and
/// opens no connection to the board (the running companion's last report has its version).
pub async fn check_update(
    dir: &Path,
    cfg: &Config,
    get: &dyn Get,
    github_token: &str,
    board_version: Option<&str>,
    con: &mut dyn Console,
) -> i32 {
    let settings = Settings::from_config(cfg);
    let (version, source) = match board_version {
        Some(v) => (Some(v.to_string()), "given"),
        None => {
            let diag = board_info::read(&board_info::diag_path(dir));
            let fw = diag.and_then(|d| d.get("firmware").and_then(|f| f.as_str().map(str::to_string)));
            (fw, "its last report to the companion")
        }
    };
    let out = updates::find(get, &settings.repo, github_token, version.as_deref(), dir).await;
    let (lines, code) = updates::report(&settings.repo, version.as_deref(), source, &out, settings.firmware);
    for line in lines {
        con.say(&line);
    }
    code
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- firmware::'`

Expected: 11 `firmware` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau'
git add companion-rs/crates/bureau-cli/src/firmware.rs companion-rs/crates/bureau-cli/src/main.rs
git commit -m "bureau-cli: bureau update and check-update

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C10: GitHub releases (core)

A port of `releases.py`: `parse_version` (`MAJOR.MINOR.BUILD`, `-pre` below the release, unreadable never newer), `is_newer`, `pick` (the highest published version that carries the asset), the sha from GitHub's `digest`, a sidecar `<asset>.sha256` or a line in the release notes, and the guards on where a request may go (`allowed_start`, `allowed_redirect`, `is_api_url`). The network is behind `trait Get` so the logic is tested with recorded JSON and the real client (C11) is a thin shell. Stricter than Python: URLs with user-info, a port other than 443 or a backslash are refused, and repo names `.` and `..` are rejected.

**Files:**
- Create: `companion-rs/crates/bureau-core/src/releases.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod releases;` (after `pub mod protocol;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/releases.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn versions_read_like_the_python_companion_reads_them() {
        for (text, want) in [
            ("v1.2.3", Some((1, 2, 3, 1))),
            ("V1.2", Some((1, 2, 0, 1))),
            ("1.2.3-rc1", Some((1, 2, 3, 0))),
            ("1.2.3+build.7", Some((1, 2, 3, 1))),
            ("1.2.3-rc.1+x", Some((1, 2, 3, 0))),
            ("  0.3.17 ", Some((0, 3, 17, 1))),
            ("999999.0.1", Some((999999, 0, 1, 1))),
            ("1", None),
            ("1.2.3.4", None),
            ("1.2.3-", None),
            ("1.2.x", None),
            ("1000000.0", None),
            ("v", None),
            ("", None),
            ("latest", None),
            ("1.2.3 beta", None),
        ] {
            assert_eq!(parse_version(text), want, "{text:?}");
        }
    }

    #[test]
    fn newer_means_strictly_and_never_on_a_guess() {
        let n = |a, b| is_newer(Some(a), Some(b));
        assert!(n("v0.3.18", "0.3.17"));
        assert!(n("1.0", "0.9.9"));
        assert!(!n("0.3.17", "0.3.17"));
        assert!(!n("0.3.16", "0.3.17"));
        assert!(!n("1.2.3-rc1", "1.2.3"), "a pre-release is not newer than its release");
        assert!(n("1.2.3", "1.2.3-rc1"));
        assert!(!n("1.2.3-rc2", "1.2.3-rc1"), "equal pre-releases are not newer than each other");
        assert!(!n("junk", "0.1.0") && !n("0.2.0", "junk"));
        assert!(!is_newer(None, Some("0.1.0")) && !is_newer(Some("0.2.0"), None));
    }

    #[test]
    fn only_githubs_own_https_hosts_are_reached() {
        assert!(allowed_start("https://github.com/o/r/releases/download/v1/x.bin"));
        assert!(allowed_start("https://API.github.com/repos/o/r/releases"));
        assert!(allowed_start("https://api.github.com:443/x"));
        for url in [
            "http://github.com/x",
            "https://github.com.evil.example/x",
            "https://evil.example/github.com",
            "https://user@github.com/x",
            "https://github.com@evil.example/x",
            "https://github.com:8443/x",
            "https://github.com\\@evil.example/x",
            "https://objects.githubusercontent.com/x",
            "ftp://github.com/x",
            "github.com/x",
            "",
        ] {
            assert!(!allowed_start(url), "{url}");
        }
        assert!(allowed_redirect("https://objects.githubusercontent.com/x"));
        assert!(allowed_redirect("https://release-assets.githubusercontent.com/x"));
        assert!(!allowed_redirect("https://githubusercontent.com.evil.example/x"));
        assert!(!allowed_redirect("http://objects.githubusercontent.com/x"));
        assert!(is_api_url("https://api.github.com/repos/o/r/releases/assets/1"));
        assert!(!is_api_url("https://github.com/x"));
    }

    const H1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const H2: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    #[test]
    fn a_checksum_line_must_name_the_file() {
        let s = |t: &str, sole| sha_from(t, "bureau.bin", sole);
        assert_eq!(s(&format!("{H1}  bureau.bin"), false), Ok(Some(H1.into())));
        assert_eq!(s(&format!("{H1} *bureau.bin"), false), Ok(Some(H1.into())));
        assert_eq!(s(&format!("bureau.bin: {}", H1.to_uppercase()), false), Ok(Some(H1.into())));
        assert_eq!(s(&format!("{H1}  other.bin"), false), Ok(None));
        assert_eq!(s(&format!("{H1}  mybureau.bin"), false), Ok(None), "part of a longer name");
        assert_eq!(s(&format!("{H1}  bureau.bin.sig"), false), Ok(None));
        assert_eq!(s(H1, false), Ok(None), "a bare hash is about nothing in particular");
        assert_eq!(s(H1, true), Ok(Some(H1.into())));
        assert_eq!(s(&format!("SHA256: {H1}"), true), Ok(Some(H1.into())));
        assert_eq!(s(&format!("sha-256 = {H1}"), true), Ok(Some(H1.into())));
        assert_eq!(s(&format!("{H1}0"), true), Ok(None), "65 digits is not a SHA-256");
        assert_eq!(s("no hashes here", true), Ok(None));
        assert_eq!(s(&format!("{H1}  bureau.bin\n{H1}  bureau.bin"), false), Ok(Some(H1.into())));
        assert!(s(&format!("{H1}  bureau.bin\n{H2}  bureau.bin"), false).is_err(), "two different answers");
    }

    #[test]
    fn a_checksum_file_is_read_in_every_common_shape() {
        for text in [
            format!("{H1}  bureau.bin\n"),
            format!("{H1} *bureau.bin"),
            format!("SHA256 (bureau.bin) = {H1}"),
            format!("sha-256(bureau.bin)={H1}"),
            format!("bureau.bin : {H1}"),
            format!("sha256: {H1}"),
            format!("{H1}\n"),
            format!("\n{H1}  Bureau.BIN\r\n"),
        ] {
            assert_eq!(sidecar_sha(&text, "bureau.bin").as_deref(), Ok(H1), "{text:?}");
        }
        assert!(sidecar_sha("nothing", "bureau.bin").is_err());
        assert!(sidecar_sha(&format!("{H1}  other.bin"), "bureau.bin").is_err());
        assert!(sidecar_sha(&format!("{H1}  bureau.bin\n{H2}"), "bureau.bin").is_err(), "conflict");
    }

    fn asset(name: &str, size: u64) -> Value {
        json!({
            "name": name,
            "size": size,
            "browser_download_url": format!("https://github.com/o/r/releases/download/v1/{name}"),
            "url": format!("https://api.github.com/repos/o/r/releases/assets/{}", name.len()),
        })
    }

    fn release(tag: &str, assets: Vec<Value>) -> Value {
        json!({"tag_name": tag, "draft": false, "prerelease": false, "assets": assets, "html_url": format!("https://github.com/o/r/releases/tag/{tag}")})
    }

    fn is_bin(name: &str) -> bool {
        name == "bureau.bin"
    }

    #[test]
    fn a_release_is_read_with_the_digest_github_gives() {
        let mut a = asset("bureau.bin", 1000);
        a["digest"] = json!(format!("sha256:{}", H1.to_uppercase()));
        let (rel, sidecars) = parse_release(&release("v0.3.18", vec![a]), &is_bin, "bureau.bin").unwrap();
        assert_eq!((rel.tag.as_str(), rel.version.as_str(), rel.size), ("v0.3.18", "0.3.18", 1000));
        assert_eq!(rel.sha256.as_deref(), Some(H1));
        assert_eq!(rel.api_url, "https://api.github.com/repos/o/r/releases/assets/10");
        assert_eq!(rel.page, "https://github.com/o/r/releases/tag/v0.3.18");
        assert!(sidecars.is_empty());
    }

    #[test]
    fn a_digest_that_is_not_a_sha256_is_refused() {
        for d in [json!("md5:abcd"), json!("sha256:xyz"), json!(5), json!(format!("sha256:{H1}0"))] {
            let mut a = asset("bureau.bin", 10);
            a["digest"] = d;
            let e = parse_release(&release("v1.0.0", vec![a]), &is_bin, "bureau.bin").unwrap_err();
            assert!(matches!(e, ReleaseError::Bad(_)), "{e:?}");
        }
        let mut a = asset("bureau.bin", 10);
        a["digest"] = json!("");
        assert!(parse_release(&release("v1.0.0", vec![a]), &is_bin, "x").unwrap().0.sha256.is_none());
    }

    #[test]
    fn without_a_digest_the_sidecar_is_fetched_then_the_notes_are_read() {
        let r = release("v1.0.0", vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)]);
        let (rel, sidecars) = parse_release(&r, &is_bin, "bureau.bin").unwrap();
        assert!(rel.sha256.is_none());
        assert_eq!(sidecars.len(), 1);
        assert!(sidecars[0].0.ends_with("bureau.sha256"));
        let mut notes = release("v1.0.0", vec![asset("bureau.bin", 10)]);
        notes["body"] = json!(format!("Changes\n{H1}  bureau.bin\n"));
        assert_eq!(parse_release(&notes, &is_bin, "x").unwrap().0.sha256.as_deref(), Some(H1));
        // Notes of a release with other files can only speak for this one by naming it.
        let mut many = release("v1.0.0", vec![asset("bureau.bin", 10), asset("other.zip", 3)]);
        many["body"] = json!(H1);
        assert!(parse_release(&many, &is_bin, "x").unwrap().0.sha256.is_none());
        let mut sole = release("v1.0.0", vec![asset("bureau.bin", 10)]);
        sole["body"] = json!(H1);
        assert_eq!(parse_release(&sole, &is_bin, "x").unwrap().0.sha256.as_deref(), Some(H1));
    }

    #[test]
    fn a_release_that_cannot_be_used_says_why() {
        let none = |r: Value| parse_release(&r, &is_bin, "bureau.bin").unwrap_err();
        assert!(matches!(none(release("v1.0.0", vec![asset("x.zip", 1)])), ReleaseError::NoRelease(m) if m.contains("no bureau.bin")));
        let mut draft = release("v1.0.0", vec![asset("bureau.bin", 1)]);
        draft["draft"] = json!(true);
        assert!(matches!(none(draft), ReleaseError::NoRelease(_)));
        let mut pre = release("v1.0.0", vec![asset("bureau.bin", 1)]);
        pre["prerelease"] = json!(true);
        assert!(matches!(none(pre), ReleaseError::NoRelease(_)));
        assert!(matches!(none(release("nightly", vec![asset("bureau.bin", 1)])), ReleaseError::Bad(m) if m.contains("isn't a version")));
        let mut off = asset("bureau.bin", 1);
        off["browser_download_url"] = json!("https://evil.example/bureau.bin");
        assert!(matches!(none(release("v1.0.0", vec![off])), ReleaseError::Bad(m) if m.contains("isn't on GitHub")));
        assert!(matches!(none(json!([])), ReleaseError::Bad(_)));
    }

    #[test]
    fn the_highest_version_wins_whatever_the_order() {
        let list = json!([
            release("v0.3.17", vec![asset("bureau.bin", 1)]),
            release("v0.3.19", vec![asset("Bureau-Setup-0.3.19.exe", 1)]),
            release("v0.3.18", vec![asset("bureau.bin", 1)]),
            {"tag_name": "v9.9.9", "prerelease": true, "assets": [asset("bureau.bin", 1)]},
            {"tag_name": "v8.8.8", "draft": true, "assets": [asset("bureau.bin", 1)]},
        ]);
        assert_eq!(text_of(pick(&list, &is_bin, "bureau.bin").unwrap(), "tag_name"), "v0.3.18");
        let only_junk = json!([release("nightly", vec![asset("bureau.bin", 1)])]);
        assert!(matches!(pick(&only_junk, &is_bin, "x"), Err(ReleaseError::Bad(_))));
        let nothing = json!([release("v1.0.0", vec![asset("x.zip", 1)])]);
        assert!(matches!(pick(&nothing, &is_bin, "x"), Err(ReleaseError::NoRelease(_))));
        assert!(matches!(pick(&json!([]), &is_bin, "x"), Err(ReleaseError::NoRelease(_))));
        assert!(matches!(pick(&json!({}), &is_bin, "x"), Err(ReleaseError::Bad(_))));
    }

    /// What a test GitHub says: url -> body or status, and every call made.
    #[derive(Default)]
    struct Fake {
        answers: HashMap<String, Result<Vec<u8>, GetError>>,
        calls: Mutex<Vec<(String, Vec<(String, String)>, usize)>>,
    }

    impl Fake {
        fn with(mut self, url: &str, body: Result<Vec<u8>, GetError>) -> Self {
            self.answers.insert(url.to_string(), body);
            self
        }
    }

    impl Get for Fake {
        fn get<'a>(&'a self, url: &'a str, headers: &'a [(&'a str, String)], max_bytes: usize, _t: Duration) -> Fetched<'a> {
            self.calls.lock().unwrap().push((url.to_string(), headers.iter().map(|(n, v)| (n.to_string(), v.clone())).collect(), max_bytes));
            let answer = self.answers.get(url).cloned().unwrap_or(Err(GetError::Status(404)));
            Box::pin(async move { answer })
        }
    }

    const LIST: &str = "https://api.github.com/repos/o/r/releases?per_page=30";

    fn listing(releases: Vec<Value>) -> Result<Vec<u8>, GetError> {
        Ok(serde_json::to_vec(&releases).unwrap())
    }

    #[tokio::test]
    async fn the_latest_release_is_asked_for_with_the_token_to_the_api_only() {
        let mut a = asset("bureau.bin", 10);
        a["digest"] = json!(format!("sha256:{H1}"));
        let fake = Fake::default().with(LIST, listing(vec![release("v0.3.18", vec![a])]));
        let rel = latest(&fake, "o/r", "ghp_secret", &is_bin, "bureau.bin").await.unwrap();
        assert_eq!(rel.tag, "v0.3.18");
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (url, headers, max) = &calls[0];
        assert_eq!(url, LIST);
        assert_eq!(*max, MAX_LIST_BYTES);
        assert!(headers.contains(&("Authorization".into(), "Bearer ghp_secret".into())));
        assert!(headers.contains(&("X-GitHub-Api-Version".into(), "2022-11-28".into())));
    }

    #[tokio::test]
    async fn no_token_means_no_authorization_header() {
        let fake = Fake::default().with(LIST, listing(vec![]));
        let _ = latest(&fake, "o/r", "", &is_bin, "x").await;
        assert!(!fake.calls.lock().unwrap()[0].1.iter().any(|(n, _)| n == "Authorization"));
    }

    #[tokio::test]
    async fn a_repository_without_releases_is_not_an_error_to_report_loudly() {
        let fake = Fake::default().with(LIST, Err(GetError::Status(404)));
        assert!(matches!(latest(&fake, "o/r", "", &is_bin, "x").await, Err(ReleaseError::NoRelease(_))));
        let fake = Fake::default().with(LIST, listing(vec![]));
        assert!(matches!(latest(&fake, "o/r", "", &is_bin, "x").await, Err(ReleaseError::NoRelease(_))));
        let fake = Fake::default().with(LIST, Err(GetError::Status(500)));
        assert!(matches!(latest(&fake, "o/r", "", &is_bin, "x").await, Err(ReleaseError::Bad(m)) if m.contains("500")));
        let fake = Fake::default().with(LIST, Ok(b"<html>".to_vec()));
        assert!(matches!(latest(&fake, "o/r", "", &is_bin, "x").await, Err(ReleaseError::Bad(m)) if m.contains("JSON")));
    }

    #[tokio::test]
    async fn a_repo_that_is_not_owner_slash_name_is_refused_before_any_request() {
        let fake = Fake::default();
        for repo in ["", "o", "o/r/x", "o r/x", "../x", "o/r?x=1", "o/"] {
            assert!(matches!(latest(&fake, repo, "", &is_bin, "x").await, Err(ReleaseError::Bad(_))), "{repo:?}");
        }
        assert!(fake.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_sidecar_checksum_is_fetched_and_checked_against_the_digest() {
        let r = release("v1.0.0", vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)]);
        let side = "https://github.com/o/r/releases/download/v1/bureau.sha256";
        let fake = Fake::default().with(LIST, listing(vec![r])).with(side, Ok(format!("{H1}  bureau.bin\n").into_bytes()));
        let rel = latest(&fake, "o/r", "", &is_bin, "bureau.bin").await.unwrap();
        assert_eq!(rel.sha256.as_deref(), Some(H1));
        // With a token the sidecar goes through the API, like the file itself.
        let fake = Fake::default()
            .with(LIST, listing(vec![release("v1.0.0", vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)])]))
            .with("https://api.github.com/repos/o/r/releases/assets/13", Ok(H1.as_bytes().to_vec()));
        let rel = latest(&fake, "o/r", "tok", &is_bin, "bureau.bin").await.unwrap();
        assert_eq!(rel.sha256.as_deref(), Some(H1));
        let calls = fake.calls.lock().unwrap();
        assert!(calls[1].1.contains(&("Accept".into(), "application/octet-stream".into())));
        // A sidecar that can't be read is an error, not a missing checksum.
        let fake = Fake::default().with(LIST, listing(vec![release("v1.0.0", vec![asset("bureau.bin", 10), asset("bureau.sha256", 5)])]));
        assert!(latest(&fake, "o/r", "", &is_bin, "bureau.bin").await.is_err());
    }

    fn rel_for(data: &[u8]) -> Release {
        Release {
            tag: "v1.0.0".into(),
            version: "1.0.0".into(),
            name: "bureau.bin".into(),
            url: "https://github.com/o/r/releases/download/v1/bureau.bin".into(),
            size: data.len() as u64,
            sha256: Some(crate::ota::sha256_hex(data)),
            api_url: "https://api.github.com/repos/o/r/releases/assets/9".into(),
            page: String::new(),
        }
    }

    #[tokio::test]
    async fn a_download_is_checked_for_size_and_hash() {
        let data = b"firmware bytes".to_vec();
        let rel = rel_for(&data);
        let ok = Fake::default().with(&rel.url, Ok(data.clone()));
        assert_eq!(download(&ok, &rel, "", 1 << 20, Duration::from_secs(5)).await.unwrap(), data);
        assert_eq!(ok.calls.lock().unwrap()[0].2, data.len() + 4096, "capped at the published size plus slack");
        for wrong in [b"firmware byte".to_vec(), b"firmware bytez".to_vec(), vec![b'x'; 5000]] {
            let fake = Fake::default().with(&rel.url, Ok(wrong));
            assert!(matches!(download(&fake, &rel, "", 1 << 20, Duration::from_secs(5)).await, Err(ReleaseError::Bad(_))));
        }
        let mut nosha = rel.clone();
        nosha.sha256 = None;
        let same_size = Fake::default().with(&nosha.url, Ok(b"FIRMWARE BYTES".to_vec()));
        assert!(download(&same_size, &nosha, "", 1 << 20, Duration::from_secs(5)).await.is_ok(), "no hash known: size alone");
    }

    #[tokio::test]
    async fn with_a_token_the_file_comes_through_the_api() {
        let data = b"firmware bytes".to_vec();
        let rel = rel_for(&data);
        let fake = Fake::default().with(&rel.api_url, Ok(data.clone()));
        download(&fake, &rel, "tok", 1 << 20, Duration::from_secs(5)).await.unwrap();
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls[0].0, rel.api_url);
        assert!(calls[0].1.contains(&("Authorization".into(), "Bearer tok".into())));
    }

    #[tokio::test]
    async fn the_cap_is_the_callers_when_it_is_smaller() {
        let data = vec![7u8; 100];
        let rel = rel_for(&data);
        let fake = Fake::default().with(&rel.url, Ok(data));
        let _ = download(&fake, &rel, "", 50, Duration::from_secs(5)).await;
        assert_eq!(fake.calls.lock().unwrap()[0].2, 50);
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- releases::'`

Expected: compile errors (`unresolved module releases`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/releases.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! GitHub Releases, one way (releases.py): what the firmware check and the companion's own
//! update both do before they diverge. No network here: `Get` is the one door, and
//! `bureau-cli`'s `github_http.rs` is what stands behind it.
//!
//! The rules, in one place:
//!
//! - Which release. Firmware and companion releases share one repository, so each reader looks
//!   at the newest `PER_PAGE` releases and takes the highest version among those that are
//!   published (not a draft, not a pre-release) and carry its file.
//! - Hosts. The first request goes to github.com or api.github.com over https. A redirect may
//!   also go to `*.githubusercontent.com`, still https only (that guard is `Get`'s to keep:
//!   `allowed_redirect`).
//! - The token (a parameter; nothing here looks one up) is sent to api.github.com only. With
//!   one, a file is read through the API (`Accept: application/octet-stream`), which is what
//!   works in a private repository; without, the public download link.
//! - Size: a download is capped at the published size (+4 KB) and must come to exactly it.
//! - SHA-256: from the asset's `digest`, else `<asset>.sha256` next to it, else the release
//!   notes. When one is known the file must match.
//! - Versions: `v1.2.3`, `1.2`, `1.2.3-rc1`, `1.2.3+build` read; a `-suffix` sorts below the same
//!   number without it; anything else is unreadable, and an unreadable version is never newer.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde_json::Value;

use crate::text::printable;

pub const API: &str = "https://api.github.com";
pub const API_HOST: &str = "api.github.com";
const START_HOSTS: [&str; 2] = ["github.com", API_HOST];
const FILE_HOST_SUFFIX: &str = ".githubusercontent.com";
pub const MAX_API_BYTES: usize = 1 << 20;
pub const MAX_LIST_BYTES: usize = 4 << 20;
pub const PER_PAGE: usize = 30;
pub const MAX_SMALL_BYTES: usize = 4096;
const SLACK_BYTES: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseError {
    /// The repository has no release yet, or none with the wanted file.
    #[error("{0}")]
    NoRelease(String),
    /// GitHub's answer, or a file from it, can't be used (the text says why).
    #[error("{0}")]
    Bad(String),
}

fn bad<T>(text: impl Into<String>) -> Result<T, ReleaseError> {
    Err(ReleaseError::Bad(text.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// The tag without its `v`.
    pub version: String,
    /// The wanted file.
    pub name: String,
    /// Its public download address.
    pub url: String,
    /// 0 when GitHub gave none.
    pub size: u64,
    /// Lower-case hex; None when the release gives none.
    pub sha256: Option<String>,
    /// The file through the API: what a token can read in a private repository.
    pub api_url: String,
    /// The release's web page.
    pub page: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GetError {
    #[error("GitHub answered {0}")]
    Status(u16),
    #[error("{0}")]
    Failed(String),
}

pub type Fetched<'a> = Pin<Box<dyn Future<Output = Result<Vec<u8>, GetError>> + Send + 'a>>;

/// A GET to GitHub: https only, GitHub's hosts only, size capped, TLS verified, bounded by one
/// deadline across redirects and body reads, the token dropped on any host but api.github.com.
pub trait Get: Send + Sync {
    fn get<'a>(&'a self, url: &'a str, headers: &'a [(&'a str, String)], max_bytes: usize, timeout: Duration) -> Fetched<'a>;
}

// ---- versions -----------------------------------------------------------------------------

/// (major, minor, patch, 1) for a release, (..., 0) for a pre-release (`-rc1`), None when it
/// isn't numbers and dots. `1.2` is 1.2.0. Tuples compare as versions do.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32, u8)> {
    let t = text.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    let number = |s: &str| -> Option<(u32, usize)> {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (1..=6).contains(&n).then(|| (s[..n].parse().unwrap_or(0), n))
    };
    let (major, n) = number(t)?;
    let rest = t[n..].strip_prefix('.')?;
    let (minor, n) = number(rest)?;
    let mut rest = &rest[n..];
    let mut patch = 0;
    if let Some(after) = rest.strip_prefix('.') {
        let (p, n) = number(after)?;
        patch = p;
        rest = &after[n..];
    }
    let mut pre = false;
    if let Some(after) = rest.strip_prefix('-') {
        let n = after.bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'-').count();
        if n == 0 {
            return None;
        }
        pre = true;
        rest = &after[n..];
    }
    if let Some(after) = rest.strip_prefix('+') {
        if !after.bytes().all(|b| b.is_ascii_alphanumeric() || b".+_-".contains(&b)) {
            return None;
        }
        rest = "";
    }
    rest.is_empty().then_some((major, minor, patch, u8::from(!pre)))
}

/// Strictly newer. An unreadable version is never newer (nothing is offered on a guess).
pub fn is_newer(candidate: Option<&str>, current: Option<&str>) -> bool {
    match (candidate.and_then(parse_version), current.and_then(parse_version)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

// ---- hosts --------------------------------------------------------------------------------

/// (scheme, host) of an absolute URL; empty strings when it isn't one. A user name, a backslash
/// or a port other than 443 makes it unusable here (stricter than the Python companion).
fn scheme_host(url: &str) -> (String, String) {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Default::default();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains(['@', '\\']) || url.contains(['\\', ' ']) {
        return Default::default();
    }
    let host = match authority.rsplit_once(':') {
        Some((h, "443")) => h,
        Some(_) => return Default::default(),
        None => authority,
    };
    (scheme.to_ascii_lowercase(), host.to_ascii_lowercase())
}

pub fn allowed_start(url: &str) -> bool {
    let (scheme, host) = scheme_host(url);
    scheme == "https" && START_HOSTS.contains(&host.as_str())
}

pub fn allowed_redirect(url: &str) -> bool {
    let (scheme, host) = scheme_host(url);
    scheme == "https" && (START_HOSTS.contains(&host.as_str()) || host.ends_with(FILE_HOST_SUFFIX))
}

pub fn is_api_url(url: &str) -> bool {
    scheme_host(url) == ("https".to_string(), API_HOST.to_string())
}

// ---- checksums ----------------------------------------------------------------------------

fn is_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b.to_ascii_lowercase())
}

fn hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(is_hex)
}

/// Every run of exactly 64 hex digits in `line`.
fn hashes_in(line: &str) -> Vec<String> {
    let b = line.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if is_hex(b[i]) {
            let end = i + b[i..].iter().take_while(|c| is_hex(**c)).count();
            if end - i == 64 {
                out.push(line[i..end].to_ascii_lowercase());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-'
}

/// `name` on its own in `line`: not part of a longer name either side.
fn names_file(line: &str, name: &str) -> bool {
    let (l, n) = (line.to_ascii_lowercase(), name.to_ascii_lowercase());
    let mut from = 0;
    while let Some(at) = l[from..].find(&n) {
        let (start, end) = (from + at, from + at + n.len());
        let before = start == 0 || !word_char(l.as_bytes()[start - 1]);
        let after = end == l.len() || !word_char(l.as_bytes()[end]);
        if before && after {
            return true;
        }
        from = start + 1;
    }
    false
}

/// `sha256:`, `sha-256 =` ... then spaces: the label some checksum lines carry.
fn strip_label(line: &str) -> &str {
    let l = line.to_ascii_lowercase();
    let Some(rest) = l.strip_prefix("sha") else { return line };
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let Some(rest) = rest.strip_prefix("256") else { return line };
    let rest = rest.trim_start();
    match rest.strip_prefix([':', '=']) {
        Some(after) => line[line.len() - after.len()..].trim_start(),
        None => line,
    }
}

/// A SHA-256 out of a checksum file or release notes. A line counts when it has a 64-digit hex
/// and names the file (`<hex>  bureau.bin`, `bureau.bin: <hex>`). With `sole` (the text can only
/// be about this file) a line that is just the hex, or `sha256: <hex>`, counts too.
pub fn sha_from(text: &str, name: &str, sole: bool) -> Result<Option<String>, ReleaseError> {
    let mut found: Vec<String> = Vec::new();
    for line in text.lines() {
        if names_file(line, name) {
            found.extend(hashes_in(line));
        } else if sole {
            let t = strip_label(line.trim());
            if hex64(t) {
                found.push(t.to_ascii_lowercase());
            }
        }
    }
    found.sort();
    found.dedup();
    match found.len() {
        0 => Ok(None),
        1 => Ok(found.pop()),
        _ => bad("conflicting release checksums"),
    }
}

/// One line of a `.sha256` file: GNU (`<hex>  *name`), BSD (`SHA256 (name) = <hex>`),
/// `name: <hex>`, or the bare hex (with its label).
fn sidecar_line(line: &str, name: &str) -> Option<String> {
    let t = line.trim();
    let lower = t.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    // GNU: <hex> whitespace [*]name
    if t.len() > 64 && hex64(&t[..64]) {
        let rest = t[64..].trim_start();
        if rest.len() < t.len() - 64 && rest.strip_prefix('*').unwrap_or(rest).eq_ignore_ascii_case(name) {
            return Some(lower[..64].into());
        }
    }
    // BSD: sha-?256 \s* ( name ) \s* = \s* <hex>
    if let Some(rest) = lower.strip_prefix("sha") {
        let rest = rest.strip_prefix('-').unwrap_or(rest);
        if let Some(rest) = rest.strip_prefix("256") {
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix('(').and_then(|r| r.strip_prefix(n.as_str())).and_then(|r| r.strip_prefix(')')) {
                if let Some(h) = rest.trim_start().strip_prefix('=') {
                    if hex64(h.trim_start()) {
                        return Some(h.trim_start().into());
                    }
                }
            }
        }
    }
    // name : <hex>
    if let Some(rest) = lower.strip_prefix(n.as_str()) {
        if let Some(h) = rest.trim_start().strip_prefix(':') {
            if hex64(h.trim_start()) {
                return Some(h.trim_start().into());
            }
        }
    }
    // bare, with or without a label
    let bare = strip_label(t);
    hex64(bare).then(|| bare.to_ascii_lowercase())
}

fn sidecar_sha(text: &str, name: &str) -> Result<String, ReleaseError> {
    let mut found: Vec<String> = text.lines().filter_map(|l| sidecar_line(l, name)).collect();
    found.sort();
    found.dedup();
    match found.len() {
        0 => bad("release checksum file has no valid SHA-256 for this asset"),
        1 => Ok(found.remove(0)),
        _ => bad("conflicting release checksums"),
    }
}

// ---- reading a release --------------------------------------------------------------------

fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn api_asset(asset: &Value) -> String {
    let u = text_of(asset, "url");
    if is_api_url(u) { u.to_string() } else { String::new() }
}

/// Python's truthiness, which is what `obj.get("draft") or obj.get("prerelease")` used.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn is_published(obj: &Value) -> bool {
    !["draft", "prerelease"].iter().any(|k| obj.get(*k).is_some_and(truthy))
}

fn assets_of(obj: &Value) -> Vec<&Value> {
    obj.get("assets")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter(|x| x.is_object()).collect())
        .unwrap_or_default()
}

/// The release and any checksum assets still to be fetched (public url, api url).
pub fn parse_release(
    obj: &Value,
    pick_asset: &dyn Fn(&str) -> bool,
    want: &str,
) -> Result<(Release, Vec<(String, String)>), ReleaseError> {
    if !obj.is_object() {
        return bad("GitHub's answer wasn't a release");
    }
    let tag = text_of(obj, "tag_name");
    if parse_version(tag).is_none() {
        return bad(format!("release tag {:?} isn't a version (v1.2.3)", printable(tag, 40)));
    }
    if !is_published(obj) {
        return Err(ReleaseError::NoRelease(format!("release {} is a draft or pre-release", printable(tag, 40))));
    }
    let assets = assets_of(obj);
    let Some(asset) = assets.iter().find(|a| pick_asset(text_of(a, "name"))) else {
        return Err(ReleaseError::NoRelease(format!("release {} has no {want} attached", printable(tag, 40))));
    };
    let name = text_of(asset, "name").to_string();
    let url = text_of(asset, "browser_download_url");
    if !allowed_start(url) {
        return bad(format!("release {}'s {} isn't on GitHub", printable(tag, 40), printable(&name, 60)));
    }
    let size = asset.get("size").and_then(Value::as_u64).unwrap_or(0);
    let mut sha = None;
    match asset.get("digest") {
        None | Some(Value::Null) => {}
        Some(Value::String(d)) if d.is_empty() => {}
        Some(Value::String(d)) if d.to_ascii_lowercase().starts_with("sha256:") && hex64(&d[7..]) => {
            sha = Some(d[7..].to_ascii_lowercase());
        }
        Some(_) => return bad("invalid release asset digest"),
    }
    let mut sidecars = Vec::new();
    if sha.is_none() {
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        let wanted = [format!("{name}.sha256").to_lowercase(), format!("{stem}.sha256").to_lowercase()];
        for a in &assets {
            if wanted.contains(&text_of(a, "name").to_lowercase()) {
                let u = text_of(a, "browser_download_url");
                if !allowed_start(u) {
                    return bad("release checksum file isn't on GitHub");
                }
                sidecars.push((u.to_string(), api_asset(a)));
            }
        }
    }
    if sha.is_none() && sidecars.is_empty() {
        if let Some(body) = obj.get("body").and_then(Value::as_str) {
            let others = assets
                .iter()
                .filter(|a| text_of(a, "name") != name && !text_of(a, "name").to_lowercase().ends_with(".sha256"))
                .count();
            sha = sha_from(body, &name, others == 0)?;
        }
    }
    let release = Release {
        tag: tag.to_string(),
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        name,
        url: url.to_string(),
        size,
        sha256: sha,
        api_url: api_asset(asset),
        page: text_of(obj, "html_url").to_string(),
    };
    Ok((release, sidecars))
}

/// The newest published release in `listing` with a file `pick_asset` says yes to: highest
/// version first, the list's own order (newest first) between equal ones.
fn pick<'a>(listing: &'a Value, pick_asset: &dyn Fn(&str) -> bool, want: &str) -> Result<&'a Value, ReleaseError> {
    let Some(list) = listing.as_array() else {
        return bad("GitHub's answer wasn't a list of releases");
    };
    if list.is_empty() {
        return Err(ReleaseError::NoRelease("no releases yet".into()));
    }
    let mut best: Option<((u32, u32, u32, u8), &Value)> = None;
    let mut unreadable: Option<&str> = None;
    for obj in list {
        if !obj.is_object() || !is_published(obj) {
            continue;
        }
        if !assets_of(obj).iter().any(|a| pick_asset(text_of(a, "name"))) {
            continue;
        }
        match parse_version(text_of(obj, "tag_name")) {
            None => {
                unreadable.get_or_insert(text_of(obj, "tag_name"));
            }
            Some(key) if best.is_none_or(|(k, _)| key > k) => best = Some((key, obj)),
            Some(_) => {}
        }
    }
    if let Some((_, obj)) = best {
        return Ok(obj);
    }
    if let Some(tag) = unreadable {
        return bad(format!("release tag {:?} isn't a version (v1.2.3)", printable(tag, 40)));
    }
    Err(ReleaseError::NoRelease(format!("no published release has {want} attached")))
}

fn repo_ok(repo: &str) -> bool {
    let part = |s: &str| s != "." && s != ".." && (1..=100).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    repo.split_once('/').is_some_and(|(a, b)| part(a) && part(b))
}

async fn file_get(get: &dyn Get, public: &str, api: &str, token: &str, max: usize, timeout: Duration) -> Result<Vec<u8>, GetError> {
    if !token.is_empty() && !api.is_empty() {
        let headers = [("Accept", "application/octet-stream".to_string()), ("Authorization", format!("Bearer {token}"))];
        return get.get(api, &headers, max, timeout).await;
    }
    get.get(public, &[], max, timeout).await
}

const GET_TIMEOUT: Duration = Duration::from_secs(30);

/// The newest published release with the one file `pick_asset(name)` says yes to, out of the
/// repository's newest `PER_PAGE` releases.
pub async fn latest(
    get: &dyn Get,
    repo: &str,
    token: &str,
    pick_asset: &dyn Fn(&str) -> bool,
    want: &str,
) -> Result<Release, ReleaseError> {
    if !repo_ok(repo) {
        return bad(format!("[updates] repo must be owner/name, not {:?}", printable(repo, 60)));
    }
    let mut headers = vec![
        ("Accept", "application/vnd.github+json".to_string()),
        ("X-GitHub-Api-Version", "2022-11-28".to_string()),
    ];
    if !token.is_empty() {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    let url = format!("{API}/repos/{repo}/releases?per_page={PER_PAGE}");
    let body = match get.get(&url, &headers, MAX_LIST_BYTES, GET_TIMEOUT).await {
        Ok(b) => b,
        Err(GetError::Status(404)) => return Err(ReleaseError::NoRelease("no releases yet".into())),
        Err(e) => return bad(e.to_string()),
    };
    let Ok(listing) = serde_json::from_slice::<Value>(&body) else {
        return bad("GitHub's answer wasn't JSON");
    };
    let (mut release, sidecars) = parse_release(pick(&listing, pick_asset, want)?, pick_asset, want)?;
    for (public, api) in sidecars {
        let body = file_get(get, &public, &api, token, MAX_SMALL_BYTES, GET_TIMEOUT)
            .await
            .map_err(|_| ReleaseError::Bad("couldn't read the release checksum file".into()))?;
        if body.len() > MAX_SMALL_BYTES {
            return bad("release checksum file is too large");
        }
        let text = String::from_utf8(body).map_err(|_| ReleaseError::Bad("couldn't read the release checksum file".into()))?;
        let sha = sidecar_sha(text.trim_start_matches('\u{feff}'), &release.name)?;
        if release.sha256.as_ref().is_some_and(|s| *s != sha) {
            return bad("conflicting release checksums");
        }
        release.sha256 = Some(sha);
    }
    Ok(release)
}

/// The release's file, checked: size cap (`max_bytes`, or the published size when smaller), the
/// published size exactly, and its SHA-256 when one is known.
pub async fn download(get: &dyn Get, rel: &Release, token: &str, max_bytes: usize, timeout: Duration) -> Result<Vec<u8>, ReleaseError> {
    let cap = if rel.size > 0 { max_bytes.min((rel.size + SLACK_BYTES) as usize) } else { max_bytes };
    let data = file_get(get, &rel.url, &rel.api_url, token, cap, timeout)
        .await
        .map_err(|e| ReleaseError::Bad(e.to_string()))?;
    if data.len() > cap {
        return bad(format!("{} exceeds the download limit", rel.name));
    }
    if rel.size > 0 && data.len() as u64 != rel.size {
        return bad(format!("{} came to {} bytes, GitHub says {}", rel.name, data.len(), rel.size));
    }
    if let Some(want) = &rel.sha256 {
        if crate::ota::sha256_hex(&data) != *want {
            return bad(format!("{} doesn't match the release's SHA-256: not installed", rel.name));
        }
    }
    Ok(data)
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- releases::'`

Expected: 18 `releases` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/releases.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: GitHub releases client logic

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C11: GitHub over reqwest

The one door to GitHub. Unlike the board, GitHub is on the internet, so the system proxy is honoured; what is held the same: https only, GitHub's hosts only (also after a redirect, at most 5 hops), TLS verified against the system roots, the reply capped in bytes (also when there is no `Content-Length`), one deadline for the whole exchange, the token sent to `api.github.com` only and dropped on any redirect, and error texts that carry no URL. reqwest is built without a bundled TLS provider; the program installs `ring`.

**Files:**
- Create: `companion-rs/crates/bureau-cli/src/github_http.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-cli/src/main.rs` add the line `mod github_http;` after `mod doctor;` (order does not matter, rustfmt does not reorder `mod` lines).

In `companion-rs/crates/bureau-cli/Cargo.toml` add under `[dependencies]`:

```toml
reqwest = { version = "0.13.5", default-features = false, features = ["rustls-no-provider", "system-proxy"] }
rustls = { version = "0.23.47", default-features = false, features = ["ring", "std", "tls12"] }
```

Create `companion-rs/crates/bureau-cli/src/github_http.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A server that answers every request with `reply` (raw bytes) and records each request head.
    async fn serve(reply: Vec<u8>) -> (u16, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = heads.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let (reply, log) = (reply.clone(), log.clone());
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = s.read(&mut buf).await.unwrap_or(0);
                    log.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).into_owned());
                    let _ = s.write_all(&reply).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        (port, heads)
    }

    fn http(status: &str, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).into_bytes()
    }

    fn client() -> reqwest::Client {
        GithubHttp::new().client
    }

    #[tokio::test]
    async fn a_reply_comes_back_whole_with_our_headers() {
        let (port, heads) = serve(http("200 OK", "hello")).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let got = fetch(&client(), &url, &[("Accept", "text/plain".into())], 100, Duration::from_secs(5)).await;
        assert_eq!(got, Ok(b"hello".to_vec()));
        let head = heads.lock().unwrap()[0].to_ascii_lowercase();
        assert!(head.contains("accept: text/plain") && head.contains(&format!("user-agent: bureau/{}", env!("CARGO_PKG_VERSION"))), "{head}");
    }

    #[tokio::test]
    async fn statuses_and_oversized_replies_are_errors() {
        let (port, _) = serve(http("404 Not Found", "")).await;
        let url = format!("http://127.0.0.1:{port}/x");
        assert_eq!(fetch(&client(), &url, &[], 100, Duration::from_secs(5)).await, Err(GetError::Status(404)));
        let (port, _) = serve(http("200 OK", &"x".repeat(5000))).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&client(), &url, &[], 1024, Duration::from_secs(5)).await.unwrap_err();
        assert!(matches!(&e, GetError::Failed(m) if m.contains("over 1 KB")), "{e:?}");
        // No Content-Length: the cap still holds while reading.
        let raw = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{}", "y".repeat(5000)).into_bytes();
        let (port, _) = serve(raw).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&client(), &url, &[], 1024, Duration::from_secs(5)).await.unwrap_err();
        assert!(matches!(&e, GetError::Failed(m) if m.contains("over 1 KB")), "{e:?}");
    }

    #[tokio::test]
    async fn a_body_that_stops_short_is_an_error_not_a_smaller_file() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nonly a little".to_vec();
        let (port, _) = serve(raw).await;
        let url = format!("http://127.0.0.1:{port}/x");
        let e = fetch(&client(), &url, &[], 1000, Duration::from_secs(5)).await.unwrap_err();
        assert!(matches!(e, GetError::Failed(_)), "{e:?}");
    }

    #[tokio::test]
    async fn one_deadline_covers_a_server_that_never_finishes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc").await;
            std::future::pending::<()>().await;
        });
        let url = format!("http://127.0.0.1:{port}/x");
        let started = std::time::Instant::now();
        let e = fetch(&client(), &url, &[], 1000, Duration::from_millis(300)).await.unwrap_err();
        assert_eq!(e, GetError::Failed("GitHub timed out".into()));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn only_githubs_https_hosts_are_ever_asked() {
        let g = GithubHttp::new();
        for url in ["http://api.github.com/x", "https://example.com/x", "https://github.com.evil.example/x", "http://127.0.0.1:1/x"] {
            let e = g.get(url, &[], 10, Duration::from_secs(1)).await.unwrap_err();
            assert!(matches!(&e, GetError::Failed(m) if m.contains("not GitHub")), "{url}: {e:?}");
        }
    }

    #[test]
    fn redirects_stay_on_githubs_hosts_and_are_few() {
        let ok = |u: &str, hops| redirect_allowed(&reqwest::Url::parse(u).unwrap(), hops);
        assert!(ok("https://objects.githubusercontent.com/x", 1));
        assert!(ok("https://github.com/x", 5));
        assert!(!ok("https://github.com/x", 6));
        assert!(!ok("https://evil.example/x", 0));
        assert!(!ok("http://github.com/x", 0));
        assert!(!ok("https://githubusercontent.com.evil.example/x", 0));
    }

    #[test]
    fn the_token_is_dropped_for_every_host_but_the_api() {
        let headers = [("Authorization", "Bearer t".to_string()), ("authorization", "Bearer u".to_string()), ("Accept", "a".to_string())];
        let names = |url: &str| visible_headers(url, &headers).into_iter().map(|(n, _)| n).collect::<Vec<_>>();
        assert_eq!(names("https://api.github.com/repos/o/r/releases"), ["Authorization", "authorization", "Accept"]);
        assert_eq!(names("https://github.com/o/r/releases/download/v1/x.bin"), ["Accept"]);
        assert_eq!(names("https://objects.githubusercontent.com/x"), ["Accept"]);
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- github_http::'`

Expected: compile errors (`unresolved module github_http`, `unresolved import reqwest`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-cli/src/github_http.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! The one door to GitHub (releases.py `http_get`): `releases::Get` over reqwest.
//!
//! Unlike the board, GitHub is on the internet, so the system's proxy is honoured. What is held
//! the same: https only, GitHub's hosts only (also after a redirect), TLS verified against the
//! system's roots, the reply capped, one deadline for the whole exchange, and the token sent to
//! api.github.com only (and dropped on any redirect to another host).

use std::time::Duration;

use bureau_core::releases::{self, Fetched, Get, GetError};
use reqwest::redirect::Policy;

const USER_AGENT: &str = concat!("bureau/", env!("CARGO_PKG_VERSION"));
const MAX_REDIRECTS: usize = 5;

pub struct GithubHttp {
    client: reqwest::Client,
}

fn redirect_allowed(url: &reqwest::Url, hops: usize) -> bool {
    hops <= MAX_REDIRECTS && releases::allowed_redirect(url.as_str())
}

impl GithubHttp {
    pub fn new() -> Self {
        // reqwest is built without a bundled TLS provider: use the one this program uses.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let policy = Policy::custom(|attempt| {
            if redirect_allowed(attempt.url(), attempt.previous().len()) {
                attempt.follow()
            } else {
                attempt.error("redirected to a host that isn't GitHub's")
            }
        });
        let client = reqwest::Client::builder()
            .redirect(policy)
            .user_agent(USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }
}

impl Default for GithubHttp {
    fn default() -> Self {
        Self::new()
    }
}

fn failed(e: reqwest::Error) -> GetError {
    let e = e.without_url(); // nothing in an error text should carry an address or a token
    GetError::Failed(if e.is_timeout() {
        "GitHub timed out".into()
    } else if e.is_redirect() {
        "redirected to a host that isn't GitHub's".into()
    } else if e.is_connect() {
        "couldn't reach GitHub".into()
    } else if e.is_body() || e.is_decode() {
        "GitHub sent an incomplete response".into()
    } else {
        format!("couldn't talk to GitHub ({})", bureau_core::text::printable(&e.to_string(), 120))
    })
}

/// The exchange itself, with no check of where `url` is (`get` does that first; a test points
/// this at a server of its own).
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    headers: &[(&str, String)],
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, GetError> {
    let exchange = async {
        let mut request = client.get(url);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let mut reply = request.send().await.map_err(failed)?;
        if !reply.status().is_success() {
            return Err(GetError::Status(reply.status().as_u16()));
        }
        let over = || GetError::Failed(format!("reply is over {} KB", max_bytes / 1024));
        if reply.content_length().is_some_and(|n| n > max_bytes as u64) {
            return Err(over());
        }
        let mut body = Vec::new();
        while let Some(chunk) = reply.chunk().await.map_err(failed)? {
            body.extend_from_slice(&chunk);
            if body.len() > max_bytes {
                return Err(over());
            }
        }
        Ok(body)
    };
    tokio::time::timeout(timeout, exchange)
        .await
        .map_err(|_| GetError::Failed("GitHub timed out".into()))?
}

/// The token goes to the API and nowhere else.
fn visible_headers<'a>(url: &str, headers: &[(&'a str, String)]) -> Vec<(&'a str, String)> {
    let to_api = releases::is_api_url(url);
    headers
        .iter()
        .filter(|(name, _)| to_api || !name.eq_ignore_ascii_case("authorization"))
        .cloned()
        .collect()
}

impl Get for GithubHttp {
    fn get<'a>(&'a self, url: &'a str, headers: &'a [(&'a str, String)], max_bytes: usize, timeout: Duration) -> Fetched<'a> {
        Box::pin(async move {
            if !releases::allowed_start(url) {
                return Err(GetError::Failed("refusing to fetch that address: not GitHub".into()));
            }
            let kept = visible_headers(url, headers);
            fetch(&self.client, url, &kept, max_bytes, timeout).await
        })
    }
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- github_http::'`

Expected: 7 `github_http` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau'
git add companion-rs/crates/bureau-cli/src/github_http.rs companion-rs/crates/bureau-cli/src/main.rs companion-rs/crates/bureau-cli/Cargo.toml companion-rs/Cargo.lock
git commit -m "bureau-cli: GitHub over reqwest with the release host guards

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C12: check-update settings and report

`updates.rs` ports `updates.py`: `Settings::from_config` (the `[updates]` repo and the firmware flag, with Python's truthiness), `declined` (reads the skipped version from Python's `updates-state.json`, read-only), `fetch_latest`, `find` (an `Outcome` of `None`, `Current`, `Declined`, `Available` or `Failed`) and `report` (the words printed). No background offer loop here (M2).

**Files:**
- Create: `companion-rs/crates/bureau-core/src/updates.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod updates;` (after `pub mod tls;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/updates.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::releases::{Fetched, GetError};
    use std::collections::HashMap;
    use std::time::Duration;

    struct Fake(HashMap<String, Vec<u8>>);

    impl Get for Fake {
        fn get<'a>(&'a self, url: &'a str, _h: &'a [(&'a str, String)], _m: usize, _t: Duration) -> Fetched<'a> {
            let a = self.0.get(url).cloned();
            Box::pin(async move { a.ok_or(GetError::Status(404)) })
        }
    }

    const H: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn github(tags: &[&str]) -> Fake {
        let rels: Vec<Value> = tags
            .iter()
            .map(|t| {
                serde_json::json!({"tag_name": t, "assets": [{"name": "bureau.bin", "size": 5,
                    "browser_download_url": format!("https://github.com/o/r/releases/download/{t}/bureau.bin"),
                    "digest": format!("sha256:{H}")}]})
            })
            .collect();
        let mut m = HashMap::new();
        m.insert("https://api.github.com/repos/o/r/releases?per_page=30".to_string(), serde_json::to_vec(&rels).unwrap());
        Fake(m)
    }

    #[tokio::test]
    async fn each_way_a_check_can_end() {
        let dir = tempfile::tempdir().unwrap();
        let g = github(&["v0.3.17", "v0.3.18"]);
        let o = find(&g, "o/r", "", Some("0.3.17"), dir.path()).await;
        assert_eq!((o.kind, o.message.as_str()), (Kind::Available, "v0.3.18 is available (the board runs 0.3.17)"));
        let o = find(&g, "o/r", "", Some("0.3.18"), dir.path()).await;
        assert_eq!((o.kind, o.message.as_str()), (Kind::Current, "the board runs 0.3.18; the newest firmware release is v0.3.18"));
        let o = find(&g, "o/r", "", Some("0.4.0"), dir.path()).await;
        assert_eq!(o.kind, Kind::Current, "never a downgrade");
        let o = find(&g, "o/r", "", None, dir.path()).await;
        assert_eq!((o.kind, o.message.as_str()), (Kind::Failed, "the board's version is unknown, so nothing is offered (latest is v0.3.18)"));
        let o = find(&g, "o/r", "", Some("not-a-version"), dir.path()).await;
        assert_eq!(o.kind, Kind::Failed);
        let o = find(&Fake(HashMap::new()), "o/r", "", Some("0.3.17"), dir.path()).await;
        assert_eq!((o.kind, o.message.as_str()), (Kind::None, "no releases yet"));
        let o = find(&g, "bad repo", "", Some("0.3.17"), dir.path()).await;
        assert_eq!(o.kind, Kind::Failed);
        assert!(o.message.starts_with("couldn't check for firmware: [updates] repo must be owner/name"), "{}", o.message);
    }

    #[tokio::test]
    async fn a_version_the_owner_declined_is_not_offered_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(STATE_FILE), r#"{"declined": ["v0.3.18"], "asked": {"tag": "v0.3.18", "at": 1}}"#).unwrap();
        let o = find(&github(&["v0.3.18"]), "o/r", "", Some("0.3.17"), dir.path()).await;
        assert_eq!((o.kind, o.message.as_str()), (Kind::Declined, "v0.3.18 is available; you said Not now to it"));
        assert!(!declined(dir.path(), "v0.3.19"));
        std::fs::write(dir.path().join(STATE_FILE), "garbage").unwrap();
        assert!(!declined(dir.path(), "v0.3.18"));
    }

    #[test]
    fn the_settings_default_to_this_projects_repo_and_firmware_offers_on() {
        let s = |text: &str| Settings::from_config(&crate::config::parse(text).unwrap());
        assert_eq!(s(""), Settings { repo: RELEASES_REPO.into(), firmware: true });
        assert_eq!(s("[updates]
repo = \"me/mine\"
firmware = false
"), Settings { repo: "me/mine".into(), firmware: false });
        assert!(s("[updates]
interval_h = 3
").firmware);
        assert!(!s("[updates]
firmware = 0
").firmware, "as Python's bool() reads it");
        assert!(s("[updates]
firmware = \"no\"
").firmware, "a non-empty string is truthy there too");
        assert_eq!(s("[updates]
repo = 5
").repo, "5", "an odd value is kept as text and refused as a repo later");
    }

    #[test]
    fn the_report_reads_like_the_python_companion_s() {
        let rel = Some(Release { tag: "v1".into(), version: "1".into(), name: String::new(), url: String::new(), size: 0, sha256: None, api_url: String::new(), page: String::new() });
        let avail = Outcome { kind: Kind::Available, message: "v0.3.18 is available (the board runs 0.3.17)".into(), release: rel };
        let (lines, code) = report("o/r", Some("0.3.17"), "its last report to the companion", &avail, true);
        assert_eq!(lines, [
            "releases from o/r",
            "board runs 0.3.17 (its last report to the companion)",
            "v0.3.18 is available (the board runs 0.3.17)",
            "not installed: the companion offers it to the board, and the board asks you first",
        ]);
        assert_eq!(code, 0);
        let (lines, _) = report("o/r", Some("0.3.17"), "given", &avail, false);
        assert_eq!(lines[3], "not installed: [updates] firmware = false, so the companion won't offer it");
        let failed = Outcome { kind: Kind::Failed, message: "boom".into(), release: None };
        let (lines, code) = report("o/r", None, "given", &failed, true);
        assert_eq!(lines[1], "board's version unknown (run the companion for a minute, or pass --board-version)");
        assert_eq!((lines.len(), code), (3, 1));
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- updates::'`

Expected: compile errors (`unresolved module updates`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/updates.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! `bureau check-update` (updates.py `find` and `check_update_main`): what firmware GitHub has
//! against what the board runs. Looks, and never touches the board or installs anything.
//!
//! Not in stage C: the companion's background offer to the board (updates.py `Updater.run`),
//! which belongs with the tray in M2. This reads `updates-state.json` (the versions a person
//! answered "Not now" to) so the two companions agree while both exist, and writes nothing.

use std::path::Path;

use serde_json::Value;

use crate::releases::{self, Get, Release, ReleaseError};
use crate::text::printable;

pub const ASSET_NAME: &str = "bureau.bin";
pub const STATE_FILE: &str = "updates-state.json";
pub const RELEASES_REPO: &str = "Georgeos-Development-Good-Morning/Bureau";

/// `none` no release, `current`, `declined`, `available`, `failed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    None,
    Current,
    Declined,
    Available,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub kind: Kind,
    pub message: String,
    pub release: Option<Release>,
}

fn outcome(kind: Kind, message: impl Into<String>, release: Option<Release>) -> Outcome {
    Outcome { kind, message: message.into(), release }
}

/// The two `[updates]` settings the commands of stage C read (config.py `UpdatesConfig`; the
/// rest of the section is for the background offer, which is M2's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub repo: String,
    /// `firmware = false`: the companion never offers firmware to the board.
    pub firmware: bool,
}

impl Settings {
    pub fn from_config(cfg: &crate::config::Config) -> Self {
        let up = cfg.rest.get("updates").and_then(toml::Value::as_table);
        let truthy = |v: &toml::Value| match v {
            toml::Value::Boolean(b) => *b,
            toml::Value::Integer(n) => *n != 0,
            toml::Value::Float(f) => *f != 0.0,
            toml::Value::String(s) => !s.is_empty(),
            toml::Value::Array(a) => !a.is_empty(),
            toml::Value::Table(t) => !t.is_empty(),
            toml::Value::Datetime(_) => true,
        };
        Self {
            repo: match up.and_then(|t| t.get("repo")) {
                None => RELEASES_REPO.to_string(),
                Some(toml::Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
            },
            firmware: up.and_then(|t| t.get("firmware")).is_none_or(truthy),
        }
    }
}

/// Versions answered "Not now" to, by the Python companion's offer.
pub fn declined(dir: &Path, tag: &str) -> bool {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("declined").and_then(Value::as_array).map(|a| a.iter().any(|t| t == tag)))
        .unwrap_or(false)
}

/// The newest published release that carries the firmware.
pub async fn fetch_latest(get: &dyn Get, repo: &str, token: &str) -> Result<Release, ReleaseError> {
    releases::latest(get, repo, token, &|name| name == ASSET_NAME, ASSET_NAME).await
}

/// Looks, and never touches the board. `available` when a strictly newer release exists.
pub async fn find(get: &dyn Get, repo: &str, token: &str, board_version: Option<&str>, dir: &Path) -> Outcome {
    let rel = match fetch_latest(get, repo, token).await {
        Ok(r) => r,
        Err(ReleaseError::NoRelease(m)) => return outcome(Kind::None, m, None),
        Err(e) => return outcome(Kind::Failed, format!("couldn't check for firmware: {}", printable(&e.to_string(), 160)), None),
    };
    let known = board_version.filter(|v| releases::parse_version(v).is_some());
    let Some(board) = known else {
        return outcome(
            Kind::Failed,
            format!("the board's version is unknown, so nothing is offered (latest is {})", rel.tag),
            Some(rel),
        );
    };
    if !releases::is_newer(Some(&rel.tag), Some(board)) {
        let m = format!("the board runs {board}; the newest firmware release is {}", rel.tag);
        return outcome(Kind::Current, m, Some(rel));
    }
    if declined(dir, &rel.tag) {
        let m = format!("{} is available; you said Not now to it", rel.tag);
        return outcome(Kind::Declined, m, Some(rel));
    }
    let m = format!("{} is available (the board runs {board})", rel.tag);
    outcome(Kind::Available, m, Some(rel))
}

/// What `bureau check-update` prints, and its exit code (1 only when the check failed).
pub fn report(repo: &str, board_version: Option<&str>, source: &str, out: &Outcome, firmware_offers: bool) -> (Vec<String>, i32) {
    let mut lines = vec![format!("releases from {repo}")];
    lines.push(match board_version {
        Some(v) => format!("board runs {} ({source})", printable(v, 32)),
        None => "board's version unknown (run the companion for a minute, or pass --board-version)".into(),
    });
    lines.push(out.message.clone());
    if out.kind == Kind::Available {
        lines.push(
            if firmware_offers {
                "not installed: the companion offers it to the board, and the board asks you first"
            } else {
                "not installed: [updates] firmware = false, so the companion won't offer it"
            }
            .into(),
        );
    }
    (lines, i32::from(out.kind == Kind::Failed))
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- updates::'`

Expected: 4 `updates` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/updates.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: firmware update check settings and report

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C13: board-info and the diag sink

The board sends `diag` (firmware, reset reason, memory, Wi-Fi). `DiagWriter` keeps its cleaned content in `board-diag.json` in the config folder (pretty JSON plus a newline, `received_at` added), not rewriting it within 30 s unless the firmware or the reset reason changed, atomically. `board_info::describe` turns the file into the lines `bureau board-info` prints (expected lines recorded from Python's `board_info`). `Assembly` owns one `DiagWriter` for the life of the program and hands it to the handler with `with_diag_sink`; `run` passes the config folder.

**Files:**
- Create: `companion-rs/crates/bureau-core/src/board_info.rs`
- Modify: `companion-rs/crates/bureau-cli/src/assemble.rs`
- Modify: `companion-rs/crates/bureau-cli/src/run.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod board_info;` (after `pub mod atomic;`, the list is alphabetical-ish).

The `assemble` test needs the `Assembly::new` change of step 3 to compile; run only the `board_info` filter first.

Create `companion-rs/crates/bureau-core/src/board_info.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Map<String, Value> {
        json!({
            "firmware": "0.3.17", "reset_reason": "power-on", "uptime_s": 93784, "rssi": -61,
            "lv_objects": 412, "httpd_stack_free": 1840,
            "heap": {"internal_free": 123456, "internal_min_free": 98765, "internal_largest": 65536,
                     "psram_free": 7340032, "psram_min_free": 7000000},
            "received_at": 1000
        })
        .as_object()
        .unwrap()
        .clone()
    }

    #[test]
    fn the_lines_are_what_the_python_companion_prints() {
        // Recorded from board_info.describe(sample, now=1030).
        assert_eq!(
            describe(&sample(), 1030.0),
            [
                "received:              30 s ago",
                "firmware:              0.3.17",
                "uptime:                1 d 2 h 3 min",
                "last reset:            power-on",
                "Wi-Fi signal:          -61 dBm",
                "internal RAM free:     120.6 KiB (lowest since boot 96.5 KiB, largest block 64.0 KiB)",
                "PSRAM free:            7,168.0 KiB (lowest since boot 6,835.9 KiB)",
                "web server stack left: 1840 B",
                "LVGL objects:          412",
            ]
        );
    }

    #[test]
    fn what_is_unknown_is_a_dash_never_a_zero() {
        let d = json!({"firmware": "x"}).as_object().unwrap().clone();
        let lines = describe(&d, 2000.0);
        assert_eq!(lines[0], format!("received:              {DASH}"));
        assert_eq!(lines[1], "firmware:              x");
        assert_eq!(lines[2], format!("uptime:                {DASH}"));
        assert_eq!(lines[5], format!("internal RAM free:     {DASH} (lowest since boot {DASH}, largest block {DASH})"));
        assert_eq!(lines[8], format!("LVGL objects:          {DASH}"));
        assert!(lines.iter().all(|l| !l.ends_with(" 0")), "{lines:?}");
    }

    #[test]
    fn an_old_report_says_the_companion_may_be_off() {
        let d = json!({"received_at": 1000, "uptime_s": 59, "heap": {"internal_free": 1234567890}})
            .as_object().unwrap().clone();
        let lines = describe(&d, 1500.0);
        assert_eq!(lines[0], "received:              8 min 20 s ago (old: is the companion connected to the board?)");
        assert_eq!(lines[2], "uptime:                59 s");
        assert!(lines[5].contains("1,205,632.7 KiB"), "{}", lines[5]);
        let fresh = describe(&d, 1000.0 + STALE_S as f64);
        assert!(!fresh[0].contains("old"), "exactly three minutes is not yet old");
        let future = describe(&d, 900.0);
        assert_eq!(future[0], "received:              0 s ago", "a clock that went back doesn't print a negative age");
    }

    #[test]
    fn durations_read_like_python_s() {
        for (s, want) in [(0, "0 s"), (59, "59 s"), (60, "1 min 0 s"), (3599, "59 min 59 s"), (3600, "1 h 0 min"),
                          (86399, "23 h 59 min"), (86400, "1 d 0 h 0 min"), (90061, "1 d 1 h 1 min")] {
            assert_eq!(duration(Some(&json!(s))), want);
        }
        assert_eq!(duration(Some(&json!(-1))), DASH);
        assert_eq!(duration(Some(&json!("5"))), DASH);
        assert_eq!(duration(None), DASH);
    }

    #[test]
    fn text_from_the_board_is_cleaned_before_it_is_shown() {
        let mut d = sample();
        d.insert("firmware".into(), json!("0.3\u{1b}[31m.17"));
        assert_eq!(describe(&d, 1030.0)[1], "firmware:              0.3[31m.17");
        assert!(!describe(&d, 1030.0)[1].contains('\u{1b}'));
    }

    #[test]
    fn the_report_without_a_file_says_what_to_do() {
        let dir = tempfile::tempdir().unwrap();
        let (text, ok) = report(&diag_path(dir.path()), 0.0);
        assert!(!ok);
        assert!(text.starts_with("no board diagnostics yet (") && text.contains("Run `bureau` and try again in a minute."), "{text}");
    }

    #[test]
    fn a_file_that_is_not_an_object_is_no_report() {
        let dir = tempfile::tempdir().unwrap();
        let path = diag_path(dir.path());
        for body in ["[]", "5", "garbage", ""] {
            std::fs::write(&path, body).unwrap();
            assert!(read(&path).is_none(), "{body:?}");
        }
    }

    #[test]
    fn the_writer_keeps_the_last_report_where_board_info_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let writer = DiagWriter::with_clock(dir.path(), Box::new(|| 1000.9));
        let mut clean = sample();
        clean.remove("received_at");
        writer.record(&clean);
        let saved = read(&diag_path(dir.path())).unwrap();
        assert_eq!(saved.get("received_at"), Some(&json!(1000)));
        assert_eq!(saved.get("firmware"), Some(&json!("0.3.17")));
        let (text, ok) = report(&diag_path(dir.path()), 1030.0);
        assert!(ok && text.contains("  received:              30 s ago"), "{text}");
        // The Python companion writes indent=2 and a final newline: so does this.
        let raw = std::fs::read_to_string(diag_path(dir.path())).unwrap();
        assert!(raw.starts_with("{\n  \"firmware\"") && raw.ends_with("}\n"), "{raw}");
    }

    #[test]
    fn the_same_report_is_not_written_again_within_thirty_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let now = std::sync::Arc::new(Mutex::new(1000.0));
        let n = now.clone();
        let writer = DiagWriter::with_clock(dir.path(), Box::new(move || *n.lock().unwrap()));
        let mut clean = sample();
        clean.remove("received_at");
        writer.record(&clean);
        *now.lock().unwrap() = 1010.0;
        clean.insert("uptime_s".into(), json!(1));
        writer.record(&clean);
        assert_eq!(read(&diag_path(dir.path())).unwrap().get("received_at"), Some(&json!(1000)), "skipped");
        // A different reset reason is news.
        clean.insert("reset_reason".into(), json!("panic"));
        writer.record(&clean);
        let saved = read(&diag_path(dir.path())).unwrap();
        assert_eq!((saved.get("received_at"), saved.get("reset_reason")), (Some(&json!(1010)), Some(&json!("panic"))));
    }

    #[test]
    fn nothing_known_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        DiagWriter::new(dir.path()).record(&Map::new());
        assert!(!diag_path(dir.path()).exists());
    }
}
```

In `companion-rs/crates/bureau-cli/src/assemble.rs` apply these test changes (unified diff, LF line endings; apply by intent if the file uses CRLF):

```diff
--- a/companion-rs/crates/bureau-cli/src/assemble.rs
+++ b/companion-rs/crates/bureau-cli/src/assemble.rs
@@ -125,8 +125,12 @@
     use serde_json::json;
 
     fn assembly() -> Assembly {
+        assembly_in(Path::new("."))
+    }
+
+    fn assembly_in(dir: &Path) -> Assembly {
         let cfg = parse("[[shortcuts]]\nid = \"a\"\nkind = \"lock\"\n").unwrap();
-        Assembly::with_parts(None, &cfg, None, Some(Arc::new(NoopRunner)))
+        Assembly::with_parts(None, &cfg, dir, None, Some(Arc::new(NoopRunner)))
     }
 
     async fn tap(handler: &Arc<dyn BoardHandler>) -> serde_json::Value {
@@ -159,6 +163,23 @@
     }
 
     #[test]
+    fn what_the_board_reports_is_kept_for_board_info() {
+        let dir = tempfile::tempdir().unwrap();
+        let asm = assembly_in(dir.path());
+        let (tx, _rx) = tokio::sync::mpsc::channel(2);
+        let data = json!({"firmware": "0.3.17", "reset_reason": "power-on", "rssi": -61, "junk": 1});
+        asm.parts().extras.handler.handle(
+            bureau_core::protocol::Message::new("diag", data.as_object().unwrap().clone()),
+            tx,
+        );
+        let saved = bureau_core::board_info::read(&bureau_core::board_info::diag_path(dir.path())).unwrap();
+        assert_eq!(saved["firmware"], json!("0.3.17"));
+        assert_eq!(saved["rssi"], json!(-61));
+        assert!(saved.contains_key("received_at"));
+        assert!(!saved.contains_key("junk"), "only the known fields are kept");
+    }
+
+    #[test]
     fn every_session_gets_the_one_dispatcher() {
         let asm = assembly();
         let before = Arc::strong_count(asm.dispatcher.as_ref().unwrap());
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- board_info::'`

Expected: compile errors (`unresolved module board_info`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/board_info.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! `bureau board-info` and the file behind it (board_info.py, app.py `on_diag`): the board sends
//! `diag` every minute while connected; the running companion keeps the last one in
//! `board-diag.json` in its config folder, and `board-info` reads that file, so it works without
//! a second connection to the board. Unknown values show as "—", never 0.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

use crate::atomic;
use crate::text::printable;

pub const DIAG_FILE: &str = "board-diag.json";
/// Three missed messages: the companion is probably not connected.
pub const STALE_S: i64 = 180;
/// The same firmware and reset reason are not written again within this long.
const REWRITE_AFTER: Duration = Duration::from_secs(30);
const DASH: &str = "\u{2014}";

pub fn diag_path(dir: &Path) -> PathBuf {
    dir.join(DIAG_FILE)
}

pub fn read(path: &Path) -> Option<Map<String, Value>> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Value>(&text).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn number(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// `1,234.5 KiB`, as Python's `f"{n / 1024:,.1f}"` writes it.
fn kib(v: Option<&Value>) -> String {
    let Some(n) = number(v) else { return DASH.into() };
    let text = format!("{:.1}", n / 1024.0);
    let (whole, frac) = text.split_once('.').unwrap_or((&text, "0"));
    let (sign, digits) = whole.strip_prefix('-').map_or(("", whole), |d| ("-", d));
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("{sign}{grouped}.{frac} KiB")
}

fn duration(v: Option<&Value>) -> String {
    let Some(n) = number(v).filter(|n| *n >= 0.0 && n.is_finite()) else { return DASH.into() };
    let s = n as u64;
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if s < 60 {
        format!("{s} s")
    } else if d > 0 {
        format!("{d} d {h} h {m} min")
    } else if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min {} s", s % 60)
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_i64)
}

/// Human-readable lines. `now` is Unix seconds.
pub fn describe(diag: &Map<String, Value>, now: f64) -> Vec<String> {
    let empty = Map::new();
    let heap = diag.get("heap").and_then(Value::as_object).unwrap_or(&empty);
    let age = number(diag.get("received_at")).map(|r| (now - r) as i64);
    let mut when = match age {
        None => DASH.to_string(),
        Some(a) => format!("{} ago", duration(Some(&Value::from(a.max(0))))),
    };
    if age.is_some_and(|a| a > STALE_S) {
        when.push_str(" (old: is the companion connected to the board?)");
    }
    let text = |key: &str| diag.get(key).and_then(Value::as_str).map_or(DASH.to_string(), |s| printable(s, 32));
    let with = |label: &str, value: String| format!("{label:<23}{value}");
    vec![
        with("received:", when),
        with("firmware:", text("firmware")),
        with("uptime:", duration(diag.get("uptime_s"))),
        with("last reset:", text("reset_reason")),
        with("Wi-Fi signal:", int(diag.get("rssi")).map_or(DASH.to_string(), |r| format!("{r} dBm"))),
        with(
            "internal RAM free:",
            format!(
                "{} (lowest since boot {}, largest block {})",
                kib(heap.get("internal_free")),
                kib(heap.get("internal_min_free")),
                kib(heap.get("internal_largest"))
            ),
        ),
        with(
            "PSRAM free:",
            format!("{} (lowest since boot {})", kib(heap.get("psram_free")), kib(heap.get("psram_min_free"))),
        ),
        with("web server stack left:", int(diag.get("httpd_stack_free")).map_or(DASH.to_string(), |s| format!("{s} B"))),
        with("LVGL objects:", int(diag.get("lv_objects")).map_or(DASH.to_string(), |o| o.to_string())),
    ]
}

pub fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// What `bureau board-info` prints and its exit code: (text, success).
pub fn report(path: &Path, now: f64) -> (String, bool) {
    let Some(diag) = read(path) else {
        return (
            format!(
                "no board diagnostics yet ({}).\nThe companion writes them while it is connected to a board whose firmware sends `diag` (every minute). Run `bureau` and try again in a minute.",
                path.display()
            ),
            false,
        );
    };
    let mut out = format!("board diagnostics ({}):", path.display());
    for line in describe(&diag, now) {
        out.push_str("\n  ");
        out.push_str(&line);
    }
    (out, true)
}

/// Keeps the board's last `diag` where `board-info` reads it. Called with each cleaned `diag`
/// (`diag::clean_diag`); writes at most every 30 s unless the firmware or the reset reason
/// changed, so a board that sends every minute costs one small write a minute.
pub struct DiagWriter {
    path: PathBuf,
    clock: Box<dyn Fn() -> f64 + Send + Sync>,
    last: Mutex<Option<(Option<Value>, Option<Value>, Instant)>>,
}

impl DiagWriter {
    pub fn new(dir: &Path) -> Self {
        Self::with_clock(dir, Box::new(unix_now))
    }

    pub fn with_clock(dir: &Path, clock: Box<dyn Fn() -> f64 + Send + Sync>) -> Self {
        Self { path: diag_path(dir), clock, last: Mutex::new(None) }
    }

    pub fn record(&self, clean: &Map<String, Value>) {
        if clean.is_empty() {
            return;
        }
        let mut diag = clean.clone();
        diag.insert("received_at".into(), Value::from((self.clock)() as i64));
        let identity = (diag.get("firmware").cloned(), diag.get("reset_reason").cloned());
        let now = Instant::now();
        {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((f, r, at)) = last.as_ref() {
                if (f, r) == (&identity.0, &identity.1) && now.duration_since(*at) < REWRITE_AFTER {
                    return;
                }
            }
            *last = Some((identity.0, identity.1, now));
        }
        let mut text = serde_json::to_string_pretty(&Value::Object(diag)).unwrap_or_default();
        text.push('\n');
        if let Err(e) = atomic::write(&self.path, text.as_bytes()) {
            tracing::warn!("couldn't save {DIAG_FILE}: {e}");
        }
    }
}
```

`companion-rs/crates/bureau-cli/src/assemble.rs`: apply this diff:

```diff
--- a/companion-rs/crates/bureau-cli/src/assemble.rs
+++ b/companion-rs/crates/bureau-cli/src/assemble.rs
@@ -3,8 +3,10 @@
 //! The OS's stats sources (opened once by the caller, shared), the media provider and the
 //! album-cover signal outlive any one session; each session gets feeds built over them.
 
+use std::path::Path;
 use std::sync::Arc;
 
+use bureau_core::board_info::DiagWriter;
 use bureau_core::config::Config;
 use bureau_core::cover::CoverSignal;
 use bureau_core::feed::{FeedSet, spec};
@@ -36,16 +38,21 @@
     /// that reconnects after each burst would get fresh allowances. Only the media refresher
     /// (tied to a session's feeds) is swapped in by `parts`.
     dispatcher: Option<Arc<Dispatcher>>,
+    /// Keeps the board's last `diag` in `board-diag.json` (`bureau board-info` reads it). One for
+    /// the life of the program, so its "not again within 30 s" memory spans reconnects.
+    diag: Arc<DiagWriter>,
 }
 
 impl Assembly {
-    pub fn new(stats: Option<StatsFeed>, cfg: &Config) -> Self {
-        Self::with_parts(stats, cfg, system_media(), system_shortcuts())
+    /// `dir` is the config folder (`board-diag.json` goes there).
+    pub fn new(stats: Option<StatsFeed>, cfg: &Config, dir: &Path) -> Self {
+        Self::with_parts(stats, cfg, dir, system_media(), system_shortcuts())
     }
 
     fn with_parts(
         stats: Option<StatsFeed>,
         cfg: &Config,
+        dir: &Path,
         media: Option<Arc<dyn MediaProvider>>,
         runner: Option<Arc<dyn ShortcutRunner>>,
     ) -> Self {
@@ -68,6 +75,7 @@
             shortcuts,
             runner,
             dispatcher,
+            diag: Arc::new(DiagWriter::new(dir)),
         }
     }
 
@@ -93,7 +101,9 @@
             }));
         }
         let feeds = FeedSet::new(specs);
-        let mut handler = CompanionHandler::new(self.signal.clone());
+        let diag = self.diag.clone();
+        let mut handler = CompanionHandler::new(self.signal.clone())
+            .with_diag_sink(Box::new(move |clean| diag.record(clean)));
         let (mut config, mut extra_caps) = (None, Vec::new());
         if let Some(runner) = &self.runner {
             // Python advertised `shortcuts` whenever the runner existed, whatever the list held.
```

`companion-rs/crates/bureau-cli/src/run.rs`: apply this diff:

```diff
--- a/companion-rs/crates/bureau-cli/src/run.rs
+++ b/companion-rs/crates/bureau-cli/src/run.rs
@@ -106,7 +106,7 @@
             return std::process::ExitCode::FAILURE;
         }
     };
-    let mut assembly = Assembly::new(open_stats().await, cfg);
+    let mut assembly = Assembly::new(open_stats().await, cfg, dir);
     let mut delay = BACKOFF_START;
     let mut yielding = false;
     let mut last_token: Option<String> = None;
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- board_info::'`

Expected: 10 `board_info` tests pass; then `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- assemble::'` passes including `what_the_board_reports_is_kept_for_board_info`.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/board_info.rs companion-rs/crates/bureau-cli/src/assemble.rs companion-rs/crates/bureau-cli/src/run.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core, bureau-cli: board-diag.json written from the board's diag, board-info text

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C14: Self-update core and the signing tool

See "Decisions" and "The installer interface". `selfupdate::check` finds a strictly newer, not skipped release with an installer (`Bureau-Setup-*.exe`). `install` does everything before writing a byte: download the manifest and the signature, check the Ed25519 signature with the compiled-in key (`verify_manifest`), check that they come from the same tag as the installer and name it exactly, download the installer within the size limit, compare size and SHA-256 with the signed manifest, and only then stage the file and start it with `/S /UPDATE=1` (no shell). A failed launch removes the staged file. `release_sign` is the publisher's tool: `keygen` (refuses to overwrite) and `sign`. **The tool writes manifest files next to an installer you give it; it publishes nothing.**

**Files:**
- Create: `companion-rs/crates/bureau-core/src/selfupdate.rs`
- Create: `companion-rs/crates/bureau-core/examples/release_sign.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-core/src/lib.rs` add the line `pub mod selfupdate;` (after `pub mod secrets;`, the list is alphabetical-ish).

Create `companion-rs/crates/bureau-core/src/selfupdate.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::releases::{Fetched, GetError};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::collections::HashMap;
    use std::sync::Mutex;

    fn keypair() -> Ed25519KeyPair {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
    }

    fn b64(bytes: &[u8]) -> String {
        crate::tls::base64_encode(bytes)
    }

    fn manifest_json(tag: &str, asset: &str, installer: &[u8]) -> Vec<u8> {
        serde_json::json!({"v": 1, "tag": tag, "asset": asset, "size": installer.len(), "sha256": sha256_hex(installer)})
            .to_string()
            .into_bytes()
    }

    fn pubkey(k: &Ed25519KeyPair) -> [u8; 32] {
        k.public_key().as_ref().try_into().unwrap()
    }

    #[test]
    fn what_the_publisher_signs_is_what_a_companion_accepts() {
        let (private, public) = generate_key().unwrap();
        assert_eq!(parse_key(&hex(&public)), Some(public), "the printed key is the one to compile in");
        let (manifest, signature) = sign_release(&private, "v0.4.0", "Bureau-Setup-0.4.0.exe", b"installer").unwrap();
        let got = verify_manifest(&public, &manifest, &signature).unwrap();
        assert_eq!((got.tag.as_str(), got.asset.as_str(), got.size), ("v0.4.0", "Bureau-Setup-0.4.0.exe", 9));
        let (_, other_public) = generate_key().unwrap();
        assert!(verify_manifest(&other_public, &manifest, &signature).is_err());
        // Nothing unusable gets signed.
        assert!(sign_release(&private, "latest", "Bureau-Setup-0.4.0.exe", b"x").is_err());
        assert!(sign_release(&private, "v1.0.0", "evil.exe", b"x").is_err());
        assert!(sign_release(&private, "v1.0.0", "Bureau-Setup-1.0.0.exe", b"").is_err());
        assert!(sign_release(b"not a key", "v1.0.0", "Bureau-Setup-1.0.0.exe", b"x").is_err());
    }

    #[test]
    fn a_key_is_64_hex_digits() {
        assert_eq!(parse_key(&"ab".repeat(32)), Some([0xab; 32]));
        assert_eq!(parse_key(&format!(" {} \n", "AB".repeat(32))), Some([0xab; 32]));
        for bad in ["", "ab", &"ab".repeat(31), &"ab".repeat(33), &"zz".repeat(32)] {
            assert_eq!(parse_key(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn base64_reads_what_the_signer_writes() {
        for len in 0..70usize {
            let data: Vec<u8> = (0..len as u8).map(|i| i.wrapping_mul(37)).collect();
            assert_eq!(base64_decode(&b64(&data)), Some(data), "{len}");
        }
        assert_eq!(base64_decode("QQ==\n"), Some(b"A".to_vec()));
        assert_eq!(base64_decode("QU JD"), Some(b"ABC".to_vec()), "whitespace is ignored");
        assert_eq!(base64_decode("QQ$="), None);
    }

    #[test]
    fn installers_are_named_bureau_setup_version_exe() {
        for ok in ["Bureau-Setup-0.4.0.exe", "bureau-setup-1.0.exe", "BUREAU-SETUP-0.4.0-x64.EXE"] {
            assert!(is_installer(ok), "{ok}");
        }
        for no in ["Bureau-Setup-.exe", "Bureau-Setup-0.4.0.msi", "bureau.bin", "xBureau-Setup-1.exe", "Bureau-Setup-1.exe.sig", ""] {
            assert!(!is_installer(no), "{no}");
        }
        for odd in ["..\\x.exe", "a/b.exe", "C:x.exe", "x.exe:stream", "", "..", "a\0.exe"] {
            assert!(!plain_name(odd), "{odd:?}");
        }
    }

    #[test]
    fn a_manifest_signed_by_the_publisher_is_believed() {
        let key = keypair();
        let m = manifest_json("v0.4.0", "Bureau-Setup-0.4.0.exe", b"installer");
        let sig = b64(key.sign(&m).as_ref());
        let got = verify_manifest(&pubkey(&key), &m, &sig).unwrap();
        assert_eq!(got.tag, "v0.4.0");
        assert_eq!(got.asset, "Bureau-Setup-0.4.0.exe");
        assert_eq!(got.size, 9);
        assert_eq!(got.sha256, sha256_hex(b"installer"));
    }

    #[test]
    fn nothing_else_is_believed() {
        let (key, other) = (keypair(), keypair());
        let m = manifest_json("v0.4.0", "Bureau-Setup-0.4.0.exe", b"installer");
        let sig = b64(key.sign(&m).as_ref());
        let refused = |r: Result<Manifest, UpdateError>| matches!(r, Err(UpdateError::Refused(_)));
        assert!(refused(verify_manifest(&pubkey(&other), &m, &sig)), "another publisher's key");
        let mut tampered = m.clone();
        tampered[10] ^= 1;
        assert!(refused(verify_manifest(&pubkey(&key), &tampered, &sig)), "a changed manifest");
        assert!(refused(verify_manifest(&pubkey(&key), &m, "")), "no signature");
        assert!(refused(verify_manifest(&pubkey(&key), &m, "AAAA")), "a short signature");
        assert!(refused(verify_manifest(&pubkey(&key), &m, &b64(&[0u8; 64]))), "a zero signature");
        // Signed but wrong: still refused.
        for bad in [
            serde_json::json!({"v": 2, "tag": "v1.0.0", "asset": "a.exe", "size": 1, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "latest", "asset": "a.exe", "size": 1, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "..\\a.exe", "size": 1, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "a.exe", "size": 0, "sha256": "a".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "a.exe", "size": 1, "sha256": "A".repeat(64)}),
            serde_json::json!({"v": 1, "tag": "v1.0.0", "asset": "a.exe", "size": 1}),
            serde_json::json!([]),
        ] {
            let bytes = bad.to_string().into_bytes();
            assert!(refused(verify_manifest(&pubkey(&key), &bytes, &b64(key.sign(&bytes).as_ref()))), "{bad}");
        }
        assert!(refused(verify_manifest(&pubkey(&key), b"not json", &b64(key.sign(b"not json").as_ref()))));
    }

    // ---- a fake GitHub ------------------------------------------------------------------

    #[derive(Default)]
    struct Fake {
        answers: HashMap<String, Vec<u8>>,
        calls: Mutex<Vec<String>>,
    }

    impl Get for Fake {
        fn get<'a>(&'a self, url: &'a str, _h: &'a [(&'a str, String)], _m: usize, _t: Duration) -> Fetched<'a> {
            self.calls.lock().unwrap().push(url.to_string());
            let a = self.answers.get(url).cloned();
            Box::pin(async move { a.ok_or(GetError::Status(404)) })
        }
    }

    const LIST: &str = "https://api.github.com/repos/o/r/releases?per_page=30";

    fn dl(tag: &str, name: &str) -> String {
        format!("https://github.com/o/r/releases/download/{tag}/{name}")
    }

    fn asset(tag: &str, name: &str, body: &[u8]) -> Value {
        serde_json::json!({"name": name, "size": body.len(), "browser_download_url": dl(tag, name),
                           "digest": format!("sha256:{}", sha256_hex(body))})
    }

    /// A repository whose newest release is `tag` with the installer, a manifest and its signature.
    fn world(key: &Ed25519KeyPair, tag: &str, installer: &[u8], manifest_for: &[u8]) -> Fake {
        let name = format!("Bureau-Setup-{}.exe", tag.trim_start_matches('v'));
        let manifest = manifest_json(tag, &name, manifest_for);
        let sig = b64(key.sign(&manifest).as_ref()).into_bytes();
        let rel = serde_json::json!({"tag_name": tag, "html_url": "https://github.com/o/r/releases/tag/x", "assets": [
            asset(tag, &name, installer), asset(tag, MANIFEST_NAME, &manifest), asset(tag, SIGNATURE_NAME, &sig)]});
        let mut f = Fake::default();
        f.answers.insert(LIST.into(), serde_json::to_vec(&vec![rel]).unwrap());
        f.answers.insert(dl(tag, &name), installer.to_vec());
        f.answers.insert(dl(tag, MANIFEST_NAME), manifest);
        f.answers.insert(dl(tag, SIGNATURE_NAME), sig);
        f
    }

    #[tokio::test]
    async fn only_a_newer_release_that_was_not_skipped_is_offered() {
        let key = keypair();
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        assert!(check(&f, "o/r", "", "0.3.0", None).await.unwrap().is_some());
        assert!(check(&f, "o/r", "", "0.4.0", None).await.unwrap().is_none(), "same version");
        assert!(check(&f, "o/r", "", "0.5.0", None).await.unwrap().is_none(), "never a downgrade");
        assert!(check(&f, "o/r", "", "0.3.0", Some("0.4.0")).await.unwrap().is_none(), "skipped");
        assert!(check(&f, "o/r", "", "junk", None).await.unwrap().is_none(), "unreadable current: no guess");
        assert!(check(&Fake::default(), "o/r", "", "0.3.0", None).await.unwrap().is_none(), "no releases");
    }

    #[test]
    fn a_skipped_version_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_state(dir.path()), serde_json::json!({}));
        skip_version(dir.path(), "0.4.0").unwrap();
        assert_eq!(load_state(dir.path())["skipped"], "0.4.0");
        std::fs::write(dir.path().join(STATE_FILE), "[1,2]").unwrap();
        assert_eq!(load_state(dir.path()), serde_json::json!({}), "garbage is no state");
    }

    fn installed_exe(dir: &Path) -> PathBuf {
        std::fs::write(dir.join(MARKER_FILE), "").unwrap();
        dir.join("Bureau.exe")
    }

    struct Launches(Mutex<Vec<(PathBuf, Vec<String>, Vec<u8>)>>);

    impl Launches {
        fn new() -> Self {
            Self(Mutex::new(Vec::new()))
        }
        fn launch(&self) -> impl Fn(&Path, &[String]) -> std::io::Result<()> + Sync + '_ {
            |p, a| {
                self.0.lock().unwrap().push((p.to_path_buf(), a.to_vec(), std::fs::read(p).unwrap()));
                Ok(())
            }
        }
    }

    async fn try_install(f: &Fake, key: Option<&[u8; 32]>, exe: &Path, tmp: &Path, l: &Launches) -> Result<PathBuf, UpdateError> {
        let offer = check(f, "o/r", "", "0.3.0", None).await.unwrap().unwrap();
        install(f, "o/r", "", key, &offer, exe, tmp, &l.launch()).await
    }

    #[tokio::test]
    async fn a_release_signed_by_the_publisher_is_installed_with_the_agreed_arguments() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer bytes", b"installer bytes");
        let l = Launches::new();
        let dest = try_install(&f, Some(&pubkey(&key)), &installed_exe(app.path()), tmp.path(), &l).await.unwrap();
        let launched = l.0.lock().unwrap();
        assert_eq!(launched.len(), 1);
        assert_eq!(launched[0].0, dest);
        assert_eq!(launched[0].1, ["/S", "/UPDATE=1"]);
        assert_eq!(launched[0].2, b"installer bytes");
        assert_eq!(dest.file_name().unwrap(), "Bureau-Setup-0.4.0.exe");
        assert!(dest.starts_with(tmp.path()));
    }

    #[tokio::test]
    async fn an_installer_the_publisher_did_not_sign_is_never_started() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        // The manifest (and its signature) describe one file; the release carries another.
        let f = world(&key, "v0.4.0", b"evil installer!", b"installer bytes");
        let l = Launches::new();
        let e = try_install(&f, Some(&pubkey(&key)), &installed_exe(app.path()), tmp.path(), &l).await.unwrap_err();
        assert!(e.to_string().contains("not the one the publisher signed"), "{e}");
        assert!(l.0.lock().unwrap().is_empty());
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0, "nothing was written either");
    }

    #[tokio::test]
    async fn a_release_signed_by_somebody_else_is_never_started() {
        let (key, thief) = (keypair(), keypair());
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&thief, "v0.4.0", b"evil", b"evil");
        let l = Launches::new();
        let e = try_install(&f, Some(&pubkey(&key)), &installed_exe(app.path()), tmp.path(), &l).await.unwrap_err();
        assert!(e.to_string().contains("not signed by Bureau's publisher key"), "{e}");
        assert!(l.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_release_without_a_manifest_is_never_started() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut f = world(&key, "v0.4.0", b"installer", b"installer");
        let name = "Bureau-Setup-0.4.0.exe";
        let rel = serde_json::json!({"tag_name": "v0.4.0", "assets": [asset("v0.4.0", name, b"installer")]});
        f.answers.insert(LIST.into(), serde_json::to_vec(&vec![rel]).unwrap());
        let l = Launches::new();
        assert!(try_install(&f, Some(&pubkey(&key)), &installed_exe(app.path()), tmp.path(), &l).await.is_err());
        assert!(l.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_manifest_from_another_release_is_not_accepted() {
        // v0.4.0 has the installer only; an older v0.3.9 carries a (genuine) manifest and signature.
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let old = world(&key, "v0.3.9", b"old installer", b"old installer");
        let old_list: Vec<Value> = serde_json::from_slice(&old.answers[LIST]).unwrap();
        let new_rel = serde_json::json!({"tag_name": "v0.4.0", "assets": [asset("v0.4.0", "Bureau-Setup-0.4.0.exe", b"evil")]});
        let mut f = old;
        f.answers.insert(LIST.into(), serde_json::to_vec(&vec![new_rel, old_list[0].clone()]).unwrap());
        f.answers.insert(dl("v0.4.0", "Bureau-Setup-0.4.0.exe"), b"evil".to_vec());
        let l = Launches::new();
        let e = try_install(&f, Some(&pubkey(&key)), &installed_exe(app.path()), tmp.path(), &l).await.unwrap_err();
        assert!(e.to_string().contains("belongs to release v0.3.9"), "{e}");
        assert!(l.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_build_without_a_publisher_key_installs_nothing() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        let l = Launches::new();
        let e = try_install(&f, None, &installed_exe(app.path()), tmp.path(), &l).await.unwrap_err();
        assert!(e.to_string().contains("BUREAU_RELEASE_PUBKEY"), "{e}");
        assert!(l.0.lock().unwrap().is_empty());
        let calls = f.calls.lock().unwrap().len();
        assert_eq!(calls, 1, "only the check asked GitHub anything: nothing was downloaded");
    }

    #[tokio::test]
    async fn a_copy_that_the_installer_did_not_put_there_is_told_how_to_update() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        let l = Launches::new();
        let e = try_install(&f, Some(&pubkey(&key)), &app.path().join("Bureau.exe"), tmp.path(), &l).await.unwrap_err();
        assert!(e.to_string().contains("wasn't installed by its installer"), "{e}");
        assert!(!is_installed_build(&app.path().join("Bureau.exe")));
        assert!(is_installed_build(&installed_exe(app.path())));
    }

    #[tokio::test]
    async fn a_launch_that_fails_leaves_nothing_behind() {
        let key = keypair();
        let (app, tmp) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = world(&key, "v0.4.0", b"installer", b"installer");
        let offer = check(&f, "o/r", "", "0.3.0", None).await.unwrap().unwrap();
        let failing = |_: &Path, _: &[String]| Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        let e = install(&f, "o/r", "", Some(&pubkey(&key)), &offer, &installed_exe(app.path()), tmp.path(), &failing).await.unwrap_err();
        assert!(matches!(e, UpdateError::Io(_)), "{e}");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_installer_is_started_as_an_argv_never_through_a_shell() {
        let (path, args) = installer_command(Path::new("C:/t/Bureau-Setup-0.4.0.exe"));
        assert_eq!(path, Path::new("C:/t/Bureau-Setup-0.4.0.exe"));
        assert_eq!(args, ["/S", "/UPDATE=1"]);
        let src = include_str!("selfupdate.rs");
        let code = src.split("#[cfg(test)]").next().unwrap();
        assert!(code.contains("Command::new(path).args(args)"));
        for word in ["sh -c", "cmd /c", "cmd.exe", "powershell", "shell(true)"] {
            assert!(!code.to_lowercase().contains(word), "{word}");
        }
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- selfupdate::'`

Expected: compile errors (`unresolved module selfupdate`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-core/src/selfupdate.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! The companion's own update from GitHub Releases: ask first, never silent (selfupdate.py),
//! with the one thing the Python companion lacked: a pinned publisher.
//!
//! The Python companion verified an Authenticode signer it had no value for, so in practice it
//! installed nothing (or, with `BUREAU_ALLOW_UNSIGNED_UPDATE`, anything GitHub served). Here the
//! trust anchor is an Ed25519 public key compiled into the program (`PUBLISHER_KEY`, set at
//! build time from `BUREAU_RELEASE_PUBKEY`). A release is installable only if it carries
//!
//! - `release-manifest.json`: `{"v":1,"tag":"v0.4.0","asset":"Bureau-Setup-0.4.0.exe","size":N,"sha256":"<hex>"}`
//! - `release-manifest.json.sig`: the Ed25519 signature of those exact bytes, base64
//!
//! and the manifest names the installer that was downloaded, byte for byte. GitHub's own digest
//! is never what is trusted: whoever can publish to the repository without the private key
//! (a stolen GitHub token, a compromised account) can't make this program run their file.
//!
//! The installer's interface (what stage F's NSIS installer must honour): the file is named
//! `Bureau-Setup-<version>.exe` and is started as `Bureau-Setup-<version>.exe /S /UPDATE=1`:
//! `/S` silent, `/UPDATE=1` close a running Bureau, then start the tray again. It writes
//! `installed.marker` next to `Bureau.exe`; only a program that has that file beside it updates
//! itself (a cargo build or a copied exe is told to update its own way).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::atomic;
use crate::ota::sha256_hex;
use crate::releases::{self, Get, Release, ReleaseError};

pub const MAX_BYTES: usize = 300 * 1024 * 1024;
pub const MANIFEST_NAME: &str = "release-manifest.json";
pub const SIGNATURE_NAME: &str = "release-manifest.json.sig";
pub const MARKER_FILE: &str = "installed.marker";
pub const STATE_FILE: &str = "update-state.json";
pub const INSTALLER_ARGS: [&str; 2] = ["/S", "/UPDATE=1"];
pub const UPDATE_HINT: &str = "this copy of Bureau wasn't installed by its installer: update it the way you installed it";
pub const NO_PUBLISHER: &str = "this build has no release key compiled in (BUREAU_RELEASE_PUBKEY), so it can't check who published an update; download the installer from the release page";
const MANIFEST_LIMIT: usize = 4096;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

/// The publisher's Ed25519 public key (64 hex digits), fixed when this program was built.
/// There is deliberately no run-time way to change it: an environment variable or a file would
/// be one more thing an attacker who could already write to this computer could use to make an
/// update of their choosing look genuine.
pub const PUBLISHER_KEY: Option<&str> = option_env!("BUREAU_RELEASE_PUBKEY");

pub fn publisher_key() -> Option<[u8; 32]> {
    parse_key(PUBLISHER_KEY?)
}

pub fn parse_key(hex: &str) -> Option<[u8; 32]> {
    let hex = hex.trim();
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Release(#[from] ReleaseError),
    #[error("{0}")]
    Refused(String),
    #[error("couldn't prepare or start the installer ({0})")]
    Io(String),
}

fn refuse<T>(text: impl Into<String>) -> Result<T, UpdateError> {
    Err(UpdateError::Refused(text.into()))
}

pub fn is_installer(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.len() > "bureau-setup-.exe".len() && lower.starts_with("bureau-setup-") && lower.ends_with(".exe")
}

/// The name is a plain file name: no folder, no drive, no stream.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':', '\0']) && name != "." && name != ".."
}

// ---- state -----------------------------------------------------------------------------

pub fn load_state(dir: &Path) -> Value {
    std::fs::read_to_string(dir.join(STATE_FILE))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()))
}

pub fn skip_version(dir: &Path, version: &str) -> std::io::Result<()> {
    let mut state = load_state(dir);
    state["skipped"] = Value::from(version);
    atomic::write(&dir.join(STATE_FILE), state.to_string().as_bytes())
}

// ---- asking GitHub ---------------------------------------------------------------------

/// An Offer when a strictly newer, not skipped release with an installer exists. Downloads
/// nothing. None when there is nothing to offer.
pub async fn check(
    get: &dyn Get,
    repo: &str,
    token: &str,
    current: &str,
    skipped: Option<&str>,
) -> Result<Option<Release>, UpdateError> {
    let offer = match releases::latest(get, repo, token, &is_installer, "installer").await {
        Ok(o) => o,
        Err(ReleaseError::NoRelease(_)) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !releases::is_newer(Some(&offer.version), Some(current)) || skipped == Some(offer.version.as_str()) {
        return Ok(None);
    }
    Ok(Some(offer))
}

// ---- the signed manifest ---------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub tag: String,
    pub asset: String,
    pub size: u64,
    pub sha256: String,
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.trim().bytes().filter(|b| !b.is_ascii_whitespace()) {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The manifest, if `signature` (base64) is `key`'s signature of exactly these bytes and the
/// bytes say what a manifest says.
pub fn verify_manifest(key: &[u8; 32], manifest: &[u8], signature_b64: &str) -> Result<Manifest, UpdateError> {
    let Some(sig) = base64_decode(signature_b64).filter(|s| s.len() == 64) else {
        return refuse("the release's signature file is not an Ed25519 signature");
    };
    let key = ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key);
    if key.verify(manifest, &sig).is_err() {
        return refuse("the release is not signed by Bureau's publisher key: not installed");
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(manifest) else {
        return refuse("the signed release manifest isn't JSON");
    };
    let text = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_string);
    let version_ok = obj.get("v").and_then(Value::as_u64) == Some(1);
    let (Some(tag), Some(asset), Some(sha256), Some(size)) =
        (text("tag"), text("asset"), text("sha256"), obj.get("size").and_then(Value::as_u64))
    else {
        return refuse("the signed release manifest is incomplete");
    };
    let sha_ok = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !version_ok || !sha_ok || size == 0 || !plain_name(&asset) || releases::parse_version(&tag).is_none() {
        return refuse("the signed release manifest has values that can't be used");
    }
    Ok(Manifest { tag, asset, size, sha256 })
}

async fn small_file(get: &dyn Get, repo: &str, token: &str, name: &'static str, tag: &str) -> Result<Vec<u8>, UpdateError> {
    let file = releases::latest(get, repo, token, &move |n| n == name, name).await?;
    if file.tag != tag {
        return refuse(format!("{name} belongs to release {}, not {tag}", file.tag));
    }
    Ok(releases::download(get, &file, token, MANIFEST_LIMIT, DOWNLOAD_TIMEOUT).await?)
}

/// The signed manifest of the release `offer` came from.
pub async fn signed_manifest(get: &dyn Get, repo: &str, token: &str, key: &[u8; 32], offer: &Release) -> Result<Manifest, UpdateError> {
    let manifest = small_file(get, repo, token, MANIFEST_NAME, &offer.tag).await?;
    let signature = small_file(get, repo, token, SIGNATURE_NAME, &offer.tag).await?;
    let signature = String::from_utf8(signature).map_err(|_| UpdateError::Refused("the release's signature file is not text".into()))?;
    let m = verify_manifest(key, &manifest, &signature)?;
    if m.tag != offer.tag || m.asset != offer.name {
        return refuse(format!("the signed manifest is for {} {}, not {} {}", m.tag, m.asset, offer.tag, offer.name));
    }
    Ok(m)
}

// ---- signing (the publisher's side) ---------------------------------------------------

/// A new Ed25519 key: its PKCS#8 private bytes (to keep secret, offline) and the 32-byte public
/// key to compile in as `BUREAU_RELEASE_PUBKEY` (as hex).
pub fn generate_key() -> Result<(Vec<u8>, [u8; 32]), UpdateError> {
    use ring::signature::KeyPair;
    let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
        .map_err(|_| UpdateError::Refused("couldn't generate a key".into()))?;
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| UpdateError::Refused("couldn't read the key just generated".into()))?;
    let mut public = [0u8; 32];
    public.copy_from_slice(pair.public_key().as_ref());
    Ok((pkcs8.as_ref().to_vec(), public))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The two files a release needs next to its installer: the manifest and its signature
/// (base64). `installer` is the file that will be attached; the manifest names it by size and hash.
pub fn sign_release(pkcs8: &[u8], tag: &str, asset: &str, installer: &[u8]) -> Result<(Vec<u8>, String), UpdateError> {
    let pair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8)
        .map_err(|_| UpdateError::Refused("that isn't an Ed25519 private key (PKCS#8)".into()))?;
    if releases::parse_version(tag).is_none() || !is_installer(asset) || !plain_name(asset) || installer.is_empty() {
        return refuse("a release needs a version tag (v1.2.3), an installer named Bureau-Setup-<version>.exe, and the installer's bytes");
    }
    let manifest = serde_json::json!({"v": 1, "tag": tag, "asset": asset, "size": installer.len(), "sha256": sha256_hex(installer)})
        .to_string()
        .into_bytes();
    let signature = crate::tls::base64_encode(pair.sign(&manifest).as_ref());
    Ok((manifest, signature))
}

// ---- installing (only after a yes) -----------------------------------------------------

/// True when a file called `installed.marker` is beside the running program.
pub fn is_installed_build(exe: &Path) -> bool {
    exe.parent().is_some_and(|d| d.join(MARKER_FILE).is_file())
}

pub fn installer_command(path: &Path) -> (PathBuf, Vec<String>) {
    (path.to_path_buf(), INSTALLER_ARGS.iter().map(|a| a.to_string()).collect())
}

/// How the installer is started: an argv, never a shell. Tests pass their own.
pub type Launch<'a> = &'a (dyn Fn(&Path, &[String]) -> std::io::Result<()> + Sync);

pub fn spawn(path: &Path, args: &[String]) -> std::io::Result<()> {
    std::process::Command::new(path).args(args).spawn().map(|_| ())
}

fn staging_dir(parent: &Path) -> std::io::Result<PathBuf> {
    for n in 0..100 {
        let dir = parent.join(format!("bureau-update-{}-{n}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("no free staging folder"))
}

/// Verify, download, check, and start the installer. Everything is checked before a byte is
/// written to disk, and nothing is started that was not.
pub async fn install(
    get: &dyn Get,
    repo: &str,
    token: &str,
    key: Option<&[u8; 32]>,
    offer: &Release,
    exe: &Path,
    tmp: &Path,
    launch: Launch<'_>,
) -> Result<PathBuf, UpdateError> {
    if !is_installed_build(exe) {
        return refuse(UPDATE_HINT);
    }
    let Some(key) = key else { return refuse(NO_PUBLISHER) };
    if !is_installer(&offer.name) || !plain_name(&offer.name) {
        return refuse("bad asset name");
    }
    let manifest = signed_manifest(get, repo, token, key, offer).await?;
    let max = MAX_BYTES.min(manifest.size as usize + 4096);
    let data = releases::download(get, offer, token, max, DOWNLOAD_TIMEOUT).await?;
    if data.len() as u64 != manifest.size || sha256_hex(&data) != manifest.sha256 {
        return refuse("the installer is not the one the publisher signed: not installed");
    }
    let staging = staging_dir(tmp).map_err(|e| UpdateError::Io(e.to_string()))?;
    let dest = staging.join(&offer.name);
    let started = atomic::write(&dest, &data).and_then(|()| {
        let (path, args) = installer_command(&dest);
        launch(&path, &args)
    });
    if let Err(e) = started {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(UpdateError::Io(e.kind().to_string()));
    }
    Ok(dest)
}
```

Create `companion-rs/crates/bureau-core/examples/release_sign.rs`:

```rust
//! The publisher's tool for the companion's signed releases (selfupdate.rs). Run on the
//! publisher's own computer; the private key never goes in the repository or into CI logs.
//!
//!   cargo run -p bureau-core --example release_sign -- keygen <private-key-file>
//!       Writes a new Ed25519 private key (refuses to overwrite) and prints the public key as
//!       hex: build releases with BUREAU_RELEASE_PUBKEY=<that hex>.
//!
//!   cargo run -p bureau-core --example release_sign -- sign <private-key-file> <tag> <installer>
//!       Writes release-manifest.json and release-manifest.json.sig next to the installer;
//!       attach both to the GitHub release together with the installer.

use std::path::Path;

use bureau_core::selfupdate::{MANIFEST_NAME, SIGNATURE_NAME, generate_key, hex, sign_release};

fn run(args: &[String]) -> Result<(), String> {
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", file] => {
            let (private, public) = generate_key().map_err(|e| e.to_string())?;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)
                .map_err(|e| format!("couldn't create {file}: {e} (an existing key is never overwritten)"))?;
            std::io::Write::write_all(&mut f, &private).map_err(|e| e.to_string())?;
            println!("private key written to {file}: keep it secret and backed up, offline");
            println!("BUREAU_RELEASE_PUBKEY={}", hex(&public));
            Ok(())
        }
        ["sign", key, tag, installer] => {
            let private = std::fs::read(key).map_err(|e| format!("can't read {key}: {e}"))?;
            let data = std::fs::read(installer).map_err(|e| format!("can't read {installer}: {e}"))?;
            let name = Path::new(installer).file_name().and_then(|n| n.to_str()).ok_or("bad installer path")?;
            let (manifest, signature) = sign_release(&private, tag, name, &data).map_err(|e| e.to_string())?;
            let dir = Path::new(installer).parent().unwrap_or(Path::new("."));
            std::fs::write(dir.join(MANIFEST_NAME), manifest).map_err(|e| e.to_string())?;
            std::fs::write(dir.join(SIGNATURE_NAME), signature).map_err(|e| e.to_string())?;
            println!("wrote {MANIFEST_NAME} and {SIGNATURE_NAME} in {}", dir.display());
            Ok(())
        }
        _ => Err("usage: release_sign keygen <key-file> | release_sign sign <key-file> <tag> <installer>".into()),
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
```

`ring` is already a dependency of `bureau-core` (used for SHA-256 in `tls.rs`); Ed25519 comes from the same crate, no new dependency.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-core --lib -- selfupdate::'`

Expected: 17 `selfupdate` tests pass, then `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo build -p bureau-core --example release_sign'` builds the tool.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-core --all-targets -- -D warnings'
git add companion-rs/crates/bureau-core/src/selfupdate.rs companion-rs/crates/bureau-core/examples/release_sign.rs companion-rs/crates/bureau-core/src/lib.rs
git commit -m "bureau-core: signed-manifest self-update and the release signing tool

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C15: bureau self-update

The command: `self_update::run(cx, check_only, get, launch, con)` mirrors Python's `selfupdate.main`: check, say what is available, stop at `--check`; an uninstalled copy gets `UPDATE_HINT`, a build without a publisher key gets `NO_PUBLISHER`; otherwise ask (`Download and install it now? [y/N]`, only a yes proceeds) and `install`. A release signed by somebody else fails after the yes with exit 1 and starts nothing.

**Files:**
- Create: `companion-rs/crates/bureau-cli/src/self_update.rs`

- [ ] **Step 1: Write the failing tests**

In `companion-rs/crates/bureau-cli/src/main.rs` add the line `mod self_update;` after `mod run;` (order does not matter, rustfmt does not reorder `mod` lines).

Create `companion-rs/crates/bureau-cli/src/self_update.rs` with only this test module (the implementation goes above it in step 3):

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::ota::sha256_hex;
    use bureau_core::releases::{Fetched, GetError};
    use bureau_core::selfupdate::{MANIFEST_NAME, MARKER_FILE, SIGNATURE_NAME, generate_key, sign_release};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::Duration;

    struct Github(HashMap<String, Vec<u8>>);

    impl Get for Github {
        fn get<'a>(&'a self, url: &'a str, _h: &'a [(&'a str, String)], _m: usize, _t: Duration) -> Fetched<'a> {
            let a = self.0.get(url).cloned();
            Box::pin(async move { a.ok_or(GetError::Status(404)) })
        }
    }

    const REPO: &str = "o/r";

    fn dl(name: &str) -> String {
        format!("https://github.com/o/r/releases/download/v0.4.0/{name}")
    }

    /// The newest release is v0.4.0, signed with `private`.
    fn world(private: &[u8], installer: &[u8]) -> Github {
        let name = "Bureau-Setup-0.4.0.exe";
        let (manifest, sig) = sign_release(private, "v0.4.0", name, installer).unwrap();
        let sig = sig.into_bytes();
        let asset = |n: &str, body: &[u8]| serde_json::json!({"name": n, "size": body.len(), "browser_download_url": dl(n), "digest": format!("sha256:{}", sha256_hex(body))});
        let rel = serde_json::json!([{"tag_name": "v0.4.0", "html_url": "https://github.com/o/r/releases/tag/v0.4.0",
            "assets": [asset(name, installer), asset(MANIFEST_NAME, &manifest), asset(SIGNATURE_NAME, &sig)]}]);
        let mut m = HashMap::new();
        m.insert("https://api.github.com/repos/o/r/releases?per_page=30".to_string(), serde_json::to_vec(&rel).unwrap());
        m.insert(dl(name), installer.to_vec());
        m.insert(dl(MANIFEST_NAME), manifest);
        m.insert(dl(SIGNATURE_NAME), sig);
        Github(m)
    }

    struct Env {
        app: tempfile::TempDir,
        tmp: tempfile::TempDir,
        dir: tempfile::TempDir,
        exe: std::path::PathBuf,
    }

    fn env(installed: bool) -> Env {
        let app = tempfile::tempdir().unwrap();
        let exe = app.path().join("Bureau.exe");
        let e = Env { app, tmp: tempfile::tempdir().unwrap(), dir: tempfile::tempdir().unwrap(), exe };
        if installed {
            std::fs::write(e.app.path().join(MARKER_FILE), "").unwrap();
        }
        e
    }

    fn cx<'a>(e: &'a Env, key: Option<&'a [u8; 32]>) -> Context<'a> {
        Context { dir: e.dir.path(), repo: REPO, token: "", current: "0.3.0", exe: &e.exe, tmp: e.tmp.path(), key }
    }

    #[tokio::test]
    async fn up_to_date_says_so() {
        let (private, public) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::default();
        let mut c = cx(&e, Some(&public));
        c.current = "0.4.0";
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(run(&c, false, &world(&private, b"installer"), &launch, &mut con).await, 0);
        assert_eq!(con.said, ["Bureau 0.4.0 is up to date (or no release is published yet)."]);
    }

    #[tokio::test]
    async fn check_only_names_the_release_and_stops() {
        let (private, public) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::default();
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(run(&c, true, &world(&private, b"installer"), &launch, &mut con).await, 0);
        assert_eq!(con.said, ["Bureau 0.4.0 is available (you have 0.3.0): https://github.com/o/r/releases/tag/v0.4.0"]);
        assert!(con.asked.is_empty());
    }

    #[tokio::test]
    async fn only_a_yes_installs_and_the_installer_gets_the_agreed_arguments() {
        let (private, public) = generate_key().unwrap();
        for (answer, runs) in [("y", 1), ("YES", 1), ("", 0), ("n", 0), ("maybe", 0)] {
            let e = env(true);
            let mut con = Script::typing(&[answer]);
            let c = cx(&e, Some(&public));
            let launched = Mutex::new(Vec::<Vec<String>>::new());
            let launch = |_: &Path, a: &[String]| {
                launched.lock().unwrap().push(a.to_vec());
                Ok(())
            };
            assert_eq!(run(&c, false, &world(&private, b"installer"), &launch, &mut con).await, 0, "{answer:?}");
            assert_eq!(launched.lock().unwrap().len(), runs, "{answer:?}");
            if runs == 1 {
                assert_eq!(launched.lock().unwrap()[0], ["/S", "/UPDATE=1"]);
                assert!(con.output().ends_with("the installer is running; Bureau restarts when it is done"));
            }
        }
    }

    #[tokio::test]
    async fn a_copy_that_is_not_installed_is_told_how_to_update_and_not_asked() {
        let (private, public) = generate_key().unwrap();
        let e = env(false);
        let mut con = Script::typing(&["y"]);
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(run(&c, false, &world(&private, b"installer"), &launch, &mut con).await, 0);
        assert!(con.output().ends_with(UPDATE_HINT), "{}", con.output());
        assert!(con.asked.is_empty());
    }

    #[tokio::test]
    async fn a_build_without_a_publisher_key_says_so_and_does_not_ask() {
        let (private, _) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::typing(&["y"]);
        let c = cx(&e, None);
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(run(&c, false, &world(&private, b"installer"), &launch, &mut con).await, 0);
        assert!(con.output().ends_with(NO_PUBLISHER), "{}", con.output());
        assert!(con.asked.is_empty());
    }

    #[tokio::test]
    async fn a_release_signed_by_somebody_else_fails_after_the_yes_and_runs_nothing() {
        let (_, public) = generate_key().unwrap();
        let (thief, _) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::typing(&["y"]);
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("must not run");
        assert_eq!(run(&c, false, &world(&thief, b"evil"), &launch, &mut con).await, 1);
        assert!(con.output().contains("update failed: the release is not signed by Bureau's publisher key"), "{}", con.output());
    }

    #[tokio::test]
    async fn a_failed_check_is_reported_with_exit_1() {
        let (_, public) = generate_key().unwrap();
        let e = env(true);
        let mut con = Script::default();
        let mut c = cx(&e, Some(&public));
        c.repo = "not a repo";
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(run(&c, true, &Github(HashMap::new()), &launch, &mut con).await, 1);
        assert!(con.output().starts_with("update check failed: [updates] repo must be owner/name"), "{}", con.output());
    }

    #[tokio::test]
    async fn a_skipped_version_is_not_offered() {
        let (private, public) = generate_key().unwrap();
        let e = env(true);
        selfupdate::skip_version(e.dir.path(), "0.4.0").unwrap();
        let mut con = Script::default();
        let c = cx(&e, Some(&public));
        let launch = |_: &Path, _: &[String]| panic!("nothing to run");
        assert_eq!(run(&c, false, &world(&private, b"installer"), &launch, &mut con).await, 0);
        assert!(con.output().contains("is up to date"), "{}", con.output());
    }
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- self_update::'`

Expected: compile errors (`unresolved module self_update`).

- [ ] **Step 3: Write the implementation**

`companion-rs/crates/bureau-cli/src/self_update.rs`: put this above the `#[cfg(test)]` module so the file reads implementation, then tests:

```rust
//! `bureau self-update [--check]` (selfupdate.py `main`): ask GitHub, tell the person, and only
//! after a yes download, verify the publisher's signature, and start the installer.

use std::path::Path;

use bureau_core::releases::Get;
use bureau_core::selfupdate::{self, Launch, NO_PUBLISHER, UPDATE_HINT, UpdateError};

use crate::console::Console;

pub struct Context<'a> {
    pub dir: &'a Path,
    pub repo: &'a str,
    pub token: &'a str,
    /// This program's version.
    pub current: &'a str,
    /// The running program (is the installer's marker beside it?).
    pub exe: &'a Path,
    /// Where the installer is staged.
    pub tmp: &'a Path,
    /// The publisher's key compiled into this build, if any.
    pub key: Option<&'a [u8; 32]>,
}

/// Returns the exit code.
pub async fn run(
    cx: &Context<'_>,
    check_only: bool,
    get: &dyn Get,
    launch: Launch<'_>,
    con: &mut dyn Console,
) -> i32 {
    let skipped = selfupdate::load_state(cx.dir).get("skipped").and_then(|v| v.as_str().map(str::to_string));
    let offer = match selfupdate::check(get, cx.repo, cx.token, cx.current, skipped.as_deref()).await {
        Ok(o) => o,
        Err(e) => {
            con.say(&format!("update check failed: {e}"));
            return 1;
        }
    };
    let Some(offer) = offer else {
        con.say(&format!("Bureau {} is up to date (or no release is published yet).", cx.current));
        return 0;
    };
    con.say(&format!("Bureau {} is available (you have {}): {}", offer.version, cx.current, offer.page));
    if check_only {
        return 0;
    }
    if !selfupdate::is_installed_build(cx.exe) {
        con.say(UPDATE_HINT);
        return 0;
    }
    if cx.key.is_none() {
        con.say(NO_PUBLISHER);
        return 0;
    }
    let yes = con.ask("Download and install it now? [y/N] ");
    if !matches!(yes.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        return 0;
    }
    match selfupdate::install(get, cx.repo, cx.token, cx.key, &offer, cx.exe, cx.tmp, launch).await {
        Ok(_) => {
            con.say("the installer is running; Bureau restarts when it is done");
            0
        }
        Err(e @ (UpdateError::Release(_) | UpdateError::Refused(_) | UpdateError::Io(_))) => {
            con.say(&format!("update failed: {e}"));
            1
        }
    }
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau -- self_update::'`

Expected: 8 `self_update` tests pass.

- [ ] **Step 5: Format, lint and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --bin bureau'
git add companion-rs/crates/bureau-cli/src/self_update.rs companion-rs/crates/bureau-cli/src/main.rs
git commit -m "bureau-cli: bureau self-update

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C16: Wire the commands

`main.rs` gets the five commands (`pair`, `update`, `check-update`, `board-info`, `self-update`) and the helpers that build their context (`github_token`, `pair_command`, `update_command`, `self_update_command`, `exit_code`). The `mod` lines were added by C7 to C15; the diff below is what remains. After this task the whole workspace is warning-free again.

**Files:**
- Modify: `companion-rs/crates/bureau-cli/src/main.rs`

- [ ] **Step 1: Write a failing check**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy -p bureau-cli --all-targets -- -D warnings'`

Expected: PASS now but with `dead_code` warnings for the unused modules (that is what this task removes). Then run `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo run -q -p bureau-cli -- pair --help'` and expect `error: unrecognized subcommand 'pair'`.

- [ ] **Step 2: Apply the diff to `main.rs`**

```diff
--- a/companion-rs/crates/bureau-cli/src/main.rs
+++ b/companion-rs/crates/bureau-cli/src/main.rs
@@ -9,11 +9,14 @@
 mod self_update;
 mod run;
 
+use bureau_core::board_info;
 use bureau_core::config::{self, BoardConfig};
 use bureau_core::credentials;
 use bureau_core::link;
 use bureau_core::paths::config_dir;
 use bureau_core::protocol::{Hello, Message, Reply, classify_reply, hello};
+use bureau_core::secrets::secret_value;
+use bureau_core::{selfupdate, updates};
 
 #[derive(Parser)]
 #[command(name = "bureau", version, about = "Bureau desk display companion")]
@@ -36,6 +39,37 @@
     Run,
     /// Show what this computer supports
     Doctor,
+    /// Pair this computer with the board (type the code it shows)
+    Pair {
+        /// What the board shows for this computer (default: this computer's name)
+        #[arg(long)]
+        name: Option<String>,
+    },
+    /// Send new firmware to the board over Wi-Fi (the board asks you first)
+    Update {
+        /// The firmware file (bureau.bin)
+        file: std::path::PathBuf,
+        /// Install even if the image is older than the board's firmware
+        #[arg(long)]
+        force: bool,
+        /// Don't ask the board which firmware it runs after it restarts
+        #[arg(long)]
+        no_verify: bool,
+    },
+    /// Look for newer firmware on GitHub Releases (installs nothing)
+    CheckUpdate {
+        /// The board's firmware version (default: its last report to the companion)
+        #[arg(long)]
+        board_version: Option<String>,
+    },
+    /// The board's memory, uptime and Wi-Fi, from its last report
+    BoardInfo,
+    /// Check GitHub Releases for a newer installer (asks before installing)
+    SelfUpdate {
+        /// Only say whether there is one
+        #[arg(long)]
+        check: bool,
+    },
 }
 
 fn computer_name() -> String {
@@ -90,6 +124,19 @@
     match cli.command {
         Some(Command::Probe) => probe(&dir, &host, port).await,
         Some(Command::Doctor) => doctor::doctor(&dir, &cfg),
+        Some(Command::BoardInfo) => {
+            let (text, ok) = board_info::report(&board_info::diag_path(&dir), board_info::unix_now());
+            println!("{text}");
+            exit_code(i32::from(!ok))
+        }
+        Some(Command::Pair { name }) => pair_command(&dir, &cfg, &host, name.as_deref(), cli.host.is_some(), cli.port).await,
+        Some(Command::Update { file, force, no_verify }) => update_command(&dir, &host, port, &file, force, !no_verify).await,
+        Some(Command::CheckUpdate { board_version }) => {
+            let get = github_http::GithubHttp::new();
+            let code = firmware::check_update(&dir, &cfg, &get, &github_token(), board_version.as_deref(), &mut console::Stdio).await;
+            exit_code(code)
+        }
+        Some(Command::SelfUpdate { check }) => self_update_command(&dir, &cfg, check).await,
         None | Some(Command::Run) => {
             let board = BoardConfig {
                 host,
@@ -99,6 +146,97 @@
             run::run(&dir, &board, &cfg).await
         }
     }
+}
+
+fn exit_code(code: i32) -> std::process::ExitCode {
+    std::process::ExitCode::from(u8::try_from(code).unwrap_or(1))
+}
+
+/// $BUREAU_GITHUB_TOKEN, else the keychain's `github-token`: lets the releases of a private
+/// repository be read. Never printed.
+fn github_token() -> String {
+    let Some(secret) = bureau_core::secrets::by_name("github") else { return String::new() };
+    let stored = bureau_core::system_keyring().and_then(|k| k.get(secret.keyring_user).ok().flatten());
+    secret_value(std::env::var(secret.env).ok(), stored)
+}
+
+async fn pair_command(
+    dir: &std::path::Path,
+    cfg: &config::Config,
+    host: &str,
+    name: Option<&str>,
+    host_given: bool,
+    port_given: Option<u16>,
+) -> std::process::ExitCode {
+    let Some(keyring) = bureau_core::system_keyring() else {
+        eprintln!("this build has no OS keychain on this platform yet: pairing can't save the token here");
+        return std::process::ExitCode::FAILURE;
+    };
+    let computer = computer_name();
+    let options = pair::Options {
+        host: host_given.then_some(host),
+        port: port_given,
+        name,
+        cfg_host: &cfg.board.host,
+        cfg_tls_port: cfg.board.tls_port,
+        version: env!("CARGO_PKG_VERSION"),
+        os: os_name(),
+        computer: &computer,
+    };
+    let find = || -> futures_util::future::BoxFuture<'static, Vec<bureau_core::mdns::Found>> {
+        Box::pin(bureau_core::mdns::discover(std::time::Duration::from_secs(2)))
+    };
+    exit_code(pair::run(&options, dir, &keyring, &mut console::Stdio, &find).await)
+}
+
+async fn update_command(
+    dir: &std::path::Path,
+    host: &str,
+    port: u16,
+    file: &std::path::Path,
+    force: bool,
+    verify: bool,
+) -> std::process::ExitCode {
+    let creds = match credentials::load(dir) {
+        Ok(c) => c,
+        Err(e) => {
+            eprintln!("credentials: {e}");
+            return std::process::ExitCode::FAILURE;
+        }
+    };
+    let computer = computer_name();
+    let params = firmware::UpdateParams {
+        host,
+        port,
+        file,
+        force,
+        verify,
+        computer: &computer,
+        version: env!("CARGO_PKG_VERSION"),
+        poll: firmware::UpdateParams::POLL,
+        verify_within: firmware::UpdateParams::VERIFY_WITHIN,
+        verify_every: firmware::UpdateParams::VERIFY_EVERY,
+    };
+    let cancel = std::sync::atomic::AtomicBool::new(false);
+    exit_code(firmware::update(&params, &creds, &mut console::Stdio, &cancel).await)
+}
+
+async fn self_update_command(dir: &std::path::Path, cfg: &config::Config, check: bool) -> std::process::ExitCode {
+    let settings = updates::Settings::from_config(cfg);
+    let exe = std::env::current_exe().unwrap_or_default();
+    let tmp = std::env::temp_dir();
+    let (token, key) = (github_token(), selfupdate::publisher_key());
+    let cx = self_update::Context {
+        dir,
+        repo: &settings.repo,
+        token: &token,
+        current: env!("CARGO_PKG_VERSION"),
+        exe: &exe,
+        tmp: &tmp,
+        key: key.as_ref(),
+    };
+    let get = github_http::GithubHttp::new();
+    exit_code(self_update::run(&cx, check, &get, &selfupdate::spawn, &mut console::Stdio).await)
 }
 
 const HELLO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
```

(`main.rs` on `dev` was reshaped by the hardening commit: `fn main` builds a runtime and calls `real_main`. The diff's `+` lines go into `real_main`'s `match cli.command`; the hunk header may need a few lines of fuzz.)

- [ ] **Step 3: Run everything for the CLI**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli'`

Expected: PASS. Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy --workspace --all-targets -- -D warnings'` Expected: no warnings. Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo run -q -p bureau-cli -- --help'` Expected: usage text lists `pair`, `update`, `check-update`, `board-info`, `self-update`.

- [ ] **Step 4: Commit**

```bash
git add companion-rs/crates/bureau-cli/src/main.rs
git commit -m "bureau-cli: pair, update, check-update, board-info and self-update commands

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C17: Python mock board: an OTA endpoint

The Python mock board had no OTA. A reference the Rust companion is tested against must speak the update protocol, so this task adds `MockOta`: an HTTPS thread server on `--ota-port` (the WebSocket server cannot read request bodies, so it is a separate port, sharing the TLS certificate) that implements `POST /update/request`, `GET /update/status`, `POST /update` as `ota.c`/`ota_ask.c` do: token 401, header validation 400, busy 409, cooldown 429, a single-use grant (403 on reuse), version, sha and downgrade checks (400), image magic and slot size, and the answer "updated; the board is restarting". Knobs: `--ota-answer` (allow/deny), `--ota-answer-after` (status polls before answering), `--no-ota-confirm`, `--ota-legacy` (404 on `/update/request` and the upload itself waits), `--ota-rollback` (the board comes back with the old firmware); `--firmware` sets the version the welcome message reports and, after an install, the new one. This is the one change to `companion/` in stage C (the mock is test tooling, not the shipped companion).

**Files:**
- Modify: `companion/src/bureau/tools/mock_board.py`
- Create: `companion/tests/test_mock_ota.py`

- [ ] **Step 1: Write the failing tests**

Create `companion/tests/test_mock_ota.py`:

```python
"""The mock board's update endpoints behave as firmware/main/ota.c and ota_ask.c do, so the Rust
companion's tests (companion-rs, tests/mock_board.rs) and the Python client are held to the same
board. Each test drives the mock with the Python client (`bureau.ota`), which is known good."""

import hashlib

import pytest
import websockets

from bureau import ota, protocol
from bureau.board import BoardLink
from bureau.protocol import Message
from bureau.tools.mock_board import DESC_END, MockBoard, MockOta, make_identity, server_context

TOKEN = "t" * 64


def image(version: str, size: int = 4096) -> bytes:
    data = bytearray(size)
    data[0] = ota.ESP_IMAGE_MAGIC
    data[32:36] = (0xABCD5432).to_bytes(4, "little")
    data[48:48 + len(version)] = version.encode()
    return bytes(data)


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


@pytest.fixture
def board_id(tmp_path):
    crt, key = make_identity(tmp_path / "board", "board", "bureau")
    return crt.read_text(), crt, key


def start(board_id, **knobs):
    pem, crt, key = board_id
    board = MockBoard(TOKEN, quiet=True)
    board.firmware = "0.3.17"
    mock = MockOta(board, **knobs)
    server = mock.serve("127.0.0.1", 0, server_context(crt, key))
    link = BoardLink("127.0.0.1", 1, server.server_address[1], token=TOKEN, cert=pem)
    return board, mock, link, server


def ask(link, **kw):
    return ota.ask_board(link, sleep=lambda s: None, **kw)


def test_the_whole_conversation_installs_and_the_board_comes_back_on_the_new_firmware(board_id):
    board, mock, link, server = start(board_id, answer_after=2)
    im = image("0.3.18")
    asked = ask(link, version="0.3.18", computer="LAPTOP", sha256=sha(im))
    assert asked.kind == "allowed" and len(asked.grant) == 16
    assert mock.paths == ["POST /update/request", "GET /update/status", "GET /update/status"]   # allowed on the 2nd poll
    assert mock.requests[0]["x-bureau-computer"] == "LAPTOP"
    posted = ota.post_image(link, im, grant=asked.grant)
    assert posted.kind == "installed" and "restarting" in posted.message
    assert mock.installed == [{"version": "0.3.18", "sha256": sha(im)}]
    assert board.firmware == "0.3.18"
    server.shutdown()


def test_what_is_tapped_is_what_the_client_hears(board_id):
    for answer, kind in [("deny", "denied"), ("timeout", "timeout")]:
        _, mock, link, server = start(board_id, answer=answer)
        assert ask(link, version="0.3.18").kind == kind
        server.shutdown()


def test_nobody_answering_leaves_the_question_open_and_a_second_one_is_busy(board_id):
    _, mock, link, server = start(board_id, answer="never")
    link_two = link
    first = ota._call(link, "POST", "/update/request", {"X-Bureau-Version": "0.3.18"}, b"")
    assert first[0] == 200 and '"state": "asking"' in first[1]
    assert ota._call(link_two, "POST", "/update/request", {"X-Bureau-Version": "0.3.18"}, b"")[0] == 409
    assert ask(link_two, version="0.3.18").kind == "busy"
    server.shutdown()


def test_a_refusal_is_followed_by_a_cooldown_when_the_board_has_one(board_id):
    _, mock, link, server = start(board_id, answer="deny", cooldown=True)
    assert ask(link, version="0.3.18").kind == "denied"
    assert ask(link, version="0.3.18").kind == "cooldown"
    server.shutdown()


def test_a_wrong_token_is_401_and_changes_nothing(board_id):
    board, mock, link, server = start(board_id)
    bad = BoardLink("127.0.0.1", 1, link.tls_port, token="x" * 64, cert=link.cert)
    assert ota._call(bad, "POST", "/update/request", {}, b"")[0] == 401
    assert ota.post_image(bad, image("0.3.18"), grant="0123456789abcdef").kind == "rejected"
    assert mock.installed == [] and mock.requests == []
    server.shutdown()


def test_odd_headers_are_refused_before_a_question_is_opened(board_id):
    _, mock, link, server = start(board_id)
    assert ota._call(link, "POST", "/update/request", {"X-Bureau-Version": "1 2"}, b"")[0] == 400
    assert ota._call(link, "POST", "/update/request", {"X-Bureau-Sha256": "abc"}, b"")[0] == 400
    assert mock.requests == []
    server.shutdown()


def test_a_grant_works_once_and_only_for_its_own_question(board_id):
    _, mock, link, server = start(board_id)
    im = image("0.3.18")
    grant = ask(link, version="0.3.18", sha256=sha(im)).grant
    assert ota.post_image(link, im, grant="f" * 16).kind == "rejected"
    assert ota.post_image(link, im, grant=grant).kind == "installed"
    again = ota.post_image(link, im, grant=grant)
    assert again.kind == "rejected" and "not allowed on the board" in again.message
    server.shutdown()


def test_a_grant_that_was_denied_or_never_answered_takes_no_image(board_id):
    for answer in ("deny", "never"):
        _, mock, link, server = start(board_id, answer=answer)
        r = ota._call(link, "POST", "/update/request", {}, b"")
        grant = __import__("json").loads(r[1])["id"]
        refused = ota.post_image(link, image("0.3.18"), grant=grant)
        assert refused.kind == "rejected" and "not allowed on the board" in refused.message
        assert mock.installed == []
        server.shutdown()


def test_the_image_must_be_the_one_that_was_approved(board_id):
    _, mock, link, server = start(board_id)
    im = image("0.3.18")
    grant = ask(link, version="0.3.18", sha256=sha(im)).grant
    other_version = ota.post_image(link, image("0.3.19"), grant=grant)
    assert other_version.kind == "rejected" and "differs from the approved version" in other_version.message
    grant = ask(link, version="0.3.18", sha256=sha(im)).grant
    other_bytes = ota.post_image(link, image("0.3.18", 8192), grant=grant)
    assert other_bytes.kind == "rejected" and "SHA-256 differs" in other_bytes.message
    assert mock.installed == []
    server.shutdown()


def test_a_downgrade_needs_the_person_to_approve_it_on_the_board(board_id):
    board, mock, link, server = start(board_id)
    old = image("0.3.10")
    grant = ask(link, version="0.3.10").grant
    refused = ota.post_image(link, old, grant=grant)
    assert refused.kind == "rejected" and "older than this firmware" in refused.message
    forced = ask(link, version="0.3.10", force=True).grant
    assert ota.post_image(link, old, grant=forced, force=True).kind == "installed"
    assert board.firmware == "0.3.10"
    # --force on an upload whose grant didn't ask for it is refused whatever the image is.
    grant = ask(link, version="0.3.20").grant
    no = ota.post_image(link, image("0.3.20"), grant=grant, force=True)
    assert no.kind == "rejected" and "downgrade was not approved" in no.message
    server.shutdown()


def test_images_that_cannot_be_firmware_are_refused(board_id):
    _, mock, link, server = start(board_id, confirm=False, slot_bytes=10_000)
    assert ota.post_image(link, b"\xe9" * 100).kind == "rejected"             # too small to have a descriptor
    assert ota.post_image(link, image("0.3.18", 20_000)).kind == "rejected"   # bigger than the slot
    junk = b"MZ" + b"\0" * 5000
    bad = ota.post_image(link, junk)
    assert bad.kind == "rejected" and "not a valid firmware image" in bad.message
    assert mock.installed == []
    assert DESC_END == 288
    server.shutdown()


def test_with_confirmation_off_the_image_is_taken_without_a_grant(board_id):
    board, mock, link, server = start(board_id, confirm=False)
    asked = ask(link, version="0.3.18")
    assert asked.kind == "allowed"                       # the board allows at once
    assert ota.post_image(link, image("0.3.18")).kind == "installed"
    assert board.firmware == "0.3.18"
    server.shutdown()


def test_an_older_companion_that_never_asks_waits_on_the_boards_question(board_id):
    _, mock, link, server = start(board_id, answer="deny")
    refused = ota.post_image(link, image("0.3.18"))
    assert refused.kind == "rejected" and "refused on the board" in refused.message
    server.shutdown()
    board, mock, link, server = start(board_id, answer="allow")
    assert ota.post_image(link, image("0.3.18")).kind == "installed"
    server.shutdown()


def test_firmware_from_before_the_question_answers_404_to_it(board_id):
    board, mock, link, server = start(board_id, legacy=True, confirm=False)
    assert ask(link, version="0.3.18").kind == "unsupported"
    assert ota.post_image(link, image("0.3.18")).kind == "installed"
    server.shutdown()


def test_a_new_firmware_that_cannot_join_wifi_leaves_the_board_on_the_old_one(board_id):
    board, mock, link, server = start(board_id, rollback=True)
    grant = ask(link, version="0.3.18").grant
    assert ota.post_image(link, image("0.3.18"), grant=grant).kind == "installed"   # the upload was taken...
    assert mock.installed[0]["version"] == "0.3.18"
    assert board.firmware == "0.3.17"                                              # ...and then it rolled back
    server.shutdown()


async def test_welcome_names_the_firmware_the_board_runs():
    board = MockBoard("t", quiet=True)
    board.firmware = "0.3.18"
    server = await websockets.serve(board.handler, "127.0.0.1", 0)
    port = server.sockets[0].getsockname()[1]
    async with websockets.connect(f"ws://127.0.0.1:{port}") as ws:
        await ws.send(Message("hello", {"token": "t", "companion": {"name": "test"}}).encode())
        welcome = protocol.decode(await ws.recv())
    assert welcome.type == "welcome" and welcome.data["firmware"] == "0.3.18"
    server.close()
```

- [ ] **Step 2: Run to verify it fails**

Run (from `companion\`): `uv run pytest tests/test_mock_ota.py -q`

Expected: FAIL at import (`cannot import name 'MockOta'`).

- [ ] **Step 3: Apply the change to the mock board**

`mock_board.py` uses CRLF line endings in the repository; apply the diff by intent and keep CRLF.

```diff
--- a/companion/src/bureau/tools/mock_board.py
+++ b/companion/src/bureau/tools/mock_board.py
@@ -497,6 +497,7 @@
         self.quiet = quiet
         self.art_max = art_max            # advertised in `welcome`; None = an older board
         self.diag = diag                  # sent once right after `welcome`, when given
+        self.firmware = "mock"            # the firmware version `welcome` names (an install changes it)
         self.ws = None                    # the companion's connection, for tests that send actions
         self.results: list[dict] | deque[dict] = [] if capture_limit is None else deque(maxlen=capture_limit)
         self.received: list[Message] | deque[Message] = [] if capture_limit is None else deque(maxlen=capture_limit)
@@ -606,7 +607,7 @@
         self.hello = first
         self.log(f"hello from {c.get('name')} {c.get('version')} on {c.get('os')}")
         self.log("capabilities:", ", ".join(first.data.get("capabilities", [])))
-        welcome = {"firmware": "mock", "screen": {"w": 800, "h": 480}}
+        welcome = {"firmware": self.firmware, "screen": {"w": 800, "h": 480}}
         if self.art_max is not None:
             welcome["art_max"] = self.art_max
         await ws.send(Message("welcome", welcome).encode())
@@ -742,6 +743,199 @@
     return ctx
 
 
+# ---- firmware updates over HTTPS (ota.c, ota_ask.c) ------------------------------------------------
+# The firmware serves these on the same TLS port as the WebSocket (esp_http_server). A websockets
+# server can't read a request body, so the mock serves them on a port of their own.
+
+ESP_IMAGE_MAGIC = 0xE9
+DESC_OFFSET, DESC_END = 32, 32 + 256       # esp_app_desc_t follows the first segment header
+OTA_SLOT_BYTES = 7 * 2**20                 # partitions.csv: two 7 MB slots
+_OTA_VERSION = re.compile(r"[0-9A-Za-z.+_-]{1,31}")
+_OTA_SHA256 = re.compile(r"[0-9a-f]{64}")
+
+
+def _image_version(image: bytes) -> str:
+    raw = image[DESC_OFFSET + 16:DESC_OFFSET + 48].split(b"\0", 1)[0]
+    return raw.decode("ascii", "replace")
+
+
+def _version_key(text: str) -> tuple[int, ...]:
+    return tuple(int(n) for n in re.findall(r"\d+", text)[:3])
+
+
+class MockOta:
+    """The board's update endpoints, as firmware/main/ota.c and ota_ask.c answer them.
+
+    The conversation (ota.py): `POST /update/request` opens a question and answers its id;
+    `GET /update/status` (header `X-Bureau-Grant`) says where it stands; `POST /update` with that
+    grant installs the image. What a person does on the board is scripted, not timed, so tests
+    don't sleep: `answer` is what they tap ("allow", "deny", "timeout", or "never" for no answer)
+    once `answer_after` status polls have been made.
+
+    `confirm=False` is the board's "Confirm updates" setting off: no question, the image is taken.
+    `legacy=True` is firmware from before the question: `/update/request` answers 404.
+    `rollback=True` is a new firmware that can't get onto Wi-Fi: the board answers the upload
+    "updated" and then comes back on the old one (the bootloader's rollback). `cooldown=True`
+    answers 429 to a request made right after a refusal. Nothing real is written anywhere.
+    """
+
+    def __init__(self, board: "MockBoard", *, answer: str = "allow", answer_after: int = 0,
+                 confirm: bool = True, legacy: bool = False, rollback: bool = False,
+                 cooldown: bool = False, slot_bytes: int = OTA_SLOT_BYTES, wait_s: int = 60) -> None:
+        self.board = board
+        self.answer, self.answer_after = answer, answer_after
+        self.confirm, self.legacy, self.rollback, self.cooldown = confirm, legacy, rollback, cooldown
+        self.slot_bytes, self.wait_s = slot_bytes, wait_s
+        self.requests: list[dict[str, str]] = []      # headers of each /update/request, lower-case names
+        self.installed: list[dict[str, str]] = []     # {"version", "sha256"} of each image taken
+        self.refused: list[str] = []                  # why each upload was refused
+        self.paths: list[str] = []                    # "METHOD /path" of everything asked
+        self._id: str | None = None
+        self._state = "unknown"
+        self._polls = 0
+        self._spent = False
+        self._refused_at_request = False
+        self._asked: dict[str, str] = {}
+        self._allow_downgrade = False
+
+    # -- the question ---------------------------------------------------------------------
+    def _settle(self) -> None:
+        if self._state != "asking" or self._polls < self.answer_after:
+            return
+        self._state = {"allow": "allowed", "deny": "denied", "timeout": "timeout"}.get(self.answer, "asking")
+
+    def _request(self, headers: dict[str, str]) -> tuple[int, str]:
+        version, sha = headers.get("x-bureau-version"), headers.get("x-bureau-sha256")
+        if version is not None and not _OTA_VERSION.fullmatch(version):
+            return 400, "invalid X-Bureau-Version"
+        if sha is not None and not _OTA_SHA256.fullmatch(sha):
+            return 400, "invalid X-Bureau-Sha256"
+        if self._state == "asking":
+            return 409, "another update is waiting for an answer on the board"
+        if self.cooldown and self._refused_at_request:
+            return 429, "the board refused a moment ago; try again in a little while"
+        self.requests.append(dict(headers))
+        self._asked = {"version": version or "", "sha256": sha or ""}
+        self._allow_downgrade = headers.get("x-bureau-force") == "1"
+        self._id = "%016x" % (0x1234_5678_9ABC_DEF0 + len(self.requests))
+        self._polls, self._spent = 0, False
+        self._state = "allowed" if not self.confirm else "asking"
+        if self._state == "asking":
+            self._settle()
+        self._refused_at_request = self._state in ("denied", "timeout")
+        return 200, json.dumps({"id": self._id, "state": self._state, "wait_s": self.wait_s}) + "\n"
+
+    def _status(self, headers: dict[str, str]) -> tuple[int, str]:
+        if headers.get("x-bureau-grant") != self._id:
+            return 200, json.dumps({"state": "unknown", "remaining_s": 0}) + "\n"
+        self._polls += 1
+        self._settle()
+        self._refused_at_request = self._state in ("denied", "timeout")
+        left = self.wait_s if self._state == "asking" else 0
+        return 200, json.dumps({"state": self._state, "remaining_s": left}) + "\n"
+
+    # -- the image --------------------------------------------------------------------------
+    def _admit(self, headers: dict[str, str]) -> str | None:
+        """None when the image may be taken, else why not (403)."""
+        forced = headers.get("x-bureau-force") == "1"
+        grant = headers.get("x-bureau-grant")
+        if grant is not None:
+            if grant != self._id or self._state != "allowed" or self._spent:
+                return "not allowed on the board (ask again)"
+            self._spent = True
+            allow_downgrade = self._allow_downgrade
+        elif self.confirm or forced:
+            # A companion from before the question: the board asks on its own and holds the request.
+            if self.answer != "allow":
+                return {"deny": "refused on the board"}.get(self.answer, "nobody answered on the board")
+            allow_downgrade, self._asked = forced, {"version": "", "sha256": ""}
+        else:
+            allow_downgrade = False
+        if forced and not allow_downgrade:
+            return "downgrade was not approved on the board"
+        self._allow_downgrade = allow_downgrade
+        return None
+
+    def _install(self, headers: dict[str, str], image: bytes) -> tuple[int, str]:
+        import hashlib
+
+        if len(image) < DESC_END or len(image) > self.slot_bytes:
+            return self._no(400, "wrong size for a firmware file")
+        why = self._admit(headers)
+        if why:
+            return self._no(403, why)
+        if image[0] != ESP_IMAGE_MAGIC:
+            return self._no(400, "not a valid firmware image")
+        theirs = _image_version(image)
+        expected = self._asked.get("version", "")
+        if expected and theirs != expected:
+            return self._no(400, "firmware version differs from the approved version")
+        if not self._allow_downgrade and _version_key(theirs) < _version_key(self.board.firmware):
+            return self._no(400, "older than this firmware: request downgrade approval with bureau update --force")
+        digest = hashlib.sha256(image).hexdigest()
+        if self._asked.get("sha256") and digest != self._asked["sha256"]:
+            return self._no(400, "firmware SHA-256 differs from the approved digest")
+        self.installed.append({"version": theirs, "sha256": digest})
+        if not self.rollback:
+            self.board.firmware = theirs
+        self._state = "unknown"
+        return 200, "updated; the board is restarting\n"
+
+    def _no(self, status: int, why: str) -> tuple[int, str]:
+        self.refused.append(why)
+        return status, why + "\n"
+
+    # -- HTTP ---------------------------------------------------------------------------------
+    def handle(self, method: str, path: str, headers: dict[str, str], body: bytes) -> tuple[int, str]:
+        self.paths.append(f"{method} {path}")
+        import secrets
+
+        token = headers.get("x-bureau-token", "")
+        if not secrets.compare_digest(token.encode(), self.board.token.encode()):
+            return 401, "unauthorized\n"
+        if (method, path) == ("POST", "/update/request") and not self.legacy:
+            return self._request(headers)
+        if (method, path) == ("GET", "/update/status") and not self.legacy:
+            return self._status(headers)
+        if (method, path) == ("POST", "/update"):
+            return self._install(headers, body)
+        return 404, "not found\n"
+
+    def serve(self, host: str, port: int, ctx: ssl.SSLContext):
+        """Starts the HTTPS server on a daemon thread; returns it (`.server_address`, `.shutdown()`)."""
+        import threading
+        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
+
+        mock = self
+
+        class Handler(BaseHTTPRequestHandler):
+            protocol_version = "HTTP/1.1"
+
+            def log_message(self, *args) -> None:
+                pass
+
+            def _go(self) -> None:
+                length = int(self.headers.get("Content-Length") or 0)
+                body = self.rfile.read(length) if 0 < length <= 16 * 2**20 else b""
+                headers = {k.lower(): v for k, v in self.headers.items()}
+                status, text = mock.handle(self.command, self.path, headers, body)
+                data = text.encode()
+                self.send_response(status)
+                self.send_header("Content-Length", str(len(data)))
+                self.send_header("Connection", "close")
+                self.end_headers()
+                self.wfile.write(data)
+                self.close_connection = True
+
+            do_GET = do_POST = _go
+
+        server = ThreadingHTTPServer((host, port), Handler)
+        server.socket = ctx.wrap_socket(server.socket, server_side=True)
+        server.daemon_threads = True
+        threading.Thread(target=server.serve_forever, daemon=True).start()
+        return server
+
+
 def main() -> None:
     ap = argparse.ArgumentParser(description="Fake Bureau board for testing")
     ap.add_argument("--port", type=int, default=8765)
@@ -752,6 +946,7 @@
     ap.add_argument("--tap-every", type=float, default=0, help="send a fake media tap every N seconds")
     ap.add_argument("--art-max", type=int, default=352, help="art_max in welcome (0: leave it out, like old firmware)")
     ap.add_argument("--diag", action="store_true", help="send a sample `diag` after welcome")
+    ap.add_argument("--firmware", default="mock", help="the firmware version `welcome` names (an update changes it)")
     ap.add_argument("--pair-code", help="use this 6-digit pairing code (pass --plaintext to bureau pair when TLS is off)")
     ap.add_argument("--tls", action="store_true",
                     help="serve wss:// with a throwaway certificate like the board's (needs `cryptography`); "
@@ -759,12 +954,23 @@
     ap.add_argument("--tls-dir", type=Path,
                     help="with --tls: write the throwaway identity here (board.crt, board.keyfile) "
                          "instead of a new temporary folder, so a test can pin board.crt")
+    ota = ap.add_argument_group("firmware updates (need --tls)")
+    ota.add_argument("--ota-port", type=int, help="also serve the update endpoints (ota.c) over HTTPS on this port")
+    ota.add_argument("--ota-answer", choices=("allow", "deny", "timeout", "never"), default="allow",
+                     help="what is tapped on the 'Allow?' question (default allow)")
+    ota.add_argument("--ota-answer-after", type=int, default=0, help="status polls before the answer arrives")
+    ota.add_argument("--no-ota-confirm", action="store_true", help="the Confirm updates setting off: no question")
+    ota.add_argument("--ota-legacy", action="store_true", help="firmware from before the question (404 to /update/request)")
+    ota.add_argument("--ota-rollback", action="store_true", help="the new firmware can't join Wi-Fi: the board comes back on the old one")
     args = ap.parse_args()
+    if args.ota_port and not args.tls:
+        ap.error("--ota-port needs --tls (the board's updates are HTTPS only)")
 
     async def serve() -> None:
         board = MockBoard(args.token, args.tap_every, art_max=args.art_max or None,
                           diag=SAMPLE_DIAG if args.diag else None, capture_limit=500)
         board.pair_code = args.pair_code
+        board.firmware = args.firmware
         ctx = None
         if args.tls:
             import tempfile
@@ -775,6 +981,11 @@
             crt, key = make_identity(folder)
             ctx = server_context(crt, key)
             print(f"certificate fingerprint {tls.fingerprint(crt.read_text())}")
+        if args.ota_port:
+            updates = MockOta(board, answer=args.ota_answer, answer_after=args.ota_answer_after,
+                              confirm=not args.no_ota_confirm, legacy=args.ota_legacy, rollback=args.ota_rollback)
+            updates.serve(args.host, args.ota_port, ctx)
+            print(f"update endpoints on https://{args.host}:{args.ota_port}")
         async with websockets.serve(board.handler, args.host, args.port, ssl=ctx):
             print(f"mock board on {'wss' if ctx else 'ws'}://{args.host}:{args.port}/ws")
             await asyncio.Future()
```

- [ ] **Step 4: Run to verify it passes**

Run (from `companion\`): `uv run pytest -q`

Expected: all pass, including 16 in `tests/test_mock_ota.py` and the existing mock board, TLS, pairing and end-to-end tests unchanged.

- [ ] **Step 5: Commit**

```bash
git add companion/src/bureau/tools/mock_board.py companion/tests/test_mock_ota.py
git commit -m "mock board: OTA endpoint (ask, grant, upload, rollback) for the Rust companion's tests

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C18: Rust parity tests against the Python mock board

The ignored tests start the real Python mock board (`uv run bureau-mock-board --tls --ota-port ...`) and drive the Rust library against it at library level (an in-memory keychain, so the Credential Manager is never touched): pairing agrees with the mock (the fingerprint the Rust side shows equals the one the mock prints; a wrong code is `bad_code`; the welcome reports the firmware; reusing a closed window is `pair_closed`); an update is asked, allowed, installed, and the board then runs the new firmware; deny; downgrade refused and `--force`; a legacy board; a rollback seen as the old firmware; a different certificate gets neither the token nor the image. `tests/common/mod.rs` is the shared mock launcher that `mock_board.rs` is refactored onto.

**Files:**
- Create: `companion-rs/crates/bureau-cli/tests/common/mod.rs`
- Modify: `companion-rs/crates/bureau-cli/tests/mock_board.rs`
- Create: `companion-rs/crates/bureau-cli/tests/mock_pair_update.rs`

These are tests only, so the usual order is reversed on purpose: the mock board (C17) already implements everything, and the tests prove the Rust side agrees with it. Step 3 is the run that counts.

- [ ] **Step 1: Write the tests**

Create `companion-rs/crates/bureau-cli/tests/common/mod.rs`:

```rust
//! Starting the Python mock board as a separate process, for the tests that run against it.
//! Needs uv: BUREAU_MOCK_BOARD overrides the command (default:
//! `uv run --project <repo>/companion bureau-mock-board`).

#![allow(dead_code)] // each test file uses part of this

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Kills the child on drop. On Unix the mock board (`group`) runs in its own process group and
/// the whole group goes: `uv run` starts python as a child, and one left behind would hold the
/// test's pipes open forever. The companion is killed by its pid alone, never as a group.
pub struct Kill {
    pub child: Child,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub group: bool,
}

impl Drop for Kill {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.group {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", self.child.id())])
                .status();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Mock {
    pub proc: Kill,
    /// The WebSocket port (wss).
    pub port: u16,
    /// The update endpoints' port (https), when asked for.
    pub ota_port: Option<u16>,
    pub tls_dir: PathBuf,
    /// Everything the mock has printed so far.
    pub lines: Vec<String>,
    rx: mpsc::Receiver<String>,
}

impl Mock {
    /// The fingerprint the mock printed for its certificate (`AB12 CD34 ...`).
    pub fn fingerprint(&self) -> String {
        self.lines
            .iter()
            .find_map(|l| l.strip_prefix("certificate fingerprint "))
            .expect("the mock prints its fingerprint")
            .trim()
            .to_string()
    }

    /// Reads whatever the mock has printed since, waiting `wait` for more.
    pub fn drain(&mut self, wait: Duration) {
        let until = Instant::now() + wait;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            match self.rx.recv_timeout(left.min(Duration::from_millis(100))) {
                Ok(l) => self.lines.push(l),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(_) => break,
            }
        }
    }
}

/// Starts the mock over TLS in `dir` with `extra` arguments and waits until it is listening.
pub fn start_mock(dir: &std::path::Path, ota: bool, extra: &[&str]) -> Mock {
    let tls_dir = dir.join("tls");
    let port = free_port();
    let ota_port = ota.then(free_port);
    let cmd = std::env::var("BUREAU_MOCK_BOARD").unwrap_or_else(|_| {
        format!("uv run --project {} bureau-mock-board", repo().join("companion").display())
    });
    let mut parts = cmd.split_whitespace();
    let mut mock = Command::new(parts.next().unwrap());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut mock, 0);
    mock.args(parts)
        .args(["--tls", "--tls-dir"])
        .arg(&tls_dir)
        .args(["--port", &port.to_string()])
        .args(extra)
        .env("PYTHONUNBUFFERED", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    if let Some(p) = ota_port {
        mock.args(["--ota-port", &p.to_string()]);
    }
    let mut proc = Kill { child: mock.spawn().expect("start the mock board"), group: true };
    let (tx, rx) = mpsc::channel::<String>();
    let stdout = proc.child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut lines = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60); // the first `uv run` may sync
    let ready = |lines: &[String]| {
        lines.iter().any(|l| l.starts_with("mock board on"))
            && (ota_port.is_none() || lines.iter().any(|l| l.starts_with("update endpoints on")))
    };
    while !ready(&lines) {
        let left = deadline.saturating_duration_since(Instant::now());
        lines.push(rx.recv_timeout(left).expect("the mock board didn't start"));
    }
    Mock { proc, port, ota_port, tls_dir, lines, rx }
}
```

`companion-rs/crates/bureau-cli/tests/mock_board.rs`: apply this diff:

```diff
--- a/companion-rs/crates/bureau-cli/tests/mock_board.rs
+++ b/companion-rs/crates/bureau-cli/tests/mock_board.rs
@@ -2,92 +2,21 @@
 //! Needs uv: run with `cargo test -p bureau-cli -- --include-ignored`. BUREAU_MOCK_BOARD overrides
 //! the command (default: `uv run --project <repo>/companion bureau-mock-board`).
 
-use std::io::{BufRead, BufReader};
-use std::path::PathBuf;
-use std::process::{Child, Command, Stdio};
-use std::sync::mpsc;
-use std::time::{Duration, Instant};
+mod common;
 
-fn repo() -> PathBuf {
-    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
-}
+use std::process::Command;
+use std::time::Duration;
 
-fn free_port() -> u16 {
-    std::net::TcpListener::bind("127.0.0.1:0")
-        .unwrap()
-        .local_addr()
-        .unwrap()
-        .port()
-}
-
-/// Kills the child on drop. On Unix the mock board (`group`) runs in its own process group and
-/// the whole group goes: `uv run` starts python as a child, and one left behind would hold the
-/// test's pipes open forever. The companion is killed by its pid alone, never as a group.
-struct Kill {
-    child: Child,
-    #[cfg_attr(not(unix), allow(dead_code))]
-    group: bool,
-}
-impl Drop for Kill {
-    fn drop(&mut self) {
-        #[cfg(unix)]
-        if self.group {
-            let _ = Command::new("kill")
-                .args(["-KILL", "--", &format!("-{}", self.child.id())])
-                .status();
-        }
-        let _ = self.child.kill();
-        let _ = self.child.wait();
-    }
-}
+use common::{Kill, start_mock};
 
 #[test]
 #[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
 fn run_signs_in_and_sends_valid_stats_over_wss() {
     let tmp = tempfile::tempdir().unwrap();
-    let tls_dir = tmp.path().join("tls");
     let config_dir = tmp.path().join("config");
     std::fs::create_dir_all(&config_dir).unwrap();
-    let port = free_port();
-
-    let mock_cmd = std::env::var("BUREAU_MOCK_BOARD").unwrap_or_else(|_| {
-        format!(
-            "uv run --project {} bureau-mock-board",
-            repo().join("companion").display()
-        )
-    });
-    let mut parts = mock_cmd.split_whitespace();
-    let mut mock = Command::new(parts.next().unwrap());
-    #[cfg(unix)]
-    std::os::unix::process::CommandExt::process_group(&mut mock, 0);
-    mock.args(parts)
-        .args(["--tls", "--tls-dir"])
-        .arg(&tls_dir)
-        .args(["--port", &port.to_string(), "--token", "dev"])
-        .env("PYTHONUNBUFFERED", "1")
-        .stdout(Stdio::piped())
-        .stderr(Stdio::inherit());
-    let mut mock = Kill {
-        child: mock.spawn().expect("start the mock board"),
-        group: true,
-    };
-
-    let (tx, rx) = mpsc::channel::<String>();
-    let stdout = mock.child.stdout.take().unwrap();
-    std::thread::spawn(move || {
-        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
-            let _ = tx.send(line);
-        }
-    });
-    let mut lines = Vec::new();
-    let deadline = Instant::now() + Duration::from_secs(60); // the first `uv run` may sync
-    while !lines
-        .iter()
-        .any(|l: &String| l.starts_with("mock board on"))
-    {
-        let left = deadline.saturating_duration_since(Instant::now());
-        lines.push(rx.recv_timeout(left).expect("the mock board didn't start"));
-    }
+    let mut mock = start_mock(tmp.path(), false, &["--token", "dev"]);
+    let (port, tls_dir) = (mock.port, mock.tls_dir.clone());
 
     std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();
     std::fs::write(
@@ -107,14 +36,10 @@
         child: companion,
         group: false,
     };
-    let until = Instant::now() + Duration::from_secs(5);
-    while Instant::now() < until {
-        if let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
-            lines.push(l);
-        }
-    }
+    mock.drain(Duration::from_secs(5));
     drop(companion);
 
+    let lines = &mock.lines;
     let all = lines.join("\n");
     assert!(
         all.contains(&format!("hello from bureau {}", env!("CARGO_PKG_VERSION"))),
```

Create `companion-rs/crates/bureau-cli/tests/mock_pair_update.rs`:

```rust
//! Pairing and firmware updates against the Python mock board (`companion/src/bureau/tools/
//! mock_board.py`): the Rust code and the Python board that stands in for the firmware agree on
//! the certificate's fingerprint, the pairing conversation, the update conversation and what the
//! board runs afterwards. Library level, with an in-memory keychain: the real Credential Manager
//! is never touched, and no hardware is.
//!
//! Needs uv: run with `cargo test -p bureau-cli -- --include-ignored` (see tests/common).

mod common;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bureau_core::boardhttp::BoardHttp;
use bureau_core::credentials::{self, Credentials};
use bureau_core::keyring::{Keyring, MemoryStore};
use bureau_core::link;
use bureau_core::ota::{self, AskParams, Asked, Upload, board_firmware, sha256_hex};
use bureau_core::pairing::{PairError, request_token, save_pairing};
use bureau_core::peek::peek_certificate;
use bureau_core::tls::{fingerprint, load_cert};
use common::{Mock, start_mock};

const CODE: &str = "482913";
const LIMIT: Duration = Duration::from_secs(10);

fn image(version: &str, len: usize) -> Vec<u8> {
    let mut im = vec![0u8; len];
    im[0] = 0xE9;
    im[32..36].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    im[48..48 + version.len()].copy_from_slice(version.as_bytes());
    im
}

/// Pairs with the mock and returns what `bureau run` would load afterwards.
async fn paired(mock: &Mock, dir: &std::path::Path) -> Credentials {
    let pin = peek_certificate("127.0.0.1", mock.port, LIMIT).await.unwrap();
    let token = request_token("127.0.0.1", mock.port, &pin, CODE, "TEST-PC", "0.3.0", "linux", LIMIT).await.unwrap();
    let keys = Keyring::new(MemoryStore::default(), "bureau");
    save_pairing(dir, &token, &pin, &keys).unwrap();
    let raw = keys.get("board-token").unwrap().unwrap();
    credentials::resolve(Some(&raw), load_cert(dir).unwrap().map(|(_, der)| der), None).unwrap()
}

#[tokio::test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
async fn pairing_agrees_with_the_mock_board() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(tmp.path(), false, &["--pair-code", CODE, "--firmware", "0.3.17"]);
    let pin = peek_certificate("127.0.0.1", mock.port, LIMIT).await.unwrap();
    assert_eq!(fingerprint(&pin), mock.fingerprint(), "both sides fingerprint the certificate the same way");

    let wrong = request_token("127.0.0.1", mock.port, &pin, "000000", "TEST-PC", "0.3.0", "linux", LIMIT).await;
    assert!(matches!(wrong, Err(PairError::Refused { ref code, .. }) if code == "bad_code"), "{wrong:?}");

    let creds = paired(&mock, tmp.path()).await;
    assert_eq!(creds.token.expose().len(), 64);
    // The paired token signs in over the pinned connection: the board that issued it welcomes it.
    let fw = board_firmware("127.0.0.1", mock.port, &creds, "0.3.0", "TEST-PC", LIMIT, Duration::from_millis(200)).await;
    assert_eq!(fw, Ok(Some("0.3.17".into())));
    // A code is good once: pairing again with it is refused as the firmware refuses it.
    let again = request_token("127.0.0.1", mock.port, &pin, CODE, "TEST-PC", "0.3.0", "linux", LIMIT).await;
    assert!(matches!(again, Err(PairError::Refused { ref code, .. }) if code == "pair_closed"), "{again:?}");
}

async fn conversation(mock: &Mock, creds: &Credentials, im: &[u8], force: bool) -> (Asked, Option<Upload>) {
    let http = BoardHttp::new("127.0.0.1", mock.ota_port.unwrap(), creds.clone());
    let ask = AskParams {
        version: ota::image_version(im).unwrap_or_default(),
        computer: "TEST-PC".into(),
        force,
        source: String::new(),
        sha256: Some(sha256_hex(im)),
    };
    let cancel = AtomicBool::new(false);
    let asked = ota::ask_board(&http, creds, &ask, Duration::from_millis(20), &mut || {}, &cancel).await;
    let upload = match &asked {
        Asked::Allowed(g) => {
            Some(ota::post_image(&http, creds, im, g, force, Duration::from_secs(30), &mut |_| {}, &cancel).await)
        }
        Asked::Unsupported => {
            Some(ota::post_image(&http, creds, im, "", force, Duration::from_secs(30), &mut |_| {}, &cancel).await)
        }
        _ => None,
    };
    (asked, upload)
}

#[tokio::test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
async fn an_update_is_asked_allowed_installed_and_the_board_runs_it() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(tmp.path(), true, &["--pair-code", CODE, "--firmware", "0.3.17", "--ota-answer-after", "2"]);
    let creds = paired(&mock, tmp.path()).await;
    let im = image("0.3.18", 50_000);
    let (asked, upload) = conversation(&mock, &creds, &im, false).await;
    assert!(matches!(asked, Asked::Allowed(_)), "{asked:?}");
    assert!(matches!(upload, Some(Upload::Installed(ref t)) if t.contains("restarting")), "{upload:?}");
    let fw = board_firmware("127.0.0.1", mock.port, &creds, "0.3.0", "TEST-PC", LIMIT, Duration::from_millis(200)).await;
    assert_eq!(fw, Ok(Some("0.3.18".into())), "the mock board now says it runs the new firmware");
}

#[tokio::test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
async fn the_boards_no_and_its_refusals_reach_the_client_as_the_firmware_words_them() {
    // Denied on the board.
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(tmp.path(), true, &["--pair-code", CODE, "--firmware", "0.3.17", "--ota-answer", "deny"]);
    let creds = paired(&mock, tmp.path()).await;
    let (asked, upload) = conversation(&mock, &creds, &image("0.3.18", 5000), false).await;
    assert_eq!((asked, upload), (Asked::Denied, None));
    drop(mock);

    // Allowed, but the image is older than the board's firmware: refused with the firmware's text.
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(tmp.path(), true, &["--pair-code", CODE, "--firmware", "0.3.17"]);
    let creds = paired(&mock, tmp.path()).await;
    let (_, upload) = conversation(&mock, &creds, &image("0.3.10", 5000), false).await;
    assert!(matches!(upload, Some(Upload::Rejected(ref t)) if t.contains("older than this firmware")), "{upload:?}");
    // The same image with the downgrade asked for (and so approved) goes in.
    let (_, upload) = conversation(&mock, &creds, &image("0.3.10", 5000), true).await;
    assert!(matches!(upload, Some(Upload::Installed(_))), "{upload:?}");
    drop(mock);

    // A board from before the question: the image is sent directly.
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(tmp.path(), true, &["--pair-code", CODE, "--firmware", "0.3.17", "--ota-legacy", "--no-ota-confirm"]);
    let creds = paired(&mock, tmp.path()).await;
    let (asked, upload) = conversation(&mock, &creds, &image("0.3.18", 5000), false).await;
    assert_eq!(asked, Asked::Unsupported);
    assert!(matches!(upload, Some(Upload::Installed(_))), "{upload:?}");
}

#[tokio::test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
async fn a_board_that_rolls_back_is_seen_to_run_the_old_firmware() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(tmp.path(), true, &["--pair-code", CODE, "--firmware", "0.3.17", "--ota-rollback"]);
    let creds = paired(&mock, tmp.path()).await;
    let (_, upload) = conversation(&mock, &creds, &image("0.3.18", 5000), false).await;
    assert!(matches!(upload, Some(Upload::Installed(_))), "the board took the upload: {upload:?}");
    let fw = board_firmware("127.0.0.1", mock.port, &creds, "0.3.0", "TEST-PC", LIMIT, Duration::from_millis(200)).await;
    assert_eq!(fw, Ok(Some("0.3.17".into())), "and then came back on the old one");
}

#[tokio::test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
async fn the_pinned_certificate_is_all_the_update_trusts() {
    let tmp = tempfile::tempdir().unwrap();
    let a = start_mock(tmp.path(), true, &["--pair-code", CODE]);
    let creds = paired(&a, tmp.path()).await;
    // Another board (another certificate) on the same credentials: nothing is sent to it.
    let other_dir = tempfile::tempdir().unwrap();
    let b = start_mock(other_dir.path(), true, &["--pair-code", CODE]);
    let http = BoardHttp::new("127.0.0.1", b.ota_port.unwrap(), creds.clone());
    let got = http.get("/update/status", &[], Duration::from_secs(5)).await;
    assert!(matches!(got, Err(bureau_core::boardhttp::HttpError::Link(link::LinkError::Certificate))), "{got:?}");
}
```

- [ ] **Step 2: Run them (they are ignored, so this only proves they build)**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test -p bureau-cli --test mock_board --test mock_pair_update'`

Expected: it builds, and shows `0 passed; 5 ignored` for `mock_pair_update` (they are `#[ignore]`d).

- [ ] **Step 3 (the real run): against the Python mock**

Run: `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target UV_PROJECT_ENVIRONMENT=$HOME/venv-stagec UV_LINK_MODE=copy && cargo test -p bureau-cli --test mock_board --test mock_pair_update -- --include-ignored'`

Expected: `mock_board` 1 passed, `mock_pair_update` 5 passed. This is the first time the Rust and Python sides meet: if a test fails, the Python mock is the reference for the protocol; compare with `PROTOCOL.md` and `ota.c` before changing either side.

- [ ] **Step 4: Format and commit**

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all'
git add companion-rs/crates/bureau-cli/tests/common/mod.rs companion-rs/crates/bureau-cli/tests/mock_board.rs companion-rs/crates/bureau-cli/tests/mock_pair_update.rs
git commit -m "bureau-cli: pairing and OTA parity tests against the Python mock board

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Task C19: Final checks, cross-build, status note, real-board checkpoint

**Files:**
- Modify: `docs/ENGINEERING_STATUS.md` (a new section above the first `##` heading)

- [ ] **Step 1: The full gate**

Run each; all must be clean:

```bash
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo fmt --all --check'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy --workspace --all-targets -- -D warnings'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo test --workspace'
wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings'
```

Then, in `companion\`: `uv run pytest -q` (all pass). And the ignored tests once more, as in C18 step 5.

- [ ] **Step 2: Cross-build the CLI for Windows**

reqwest and ring build for `x86_64-pc-windows-gnu`; this is the check. In WSL: `cargo build -p bureau-cli --release --target x86_64-pc-windows-gnu`, then copy `bureau.exe` to `companion-rs\target\win\` (use `scripts/win-build.sh` if M1 Task 1 has created it). If an exe is blocked, stop and report; never work around the antivirus. On Windows, from `target\win\`, run the read-only commands that touch no board: `bureau.exe --help`, `bureau.exe board-info` (prints that nothing was reported yet if there is no `board-diag.json`), `bureau.exe self-update --check` (asks GitHub; with no compiled-in key it says so after the check).

- [ ] **Step 3: Note it in `docs/ENGINEERING_STATUS.md`**

Add above the first `##` heading:

```markdown
## Rust companion stage C: pair, update, check-update, board-info, self-update (2026-12-03, dev)

- `bureau pair`, `update`, `check-update`, `board-info` and `self-update` exist in `companion-rs`. Pairing trusts on first use as Python does; `peek::peek_certificate` is the only unverified TLS read and a test (`unverified_tls_only_in_peek`) fails the build if another appears.
- Self-update trusts an Ed25519 key compiled in at build time (`BUREAU_RELEASE_PUBKEY`) and a signed `release-manifest.json`; Python's updater had no pinned publisher. No release key exists yet: until one is generated (`cargo run -p bureau-core --example release_sign -- keygen <file>`, kept offline) a build offers no installs. Authenticode is not used.
- The Python mock board gained an OTA endpoint (`--ota-port`); the parity tests (`cargo test -p bureau-cli -- --include-ignored`) pair and update against it.
- Not done, by design: background firmware offers, the RSA image signature check, `board-info --live`, `--plaintext`, `set-github-token`.
- Real board: pairing and an update over Wi-Fi have not been run on the real board; they need the user's OK each time.
```

- [ ] **Step 4: Commit**

```bash
git add docs/ENGINEERING_STATUS.md
git commit -m "docs: status note for the Rust companion's stage C

Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>"
```

### Real-board checkpoint (for the user to approve and watch; an agent never runs it alone)

Each line below changes or talks to the real board at 192.168.x.27 and needs the user's explicit OK first. Quit the Python `Bureau.exe` first (one companion at a time).

1. **Pairing**: the user opens the pairing window on the board, runs `bureau pair`, compares the fingerprint on the board's screen with the one printed, types the code. Expected: `board-cert.pem` is unchanged if the board's certificate is unchanged, and the keychain record is rewritten in the same format Python writes. Afterwards `bureau run` signs in over `wss://`.
2. **Firmware update**: only with an image the user chose and has approved for flashing. `bureau update <bureau.bin>`: the board asks "Allow?", the user presses Allow, progress runs, the board restarts and `bureau` reports the new firmware. To test rollback the user needs a bad image: not part of this plan.
3. **`bureau board-info`** after `bureau run` has been up for a minute: shows memory, uptime and Wi-Fi from the last `diag`.
4. **`bureau self-update --check`** needs a published release; the first signed release is a stage F matter (release key first).

---

## Self-review

**Spec coverage.** Pairing (TOFU, fingerprint, `board-cert.pem` at most 8192 bytes, keychain JSON v1, token only after the pin, one unverified read): C1, C3, C6, C7, guard test in C3. Firmware update (pinned HTTPS, no proxy, token header, chosen image, progress, "Allow?" answer, rollback seen): C2, C4, C8, C9, parity in C18; hardware warning at the top and in C19. Self-update (pinned publisher, installer name and arguments defined, GitHub token from the keychain): C10, C11, C14, C15, "Decisions" and "The installer interface". Diag sink and `board-info`: C13. `check-update`: C10, C12, C9. Mock-board parity (`--pair-code`, `--tls`, OTA added): C17, C18 (`--pair-code` and `--tls` were already in the mock; the C18 launcher passes them). The outline's `pairing.rs`/`ota.rs`/`releases.rs`/`selfupdate.rs` names are kept; the outline's `mdns-sd` crate, `reqwest` for the board, and `WinVerifyTrust` are replaced, each stated in "Decisions" with the reason.

**Placeholder scan.** No step says "TBD" or "similar to". Every code step is a full file or an exact diff taken from code that was compiled and tested. Two places ask for judgement because the tree on `dev` moves: applying diffs to CRLF files, and the `main.rs` hunk position after the hardening commit; both say what to do.

**Type consistency.** Names used across tasks are the ones the files define: `Credentials`/`connect_pinned`/`connect_tls` (C2) used by `peek`, `boardhttp`, `pairing`, `ota`; `BoardHttp` (C4) used by `ota` (C8); `Console`/`Script` (C7) used by `firmware` (C9) and `self_update` (C15); `releases::Get` (C10) implemented by `GithubHttp` (C11) and used by `updates` (C12) and `selfupdate` (C14); `DiagWriter` (C13) used by `Assembly`; `ota::sha256_hex` (C8) used by `selfupdate` (C14). The suggested order is the order in which they compile.

---

## Execution handoff

Plan complete and saved to `docs/superpowers/plans/2026-12-03-rust-companion-m1-stage-c.md`. Two execution options:

**1. Subagent-Driven (recommended)**: a fresh subagent per task, review between tasks, fast iteration.

**2. Inline Execution**: tasks run in one session with executing-plans, in batches with checkpoints.

Which approach?
