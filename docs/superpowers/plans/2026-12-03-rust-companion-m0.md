# Rust companion M0 (Foundations) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Rust `bureau` CLI that signs in to the real board over `wss://` with the pairing the Python companion already saved, sends `stats` (CPU and RAM from the Windows API) every second, and reconnects exactly like the Python companion.

**Architecture:** A Cargo workspace in `companion-rs/` with three crates. `bureau-core` holds everything OS-neutral: the protocol, config, keychain naming, TLS pinning, the board link, the session, the reconnect policy, feeds and the instance lock. `bureau-providers` reads the computer (Windows API in M0). `bureau-cli` is the `bureau` binary. The design is `docs/superpowers/specs/2026-12-03-rust-companion-design.md`; read its "Decisions", "Data flow", "Error handling" and "M0" sections first.

**Tech Stack:** Rust 1.100 (pinned in `rust-toolchain.toml`), Tokio, rustls 0.23 with the `ring` provider (no aws-lc: it needs cmake/nasm on Windows), tokio-rustls, tokio-tungstenite (no TLS features: we hand it our own TLS stream), serde/serde_json, toml, clap, tracing, thiserror, the `windows` crate.

---

## Ground rules for every task

- Work on the branch `dev` (it holds `feat/rust-companion-m0` and `main`). Never push without asking.
- **Never run cargo on Windows itself:** Trend Micro blocks cargo's build-script exes. Edit files and run git on Windows; run cargo in WSL on the same tree, with the target dir on the Linux side:
  `wsl -e bash -lc 'cd /mnt/c/Users/GeorgeVogas/Projects/Bureau/companion-rs && export CARGO_TARGET_DIR=$HOME/bureau-target && cargo ...'`
- To run something on Windows (Windows-only tests, `bureau probe`, `run`, `doctor`): build in WSL with `--target x86_64-pc-windows-gnu` (`cargo test --no-run` for test binaries), copy the exe to `companion-rs\target\win\` (excepted from Trend Micro) and run it from there. If it is blocked anyway, stop and report; never work around the antivirus.
- After every task, in WSL: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings`. All must be clean before the commit.
- Never log or print a token, a key or a calendar URL. Tokens live in the `Token` type (Task 4), whose `Debug` prints `Token(<redacted>)`.
- The Python companion (installed `Bureau.exe` tray app) must be **quit** before running `bureau run` on this PC: both use `%APPDATA%\bureau\companion.lock`, and two companions on one board keep replacing each other. `bureau probe` and `bureau doctor` do not take the lock and are safe while it runs.
- The `windows` crate changes signatures between versions. The code below is written for windows 0.61/0.62. If the compiler disagrees (e.g. `flags: Option<u32>` vs `u32`), adapt the call to the version `cargo add` picked; do not change the behaviour.

## File map

```
companion-rs/
  Cargo.toml                         workspace + shared dependency versions
  rust-toolchain.toml                1.100.0
  .gitignore                         target/
  crates/bureau-core/
    Cargo.toml
    src/lib.rs                       module list
    src/protocol.rs                  envelope, decode, hello, reply classification
    src/text.rs                      clip_utf8, printable, scrub (redaction)
    src/paths.rs                     config_dir()
    src/config.rs                    config.toml: [board] read, everything else kept
    src/keyring.rs                   Python-keyring naming over a CredentialStore trait
    src/keyring_windows.rs           CredentialStore on Windows Credential Manager
    src/secrets.rs                   SECRETS table, Token, board credential format
    src/credentials.rs               token + pinned certificate → what to connect with
    src/tls.rs                       certificate file, fingerprint, PinnedVerifier
    src/link.rs                      TCP → TLS → WebSocket
    src/feed.rs                      Feed trait, run_feeds
    src/session.rs                   one signed-in session
    src/reconnect.rs                 next_step (pure)
    src/lock.rs                      companion.lock
    tests/fixtures.rs                every protocol/fixtures/<type>/*.json
    tests/tls_board_identities.rs    real handshakes with the firmware's own identities
  crates/bureau-providers/
    Cargo.toml
    src/lib.rs                       Stats, StatsProvider, pure math, StatsFeed
    src/windows.rs                   GetSystemTimes, GlobalMemoryStatusEx
  crates/bureau-cli/
    Cargo.toml
    src/main.rs                      clap: run, probe, doctor
    src/run.rs                       the reconnect loop
    src/doctor.rs                    `bureau doctor`
    tests/mock_board.rs              end to end against the Python mock board (ignored locally)
protocol/fixtures/tls/               tls_test.{crt,key}.der, tls_other.{crt,key}.der, README.md
companion/src/bureau/tools/mock_board.py   + --tls-dir
firmware/tests/build.sh              Rust TLS test instead of tls_handshake.py
firmware/tests/tls_handshake.py      deleted (Task 17)
.github/workflows/ci.yml             companion-rs half
docs/adr/0005-companion-in-rust.md
AGENTS.md
```

---

### Task 1: Workspace skeleton

**Files:**
- Create: `companion-rs/Cargo.toml`, `companion-rs/rust-toolchain.toml`, `companion-rs/.gitignore`
- Create: `companion-rs/crates/bureau-core/Cargo.toml`, `companion-rs/crates/bureau-core/src/lib.rs`
- Create: `companion-rs/crates/bureau-providers/Cargo.toml`, `companion-rs/crates/bureau-providers/src/lib.rs`
- Create: `companion-rs/crates/bureau-cli/Cargo.toml`, `companion-rs/crates/bureau-cli/src/main.rs`

- [ ] **Step 1: Create the branch**

```bash
git switch docs/rust-companion-spec
git switch -c feat/rust-companion-m0
```

- [ ] **Step 2: Write the workspace files**

`companion-rs/Cargo.toml`:

```toml
[workspace]
resolver = "3"
members = ["crates/bureau-core", "crates/bureau-providers", "crates/bureau-cli"]

[workspace.package]
version = "0.3.0"
edition = "2024"
license = "MIT"
rust-version = "1.100"

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

[profile.release]
lto = "thin"
strip = "symbols"
```

`companion-rs/rust-toolchain.toml`:

```toml
[toolchain]
channel = "1.100.0"
components = ["rustfmt", "clippy"]
```

`companion-rs/.gitignore`:

```
/target
```

`companion-rs/crates/bureau-core/Cargo.toml`:

```toml
[package]
name = "bureau-core"
version.workspace = true
edition.workspace = true
license.workspace = true

[lints]
workspace = true
```

`companion-rs/crates/bureau-core/src/lib.rs`:

```rust
//! Everything the Bureau companion does that doesn't depend on the OS or the UI.
```

`companion-rs/crates/bureau-providers/Cargo.toml`:

```toml
[package]
name = "bureau-providers"
version.workspace = true
edition.workspace = true
license.workspace = true

[lints]
workspace = true

[dependencies]
bureau-core = { path = "../bureau-core" }
```

`companion-rs/crates/bureau-providers/src/lib.rs`:

```rust
//! What the companion reads from this computer, through the OS's own API.
```

`companion-rs/crates/bureau-cli/Cargo.toml`:

```toml
[package]
name = "bureau-cli"
version.workspace = true
edition.workspace = true
license.workspace = true

[[bin]]
name = "bureau"
path = "src/main.rs"

[lints]
workspace = true

[dependencies]
bureau-core = { path = "../bureau-core" }
bureau-providers = { path = "../bureau-providers" }
```

`companion-rs/crates/bureau-cli/src/main.rs`:

```rust
fn main() {
    println!("bureau {}", env!("CARGO_PKG_VERSION"));
}
```

- [ ] **Step 3: Add the dependencies with cargo (versions resolve to the current releases)**

```bash
cd companion-rs
cargo add -p bureau-core serde --features derive
cargo add -p bureau-core serde_json --features preserve_order
cargo add -p bureau-core toml thiserror tracing
cargo add -p bureau-core tokio --features rt-multi-thread,macros,net,time,sync,signal
cargo add -p bureau-core rustls --no-default-features --features ring,std,tls12,logging
cargo add -p bureau-core tokio-rustls --no-default-features --features ring,tls12,logging
cargo add -p bureau-core tokio-tungstenite --no-default-features --features connect,handshake
cargo add -p bureau-core futures-util --no-default-features --features sink,std
cargo add -p bureau-core ring
cargo add -p bureau-core --target 'cfg(windows)' windows --features Win32_Foundation,Win32_Security_Credentials
cargo add -p bureau-core --dev tempfile
cargo add -p bureau-providers serde_json --features preserve_order
cargo add -p bureau-providers --target 'cfg(windows)' windows --features Win32_Foundation,Win32_System_SystemInformation,Win32_System_Threading
cargo add -p bureau-cli clap --features derive
cargo add -p bureau-cli tokio --features rt-multi-thread,macros,time,signal
cargo add -p bureau-cli tracing tracing-subscriber --features tracing-subscriber/env-filter
cargo add -p bureau-cli --dev tempfile
```

- [ ] **Step 4: Build**

Run: `cargo build --workspace && cargo run -p bureau-cli`
Expected: builds; prints `bureau 0.3.0`.

- [ ] **Step 5: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: workspace with bureau-core, bureau-providers and bureau-cli"
```

---

### Task 2: Text helpers (clip, printable, redaction)

**Files:**
- Create: `companion-rs/crates/bureau-core/src/text.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

- [ ] **Step 1: Write the failing tests** (at the bottom of `text.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_whole_characters() {
        assert_eq!(clip_utf8("abc", 31), "abc");
        assert_eq!(clip_utf8("ééé", 5), "éé"); // é is 2 bytes: a third would make 6
        assert_eq!(clip_utf8("", 3), "");
    }

    #[test]
    fn printable_drops_control_characters() {
        assert_eq!(printable("ok\x1b[31m\r\nforged", 64), "ok[31mforged");
        assert_eq!(printable("0.2.8110", 4), "0.2.");
    }

    #[test]
    fn scrub_hides_every_secret() {
        let s = scrub("bad token abcd1234 sent abcd1234", &["abcd1234", ""]);
        assert_eq!(s, "bad token [redacted] sent [redacted]");
        assert_eq!(scrub("short", &["ab"]), "short"); // under 4 bytes: not a secret worth hiding
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p bureau-core text`
Expected: FAIL to compile (`clip_utf8` not found).

- [ ] **Step 3: Implement** (top of `text.rs`)

```rust
//! Small text rules shared by everything that prints or sends text.

/// The longest prefix of `text` that fits in `max_bytes` without cutting a character.
pub fn clip_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Text that came over the network, safe to print or log: no control characters (no ESC
/// sequences, no CR/LF that could forge a log line), clipped to `max_bytes`.
pub fn printable(text: &str, max_bytes: usize) -> String {
    let kept: String = text.chars().filter(|c| !c.is_control()).collect();
    clip_utf8(&kept, max_bytes).to_string()
}

/// `text` with every secret of 4 bytes or more replaced by `[redacted]`.
pub fn scrub(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for s in secrets.iter().filter(|s| s.len() >= 4) {
        out = out.replace(s, "[redacted]");
    }
    out
}
```

In `lib.rs` add `pub mod text;`.

- [ ] **Step 4: Run the tests**

Run: `cargo test -p bureau-core text`
Expected: 3 passed.

- [ ] **Step 5: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: clip, printable and scrub text helpers"
```

---

### Task 3: Protocol envelope, hello and the board's replies

**Files:**
- Create: `companion-rs/crates/bureau-core/src/protocol.rs`
- Create: `companion-rs/crates/bureau-core/tests/fixtures.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

Behaviour to copy (PROTOCOL.md "Envelope", "hello", "welcome", "error"; Python `protocol.py`): `v` must be the integer 1 (absent counts as 1; `1.0` or `true` is refused); `type` a non-empty string; `data` an object, or absent/null meaning `{}`. Capabilities in `hello` are filtered to the known list and sorted. `computer` is at most 31 bytes.

- [ ] **Step 1: Write the failing unit tests** (bottom of `protocol.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encode_is_compact_and_ordered() {
        let m = Message::new("stats", json!({"cpu": {"load": 1.5}}).as_object().unwrap().clone());
        assert_eq!(m.encode(), r#"{"v":1,"type":"stats","data":{"cpu":{"load":1.5}}}"#);
    }

    #[test]
    fn decode_accepts_missing_data_and_version() {
        let m = Message::decode(r#"{"type":"welcome"}"#).unwrap();
        assert_eq!(m.kind, "welcome");
        assert!(m.data.is_empty());
        assert!(Message::decode(r#"{"v":1,"type":"x","data":null}"#).unwrap().data.is_empty());
    }

    #[test]
    fn decode_refuses_bad_envelopes() {
        assert_eq!(Message::decode("nope"), Err(ProtocolError::NotJson));
        assert_eq!(Message::decode("[1]"), Err(ProtocolError::NotObject));
        assert_eq!(Message::decode(r#"{"v":1}"#), Err(ProtocolError::MissingType));
        assert_eq!(Message::decode(r#"{"v":1,"type":""}"#), Err(ProtocolError::MissingType));
        assert_eq!(Message::decode(r#"{"v":2,"type":"x"}"#), Err(ProtocolError::UnsupportedVersion));
        assert_eq!(Message::decode(r#"{"v":1.0,"type":"x"}"#), Err(ProtocolError::UnsupportedVersion));
        assert_eq!(Message::decode(r#"{"v":true,"type":"x"}"#), Err(ProtocolError::UnsupportedVersion));
        assert_eq!(Message::decode(r#"{"v":1,"type":"x","data":[]}"#), Err(ProtocolError::DataNotObject));
    }

    #[test]
    fn hello_filters_and_sorts_capabilities() {
        let h = hello(&Hello {
            token: "t0k3n-value",
            version: "0.3.0",
            os: "windows",
            computer: "A-VERY-LONG-COMPUTER-NAME-THAT-GOES-ON",
            capabilities: &["stats.ram", "made.up", "stats.cpu", "stats.cpu"],
            yield_: true,
        });
        assert_eq!(h.kind, "hello");
        assert_eq!(h.data["capabilities"], json!(["stats.cpu", "stats.ram"]));
        assert_eq!(h.data["companion"]["name"], "bureau");
        assert_eq!(h.data["companion"]["computer"].as_str().unwrap().len(), 31);
        assert_eq!(h.data["yield"], true);
        let no_yield = hello(&Hello { yield_: false, computer: "", ..Hello::example() });
        assert!(no_yield.data.get("yield").is_none());
        assert!(no_yield.data["companion"].get("computer").is_none());
    }

    #[test]
    fn replies_are_classified() {
        let w = Message::decode(r#"{"v":1,"type":"welcome","data":{"firmware":"0.2.8110","art_max":352}}"#).unwrap();
        assert_eq!(
            classify_reply(&w),
            Reply::Welcome(Welcome { firmware: Some("0.2.8110".into()), art_max: Some(352) })
        );
        let busy = Message::decode(r#"{"v":1,"type":"error","data":{"code":"busy","by":"GEORGE-PC"}}"#).unwrap();
        assert_eq!(classify_reply(&busy), Reply::Busy { code: "busy".into(), by: "GEORGE-PC".into() });
        let bad = Message::decode(r#"{"v":1,"type":"error","data":{"code":"bad_token"}}"#).unwrap();
        assert_eq!(classify_reply(&bad), Reply::Refused { code: "bad_token".into() });
        let odd = Message::decode(r#"{"v":1,"type":"diag"}"#).unwrap();
        assert_eq!(classify_reply(&odd), Reply::Unexpected("diag".into()));
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p bureau-core protocol`
Expected: FAIL to compile (`Message` not found).

- [ ] **Step 3: Implement** (top of `protocol.rs`)

```rust
//! PROTOCOL.md v1: the envelope every message shares, `hello`, and what the board answers.

use serde_json::{Map, Value, json};

use crate::text::{clip_utf8, printable};

pub const VERSION: u64 = 1;
/// The board closes the connection on a larger text frame (PROTOCOL.md "Frame limits").
pub const MAX_TEXT_FRAME: usize = 16 * 1024;

/// PROTOCOL.md "Known capabilities". Anything else is dropped from `hello`.
pub const KNOWN_CAPABILITIES: &[&str] = &[
    "claude", "countdowns", "github", "lights", "media", "media.art", "media.lyrics", "shortcuts",
    "stats.cpu", "stats.disk", "stats.gpu", "stats.net", "stats.ram", "transit", "uptime",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub kind: String,
    pub data: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error("not a valid JSON message")]
    NotJson,
    #[error("message must be a JSON object")]
    NotObject,
    #[error("missing 'type'")]
    MissingType,
    #[error("unsupported protocol version")]
    UnsupportedVersion,
    #[error("'data' must be an object")]
    DataNotObject,
}

impl Message {
    pub fn new(kind: impl Into<String>, data: Map<String, Value>) -> Self {
        Self { kind: kind.into(), data }
    }

    /// One compact JSON text frame: `{"v":1,"type":...,"data":{...}}`.
    pub fn encode(&self) -> String {
        json!({"v": VERSION, "type": self.kind, "data": Value::Object(self.data.clone())}).to_string()
    }

    pub fn decode(raw: &str) -> Result<Self, ProtocolError> {
        let value: Value = serde_json::from_str(raw).map_err(|_| ProtocolError::NotJson)?;
        let Value::Object(mut obj) = value else { return Err(ProtocolError::NotObject) };
        let kind = match obj.get("type") {
            Some(Value::String(t)) if !t.is_empty() => t.clone(),
            _ => return Err(ProtocolError::MissingType),
        };
        match obj.get("v") {
            None => {}
            Some(Value::Number(n)) if n.is_u64() && n.as_u64() == Some(VERSION) => {}
            Some(_) => return Err(ProtocolError::UnsupportedVersion),
        }
        let data = match obj.remove("data") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m,
            Some(_) => return Err(ProtocolError::DataNotObject),
        };
        Ok(Self { kind, data })
    }
}

/// What goes into `hello`. `computer` names this machine to a companion the board turns away;
/// `yield_` asks the board not to take over from a companion that is still talking.
pub struct Hello<'a> {
    pub token: &'a str,
    pub version: &'a str,
    pub os: &'a str,
    pub computer: &'a str,
    pub capabilities: &'a [&'a str],
    pub yield_: bool,
}

impl Hello<'static> {
    /// For tests only.
    pub fn example() -> Self {
        Hello { token: "t0k3n-value", version: "0.3.0", os: "windows", computer: "PC", capabilities: &[], yield_: false }
    }
}

pub fn hello(h: &Hello) -> Message {
    let mut caps: Vec<&str> = h.capabilities.iter().copied().filter(|c| KNOWN_CAPABILITIES.contains(c)).collect();
    caps.sort_unstable();
    caps.dedup();
    let mut companion = Map::new();
    companion.insert("name".into(), "bureau".into());
    companion.insert("version".into(), h.version.into());
    companion.insert("os".into(), h.os.into());
    if !h.computer.is_empty() {
        companion.insert("computer".into(), clip_utf8(h.computer, 31).into());
    }
    let mut data = Map::new();
    data.insert("token".into(), h.token.into());
    data.insert("companion".into(), Value::Object(companion));
    data.insert("capabilities".into(), json!(caps));
    if h.yield_ {
        data.insert("yield".into(), true.into());
    }
    Message::new("hello", data)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    pub firmware: Option<String>,
    pub art_max: Option<u32>,
}

/// The board's answer to `hello`, or an `error` it sends later in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Welcome(Welcome),
    /// `replaced` or `busy`: another companion has the board; `by` names its computer.
    Busy { code: String, by: String },
    /// Any other `error`: `bad_token`, `bad_version`, `hello_required`, ...
    Refused { code: String },
    Unexpected(String),
}

pub fn classify_reply(m: &Message) -> Reply {
    let text = |key: &str, max: usize| m.data.get(key).and_then(Value::as_str).map(|s| printable(s, max));
    match m.kind.as_str() {
        "welcome" => Reply::Welcome(Welcome {
            firmware: text("firmware", 32),
            art_max: m.data.get("art_max").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()),
        }),
        "error" => {
            let code = text("code", 40).unwrap_or_default();
            if code == "replaced" || code == "busy" {
                Reply::Busy { code, by: text("by", 31).unwrap_or_default() }
            } else {
                Reply::Refused { code }
            }
        }
        other => Reply::Unexpected(printable(other, 32)),
    }
}
```

In `lib.rs` add `pub mod protocol;`.

- [ ] **Step 4: Write the fixture test** (`tests/fixtures.rs`): every example message in `protocol/fixtures/` decodes, has its folder's type, and survives a round trip.

```rust
use std::fs;
use std::path::PathBuf;

use bureau_core::protocol::Message;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/fixtures")
}

#[test]
fn every_fixture_decodes_and_round_trips() {
    let mut count = 0;
    for kind_dir in fs::read_dir(fixtures_dir()).unwrap() {
        let kind_dir = kind_dir.unwrap().path();
        if !kind_dir.is_dir() || kind_dir.file_name().unwrap() == "tls" {
            continue;
        }
        let kind = kind_dir.file_name().unwrap().to_str().unwrap().to_string();
        for file in fs::read_dir(&kind_dir).unwrap() {
            let path = file.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let raw = fs::read_to_string(&path).unwrap();
            let m = Message::decode(&raw).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(m.kind, kind, "{}", path.display());
            assert_eq!(Message::decode(&m.encode()).unwrap(), m, "{}", path.display());
            count += 1;
        }
    }
    assert!(count >= 40, "only {count} fixtures found: wrong folder?");
}
```

- [ ] **Step 5: Run the tests**

Run: `cargo test -p bureau-core`
Expected: the 5 protocol tests and `every_fixture_decodes_and_round_trips` pass.

- [ ] **Step 6: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: protocol envelope, hello and reply classification, fixture round trip"
```

---

### Task 4: Config folder, config.toml and the secrets table

**Files:**
- Create: `companion-rs/crates/bureau-core/src/paths.rs`, `src/config.rs`, `src/secrets.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

Rules to copy: `paths.py` `config_dir()`; `config.py` `[board]` defaults (`host = "bureau.local"`, `port = 80`, `tls_port = 443`) and `SECRETS`; `stored_board_credential()` (raw token, or the JSON record `{"v":1,"token":...,"transport":"tls"|"plaintext","cert_sha256":...}`). Every other section of `config.toml` is kept in `rest` and never an error (the spec's compatibility rule).

- [ ] **Step 1: Write the failing tests**

Bottom of `config.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
[board]
host = "192.168.1.27"
tls_port = 8443

[[shortcuts]]
id = "lock"
label = "Lock"
kind = "lock"

[transit_app]
hours = ["mon-fri 06:30-09:30"]
[[transit_app.stops]]
stop = "STM:101878"
route = "117"

[github]
repos = ["you/project"]

[[lights]]
id = "desk"
name = "Desk lamp"
kind = "govee"
device = "1F:80:C5:32:32:36:72:4E"

[claude]
enabled = true

[updates]
firmware = true
"#;

    #[test]
    fn reads_board_and_keeps_the_rest() {
        let c = parse(FULL).unwrap();
        assert_eq!(c.board, BoardConfig { host: "192.168.1.27".into(), port: 80, tls_port: 8443 });
        for key in ["shortcuts", "transit_app", "github", "lights", "claude", "updates"] {
            assert!(c.rest.contains_key(key), "{key} was dropped");
        }
    }

    #[test]
    fn empty_file_gives_defaults() {
        assert_eq!(parse("").unwrap().board, BoardConfig::default());
    }

    #[test]
    fn bad_values_name_the_key() {
        let e = parse("[board]\nport = 70000").unwrap_err().to_string();
        assert!(e.contains("board.port"), "{e}");
        let e = parse("[board]\nhost = \"\"").unwrap_err().to_string();
        assert!(e.contains("board.host"), "{e}");
        assert!(parse("[board\n").is_err());
    }
}
```

Bottom of `secrets.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_debug_never_shows_the_value() {
        assert_eq!(format!("{:?}", Token::new("abcd1234")), "Token(<redacted>)");
    }

    #[test]
    fn raw_value_is_a_legacy_token() {
        let c = parse_board_credential("  abcdef").unwrap();
        assert_eq!(c.transport, Transport::Legacy);
        assert_eq!(c.token.expose(), "  abcdef");
    }

    #[test]
    fn json_record_is_read() {
        let digest = "a".repeat(64);
        let raw = format!(r#"{{"v":1,"token":"abc","transport":"tls","cert_sha256":"{digest}"}}"#);
        let c = parse_board_credential(&raw).unwrap();
        assert_eq!((c.transport, c.cert_sha256.as_str()), (Transport::Tls, digest.as_str()));
        let plain = parse_board_credential(r#"{"v":1,"token":"abc","transport":"plaintext","cert_sha256":""}"#).unwrap();
        assert_eq!(plain.transport, Transport::Plaintext);
    }

    #[test]
    fn malformed_records_are_refused() {
        for raw in [
            r#"{"v":2,"token":"abc","transport":"tls","cert_sha256":""}"#,
            r#"{"v":1,"token":"","transport":"plaintext","cert_sha256":""}"#,
            r#"{"v":1,"token":"abc","transport":"tls","cert_sha256":"XYZ"}"#,
            r#"{"v":1,"token":"abc","transport":"plaintext","cert_sha256":"aa"}"#,
            r#"{"v":1,"token":"abc","transport":"carrier-pigeon","cert_sha256":""}"#,
            r#"{"v":1,"token":"abc""#,
            "[]",
        ] {
            assert!(parse_board_credential(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn table_matches_the_python_keychain_names() {
        let users: Vec<_> = SECRETS.iter().map(|s| s.keyring_user).collect();
        assert_eq!(users, ["board-token", "stm-api-key", "transit-app-api-key", "github-token", "govee-api-key"]);
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p bureau-core config secrets`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `paths.rs`**

```rust
//! Where Bureau keeps its files: the same folder as the Python companion.

use std::path::PathBuf;

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// `$BUREAU_CONFIG_DIR`, else `%APPDATA%\bureau` (Windows), `~/Library/Application Support/bureau`
/// (macOS), `$XDG_CONFIG_HOME/bureau` or `~/.config/bureau` (Linux).
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("BUREAU_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if cfg!(windows) {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData").join("Roaming"));
        return base.join("bureau");
    }
    if cfg!(target_os = "macos") {
        return home().join("Library").join("Application Support").join("bureau");
    }
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("bureau")
}
```

- [ ] **Step 4: Implement `config.rs`**

```rust
//! config.toml. M0 reads `[board]`; every other section is kept as it is (later milestones read
//! them) and is never an error, so the Python companion's file works unchanged.

use std::path::Path;

pub const CONFIG_FILE: &str = "config.toml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardConfig {
    pub host: String,
    pub port: u16,
    pub tls_port: u16,
}

impl Default for BoardConfig {
    fn default() -> Self {
        Self { host: "bureau.local".into(), port: 80, tls_port: 443 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub board: BoardConfig,
    pub rest: toml::Table,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config.toml is not valid TOML: {0}")]
    Toml(String),
    #[error("config.toml: {key} {why}")]
    Invalid { key: &'static str, why: &'static str },
    #[error("couldn't read config.toml: {0}")]
    Io(#[from] std::io::Error),
}

fn port(table: &toml::Table, name: &'static str, default: u16) -> Result<u16, ConfigError> {
    match table.get(name.trim_start_matches("board.")) {
        None => Ok(default),
        Some(toml::Value::Integer(n)) => u16::try_from(*n)
            .ok()
            .filter(|p| *p > 0)
            .ok_or(ConfigError::Invalid { key: name, why: "must be a port number (1-65535)" }),
        Some(_) => Err(ConfigError::Invalid { key: name, why: "must be a number" }),
    }
}

pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let mut rest: toml::Table = text.parse().map_err(|e: toml::de::Error| ConfigError::Toml(e.message().to_string()))?;
    let board_table = match rest.remove("board") {
        None => toml::Table::new(),
        Some(toml::Value::Table(t)) => t,
        Some(_) => return Err(ConfigError::Invalid { key: "board", why: "must be a table" }),
    };
    let defaults = BoardConfig::default();
    let host = match board_table.get("host") {
        None => defaults.host,
        Some(toml::Value::String(h)) if !h.trim().is_empty() && h.len() <= 253 => h.trim().to_string(),
        Some(_) => return Err(ConfigError::Invalid { key: "board.host", why: "must be a name or IP address" }),
    };
    let board = BoardConfig {
        host,
        port: port(&board_table, "board.port", defaults.port)?,
        tls_port: port(&board_table, "board.tls_port", defaults.tls_port)?,
    };
    rest.insert("board".into(), toml::Value::Table(board_table)); // kept whole, like every section
    Ok(Config { board, rest })
}

/// The config in `dir`, or the defaults when there is no config.toml yet.
pub fn load(dir: &Path) -> Result<Config, ConfigError> {
    match std::fs::read_to_string(dir.join(CONFIG_FILE)) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => parse(""),
        Err(e) => Err(e.into()),
    }
}
```

- [ ] **Step 5: Implement `secrets.rs`**

```rust
//! The values kept in the OS keychain, named exactly as the Python companion names them.

use serde_json::Value;

pub const KEYRING_SERVICE: &str = "bureau";

pub struct Secret {
    pub name: &'static str,
    pub env: &'static str,
    pub keyring_user: &'static str,
    pub label: &'static str,
}

/// config.py SECRETS, same order.
pub const SECRETS: &[Secret] = &[
    Secret { name: "token", env: "BUREAU_TOKEN", keyring_user: "board-token", label: "board token" },
    Secret { name: "stm", env: "BUREAU_STM_KEY", keyring_user: "stm-api-key", label: "STM key" },
    Secret { name: "transit", env: "BUREAU_TRANSIT_KEY", keyring_user: "transit-app-api-key", label: "Transit key" },
    Secret { name: "github", env: "BUREAU_GITHUB_TOKEN", keyring_user: "github-token", label: "GitHub token" },
    Secret { name: "govee", env: "BUREAU_GOVEE_KEY", keyring_user: "govee-api-key", label: "Govee API key" },
];

/// A secret value. Its Debug output never shows it; call `expose()` only where it is sent.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// A bare token saved before the board had TLS.
    Legacy,
    Plaintext,
    Tls,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardCredential {
    pub token: Token,
    pub transport: Transport,
    /// Lower-case hex SHA-256 of the pinned certificate (DER); empty unless `Tls`.
    pub cert_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    #[error("the saved board credential is malformed; run `bureau pair` again")]
    Malformed,
    #[error("{0}")]
    Other(String),
}

/// The keychain value of `board-token`, as config.stored_board_credential() reads it.
pub fn parse_board_credential(raw: &str) -> Result<BoardCredential, CredentialError> {
    if !raw.trim_start().starts_with(['{', '[']) {
        return Ok(BoardCredential { token: Token::new(raw), transport: Transport::Legacy, cert_sha256: String::new() });
    }
    let obj: Value = serde_json::from_str(raw).map_err(|_| CredentialError::Malformed)?;
    let field = |k: &str| obj.get(k);
    let v_ok = matches!(field("v"), Some(Value::Number(n)) if n.is_u64() && n.as_u64() == Some(1));
    let (Some(Value::String(token)), Some(Value::String(transport)), Some(Value::String(digest))) =
        (field("token"), field("transport"), field("cert_sha256"))
    else {
        return Err(CredentialError::Malformed);
    };
    let hex64 = digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let transport = match transport.as_str() {
        "plaintext" if digest.is_empty() => Transport::Plaintext,
        "tls" if hex64 => Transport::Tls,
        _ => return Err(CredentialError::Malformed),
    };
    if !v_ok || token.is_empty() {
        return Err(CredentialError::Malformed);
    }
    Ok(BoardCredential { token: Token::new(token.clone()), transport, cert_sha256: digest.clone() })
}
```

In `lib.rs` add `pub mod config; pub mod paths; pub mod secrets;`.

- [ ] **Step 6: Run the tests**

Run: `cargo test -p bureau-core`
Expected: all pass (3 config, 5 secrets, earlier ones).

- [ ] **Step 7: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: config folder, config.toml [board], secrets table and board credential format"
```

---

### Task 5: Keychain naming (Python keyring rules) and Windows Credential Manager

**Files:**
- Create: `companion-rs/crates/bureau-core/src/keyring.rs`, `src/keyring_windows.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

The rules, from Python keyring's `WinVaultKeyring` (verified on this PC with `cmdkey /list`: targets `bureau`, `board-token@bureau`, `github-token@bureau`, ...):
- **read(user):** the generic credential named `bureau`, if its user is `user`; otherwise the one named `user@bureau`.
- **write(user, value):** if a `bureau` credential exists, copy it first to `<its user>@bureau`; then write `bureau` with `user`/`value`.
- Values are stored as UTF-16LE, type `CRED_TYPE_GENERIC`, persistence `CRED_PERSIST_ENTERPRISE`, comment `Stored using python-keyring` (kept so Python still recognises its own entries).

- [ ] **Step 1: Write the failing tests** (bottom of `keyring.rs`, run on every OS with an in-memory store)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn ring() -> Keyring<MemoryStore> {
        Keyring::new(MemoryStore::default(), "bureau")
    }

    #[test]
    fn reads_the_plain_target_when_its_user_matches() {
        let k = ring();
        k.store().write("bureau", "board-token", "T1").unwrap();
        k.store().write("github-token@bureau", "github-token", "G1").unwrap();
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("T1"));
        assert_eq!(k.get("github-token").unwrap().as_deref(), Some("G1"));
        assert_eq!(k.get("govee-api-key").unwrap(), None);
    }

    #[test]
    fn falls_back_to_the_compound_target() {
        let k = ring();
        k.store().write("bureau", "github-token", "G1").unwrap();
        k.store().write("board-token@bureau", "board-token", "T0").unwrap();
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("T0"));
    }

    #[test]
    fn set_moves_the_previous_holder_aside_like_python() {
        let k = ring();
        k.set("board-token", "T1").unwrap();
        k.set("github-token", "G1").unwrap();
        assert_eq!(k.store().read("bureau").unwrap().unwrap(), StoredCred { user: "github-token".into(), value: "G1".into() });
        assert_eq!(k.store().read("board-token@bureau").unwrap().unwrap().value, "T1");
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("T1"));
        assert_eq!(k.get("github-token").unwrap().as_deref(), Some("G1"));
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p bureau-core keyring`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `keyring.rs`**

```rust
//! Python keyring's naming rules over any credential store, so the Rust companion reads and
//! writes the entries the Python companion made (and the reverse).

use std::collections::HashMap;
use std::io;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCred {
    pub user: String,
    pub value: String,
}

pub trait CredentialStore {
    fn read(&self, target: &str) -> io::Result<Option<StoredCred>>;
    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()>;
    fn delete(&self, target: &str) -> io::Result<()>;
}

pub struct Keyring<S> {
    store: S,
    service: String,
}

impl<S: CredentialStore> Keyring<S> {
    pub fn new(store: S, service: &str) -> Self {
        Self { store, service: service.to_string() }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    fn compound(&self, user: &str) -> String {
        format!("{user}@{}", self.service)
    }

    /// The value saved for `user`, and the target it was found under (for `bureau doctor`).
    pub fn find(&self, user: &str) -> io::Result<Option<(String, String)>> {
        if let Some(c) = self.store.read(&self.service)? {
            if c.user == user {
                return Ok(Some((c.value, self.service.clone())));
            }
        }
        let target = self.compound(user);
        Ok(self.store.read(&target)?.map(|c| (c.value, target)))
    }

    pub fn get(&self, user: &str) -> io::Result<Option<String>> {
        Ok(self.find(user)?.map(|(value, _)| value))
    }

    pub fn set(&self, user: &str, value: &str) -> io::Result<()> {
        if let Some(existing) = self.store.read(&self.service)? {
            self.store.write(&self.compound(&existing.user), &existing.user, &existing.value)?;
        }
        self.store.write(&self.service, user, value)
    }
}

/// For tests, and for systems without a keychain.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, StoredCred>>);

impl CredentialStore for MemoryStore {
    fn read(&self, target: &str) -> io::Result<Option<StoredCred>> {
        Ok(self.0.lock().unwrap().get(target).cloned())
    }
    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()> {
        self.0.lock().unwrap().insert(target.into(), StoredCred { user: user.into(), value: value.into() });
        Ok(())
    }
    fn delete(&self, target: &str) -> io::Result<()> {
        self.0.lock().unwrap().remove(target);
        Ok(())
    }
}
```

- [ ] **Step 4: Run the tests**

Run: `cargo test -p bureau-core keyring`
Expected: 3 passed.

- [ ] **Step 5: Write the Windows store's failing test** (bottom of `keyring_windows.rs`). It uses its own service name, never `bureau`, and cleans up.

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::Keyring;

    #[test]
    fn round_trips_through_credential_manager() {
        let service = format!("bureau-test-{}", std::process::id());
        let k = Keyring::new(WinCredStore, &service);
        k.set("board-token", "tökén-1").unwrap();
        k.set("github-token", "g-2").unwrap();
        assert_eq!(k.get("board-token").unwrap().as_deref(), Some("tökén-1"));
        assert_eq!(k.get("github-token").unwrap().as_deref(), Some("g-2"));
        assert_eq!(k.get("nothing-here").unwrap(), None);
        for target in [service.clone(), format!("board-token@{service}"), format!("github-token@{service}")] {
            WinCredStore.delete(&target).unwrap();
        }
        assert_eq!(WinCredStore.read(&service).unwrap(), None);
    }
}
```

- [ ] **Step 6: Implement `keyring_windows.rs`**

```rust
//! Windows Credential Manager (CredReadW / CredWriteW / CredDeleteW), as Python keyring uses it.

use std::io;

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::keyring::{CredentialStore, StoredCred};

const COMMENT: &str = "Stored using python-keyring";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn not_found(e: &windows::core::Error) -> bool {
    e.code() == ERROR_NOT_FOUND.to_hresult()
}

pub struct WinCredStore;

impl CredentialStore for WinCredStore {
    fn read(&self, target: &str) -> io::Result<Option<StoredCred>> {
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `t` is NUL-terminated and outlives the call; `p` is freed with CredFree below.
        match unsafe { CredReadW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None, &mut p) } {
            Err(e) if not_found(&e) => return Ok(None),
            Err(e) => return Err(io::Error::other(e)),
            Ok(()) => {}
        }
        // SAFETY: CredReadW succeeded, so `p` points to a valid CREDENTIALW until CredFree.
        let result = unsafe {
            let c = &*p;
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let units: Vec<u16> = blob.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let user = if c.UserName.is_null() { String::new() } else { c.UserName.to_string().unwrap_or_default() };
            String::from_utf16(&units).map(|value| StoredCred { user, value })
        };
        // SAFETY: `p` came from CredReadW.
        unsafe { CredFree(p as *const _) };
        result.map(Some).map_err(|_| io::Error::other("credential is not valid UTF-16"))
    }

    fn write(&self, target: &str, user: &str, value: &str) -> io::Result<()> {
        let mut t = wide(target);
        let mut u = wide(user);
        let mut comment = wide(COMMENT);
        let mut blob: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(t.as_mut_ptr()),
            Comment: PWSTR(comment.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_ENTERPRISE,
            UserName: PWSTR(u.as_mut_ptr()),
            ..Default::default()
        };
        // SAFETY: every pointer in `cred` points into a buffer alive until after the call.
        unsafe { CredWriteW(&cred, 0) }.map_err(io::Error::other)
    }

    fn delete(&self, target: &str) -> io::Result<()> {
        let t = wide(target);
        // SAFETY: `t` is NUL-terminated and outlives the call.
        match unsafe { CredDeleteW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None) } {
            Err(e) if !not_found(&e) => Err(io::Error::other(e)),
            _ => Ok(()),
        }
    }
}
```

In `lib.rs` add:

```rust
pub mod keyring;
#[cfg(windows)]
pub mod keyring_windows;

/// This OS's keychain with the `bureau` service, or None where M0 has none yet (macOS, Linux:
/// M2/M3; there only the environment variables work).
#[cfg(windows)]
pub fn system_keyring() -> Option<keyring::Keyring<keyring_windows::WinCredStore>> {
    Some(keyring::Keyring::new(keyring_windows::WinCredStore, secrets::KEYRING_SERVICE))
}
#[cfg(not(windows))]
pub fn system_keyring() -> Option<keyring::Keyring<keyring::MemoryStore>> {
    None
}
```

- [ ] **Step 7: Run the tests (on Windows)**

Run: `cargo test -p bureau-core keyring`
Expected: 4 passed on Windows (3 on other OSes).

- [ ] **Step 8: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: Python keyring naming over Windows Credential Manager"
```

---

### Task 6: The board's certificate and the pinned verifier

**Files:**
- Create: `companion-rs/crates/bureau-core/src/tls.rs`
- Create: `protocol/fixtures/tls/README.md` and four `.der` files
- Create: `companion-rs/crates/bureau-core/tests/tls_board_identities.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

Rules (PROTOCOL.md "TLS", Python `tls.py`): `board-cert.pem` in the config folder, at most 8,192 bytes, ASCII, exactly one certificate. Fingerprint = first 8 bytes of SHA-256(DER) as `AB12 CD34 EF56 7890`. The verifier accepts the connection only if (1) the presented certificate is byte-for-byte the pinned one and (2) webpki verifies it with the pinned certificate as the only trust anchor and the fixed name `bureau-board.invalid` (dates, name, strict X.509), whatever address we dialled. This is full verification with a pinned anchor, not a bypass (AGENTS.md "Security requirements").

- [ ] **Step 1: Make the TLS fixtures from the firmware's own code (in WSL)**

```bash
# WSL, repo root (see memory note: strip CRLF from build.sh first if needed)
firmware/tests/build.sh
mkdir -p protocol/fixtures/tls
cp firmware/tests/build/tls_test.crt.der firmware/tests/build/tls_test.key.der \
   firmware/tests/build/tls_other.crt.der firmware/tests/build/tls_other.key.der protocol/fixtures/tls/
```

`protocol/fixtures/tls/README.md`:

```markdown
# Board TLS identities (test only)

Two throwaway identities made by the board's own code (`firmware/main/tls_identity.c`, through
`firmware/tests/test_tls_identity.c`): `tls_test` and `tls_other`, each an ECDSA P-256 key (SEC1
DER) and its self-signed certificate (DER). They are not any real board's identity.

`companion-rs/crates/bureau-core/tests/tls_board_identities.rs` runs real TLS 1.2 handshakes with
them through the companion's pinned verifier. `firmware/tests/build.sh` runs the same test on
freshly made identities (`BUREAU_TLS_IDENTITY_DIR=firmware/tests/build`). To refresh these files,
run `firmware/tests/build.sh` and copy `build/tls_{test,other}.{crt,key}.der` here.
```

- [ ] **Step 2: Write the failing unit tests** (bottom of `tls.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/../../../protocol/fixtures/tls/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn to_pem(der: &[u8]) -> String {
        use std::fmt::Write;
        let b64 = base64_encode(der);
        let mut s = String::from("-----BEGIN CERTIFICATE-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            writeln!(s, "{}", std::str::from_utf8(chunk).unwrap()).unwrap();
        }
        s + "-----END CERTIFICATE-----\n"
    }

    #[test]
    fn fingerprint_matches_the_boards_format() {
        let fp = fingerprint(&fixture("tls_test.crt.der"));
        assert_eq!(fp.len(), 19);
        assert!(fp.split(' ').all(|g| g.len() == 4 && g.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())));
    }

    #[test]
    fn pem_with_one_certificate_is_read() {
        let der = fixture("tls_test.crt.der");
        assert_eq!(parse_cert_pem(&to_pem(&der)).unwrap().as_ref(), der.as_slice());
        let crlf = to_pem(&der).replace('\n', "\r\n");
        assert!(parse_cert_pem(&crlf).is_ok());
    }

    #[test]
    fn bundles_and_junk_are_refused() {
        let one = to_pem(&fixture("tls_test.crt.der"));
        let two = one.clone() + &to_pem(&fixture("tls_other.crt.der"));
        assert!(parse_cert_pem(&two).is_err());
        assert!(parse_cert_pem("not a certificate").is_err());
        assert!(parse_cert_pem(&"A".repeat(MAX_CERT_BYTES + 1)).is_err());
    }

    #[test]
    fn verifier_refuses_another_certificate_and_far_future_dates() {
        use rustls::client::danger::ServerCertVerifier;
        use rustls::pki_types::{CertificateDer, UnixTime};
        let pin = CertificateDer::from(fixture("tls_test.crt.der"));
        let other = CertificateDer::from(fixture("tls_other.crt.der"));
        let v = PinnedVerifier::new(pin.clone()).unwrap();
        let now = UnixTime::now();
        assert!(v.verify_server_cert(&pin, &[], &server_name(), &[], now).is_ok());
        assert!(v.verify_server_cert(&other, &[], &server_name(), &[], now).is_err());
        let wrong_name = rustls::pki_types::ServerName::try_from("evil.example").unwrap();
        assert!(v.verify_server_cert(&pin, &[], &wrong_name, &[], now).is_err());
        let year_2200 = UnixTime::since_unix_epoch(std::time::Duration::from_secs(7_258_118_400));
        assert!(v.verify_server_cert(&pin, &[], &server_name(), &[], year_2200).is_err(), "expired must fail");
    }
}
```

- [ ] **Step 3: Run them to see them fail**

Run: `cargo test -p bureau-core tls`
Expected: FAIL to compile.

- [ ] **Step 4: Implement `tls.rs`**

```rust
//! How the companion trusts the board (ADR 0003, PROTOCOL.md "TLS"): the certificate saved at
//! pairing is the only trust anchor, the name checked is the fixed `bureau-board.invalid`, and
//! the presented certificate must be exactly the saved one. No other TLS context exists.

use std::path::Path;
use std::sync::Arc;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};

pub const SERVER_NAME: &str = "bureau-board.invalid"; // TLS_SERVER_NAME in firmware/main/tls_identity.h
pub const CERT_FILE: &str = "board-cert.pem";
pub const MAX_CERT_BYTES: usize = 8192;
const FP_BYTES: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum CertError {
    #[error("the saved board certificate is unreadable")]
    Unreadable,
    #[error("the saved board certificate is too large")]
    TooLarge,
    #[error("the saved board certificate is malformed")]
    Malformed,
}

pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn server_name() -> ServerName<'static> {
    ServerName::try_from(SERVER_NAME).expect("a valid DNS name")
}

/// Exactly one PEM certificate, at most MAX_CERT_BYTES, CRLF or LF.
pub fn parse_cert_pem(pem: &str) -> Result<CertificateDer<'static>, CertError> {
    if pem.len() > MAX_CERT_BYTES {
        return Err(CertError::TooLarge);
    }
    if !pem.is_ascii() || pem.matches("-----BEGIN ").count() != 1 || !pem.contains("-----BEGIN CERTIFICATE-----") {
        return Err(CertError::Malformed);
    }
    CertificateDer::from_pem_slice(pem.replace("\r\n", "\n").as_bytes()).map_err(|_| CertError::Malformed)
}

/// The saved certificate in `dir`, None if there is none.
pub fn load_cert(dir: &Path) -> Result<Option<(String, CertificateDer<'static>)>, CertError> {
    let path = dir.join(CERT_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(CertError::Unreadable),
        Ok(m) if !m.is_file() => return Err(CertError::Unreadable),
        Ok(m) if m.len() as usize > MAX_CERT_BYTES => return Err(CertError::TooLarge),
        Ok(_) => {}
    }
    let pem = std::fs::read_to_string(&path).map_err(|_| CertError::Unreadable)?;
    let der = parse_cert_pem(&pem)?;
    Ok(Some((pem, der)))
}

pub fn sha256_hex(der: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, der).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// "AB12 CD34 EF56 7890", as the board shows it under the pairing code.
pub fn fingerprint(der: &[u8]) -> String {
    let hex = sha256_hex(der)[..2 * FP_BYTES].to_uppercase();
    hex.as_bytes().chunks(4).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(" ")
}

#[derive(Debug)]
pub struct PinnedVerifier {
    pin: CertificateDer<'static>,
    inner: Arc<WebPkiServerVerifier>,
}

impl PinnedVerifier {
    pub fn new(pin: CertificateDer<'static>) -> Result<Self, rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(pin.clone())?;
        let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider())
            .build()
            .map_err(|e| rustls::Error::General(e.to_string()))?;
        Ok(Self { pin, inner })
    }
}

impl ServerCertVerifier for PinnedVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() != self.pin.as_ref() {
            return Err(rustls::Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure));
        }
        // Intermediates are ignored on purpose: the pin is the whole chain.
        self.inner.verify_server_cert(end_entity, &[], server_name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// The one client TLS configuration: TLS 1.2+ (the board speaks 1.2), the pinned verifier.
/// `dangerous()` is rustls's name for "custom verifier"; ours verifies fully against the pin.
pub fn client_config(pin: CertificateDer<'static>) -> Result<Arc<ClientConfig>, rustls::Error> {
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedVerifier::new(pin)?))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// True if this error (or what it wraps) is the pinned verifier refusing a certificate.
pub fn is_certificate_error(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if let Some(rustls::Error::InvalidCertificate(_)) = err.downcast_ref::<rustls::Error>() {
            return true;
        }
        if let Some(io) = err.downcast_ref::<std::io::Error>() {
            if let Some(inner) = io.get_ref() {
                if is_certificate_error(inner) {
                    return true;
                }
            }
        }
        cur = err.source();
    }
    false
}

#[cfg(test)]
fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
```

In `lib.rs` add `pub mod tls;`.

- [ ] **Step 5: Run the unit tests**

Run: `cargo test -p bureau-core tls`
Expected: 4 passed. **If `pem_with_one_certificate_is_read` or the verifier test fails with `UnknownIssuer` / `CaUsedAsEndEntity`, stop and report**: webpki would not accept the board's self-signed certificate as its own anchor, and the verifier design must change (spec, "M0 spike") before going on.

- [ ] **Step 6: Write the handshake test** (`tests/tls_board_identities.rs`): a TLS 1.2-only server (like the board) with the firmware's identities, the companion's real client config.

```rust
//! Real handshakes with identities made by the board's own code. Replaces tls_handshake.py.
//! BUREAU_TLS_IDENTITY_DIR points at fresh ones (firmware/tests/build.sh); default: the fixtures.

use std::path::PathBuf;
use std::sync::Arc;

use bureau_core::tls::{client_config, is_certificate_error, server_name};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivateSec1KeyDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::{TlsAcceptor, TlsConnector};

fn dir() -> PathBuf {
    std::env::var_os("BUREAU_TLS_IDENTITY_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/fixtures/tls"))
}

fn cert(name: &str) -> CertificateDer<'static> {
    CertificateDer::from(std::fs::read(dir().join(format!("tls_{name}.crt.der"))).unwrap())
}

fn key(name: &str) -> PrivateKeyDer<'static> {
    PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(std::fs::read(dir().join(format!("tls_{name}.key.der"))).unwrap()))
}

/// None on success, else the client's error text.
async fn handshake(served: &str, trusted: &str, name: ServerName<'static>) -> Option<String> {
    let server = rustls::ServerConfig::builder_with_provider(bureau_core::tls::provider())
        .with_protocol_versions(&[&rustls::version::TLS12])
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert(served)], key(served))
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        if let Ok(mut s) = acceptor.accept(tcp).await {
            let mut buf = [0u8; 5];
            if s.read_exact(&mut buf).await.is_ok() {
                let _ = s.write_all(&buf).await;
            }
        }
    });
    let connector = TlsConnector::from(client_config(cert(trusted)).unwrap());
    let tcp = TcpStream::connect(addr).await.unwrap();
    let result = match connector.connect(name, tcp).await {
        Ok(mut s) => {
            s.write_all(b"hello").await.unwrap();
            let mut buf = [0u8; 5];
            s.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, b"hello");
            None
        }
        Err(e) => {
            assert!(is_certificate_error(&e), "not reported as a certificate error: {e}");
            Some(e.to_string())
        }
    };
    let _ = srv.await;
    result
}

#[tokio::test]
async fn the_pinned_certificate_with_the_fixed_name_is_accepted() {
    assert_eq!(handshake("test", "test", server_name()).await, None);
}

#[tokio::test]
async fn another_name_is_refused() {
    let evil = ServerName::try_from("evil.example").unwrap();
    assert!(handshake("test", "test", evil).await.is_some());
}

#[tokio::test]
async fn another_boards_certificate_is_refused() {
    assert!(handshake("other", "test", server_name()).await.is_some());
}
```

- [ ] **Step 7: Run it**

Run: `cargo test -p bureau-core --test tls_board_identities`
Expected: 3 passed (TLS 1.2, ECDHE-ECDSA, the board's SEC1 keys).

- [ ] **Step 8: Commit**

```bash
git add companion-rs protocol/fixtures/tls
git commit -m "companion-rs: pinned board certificate verifier, tested with the firmware's own identities"
```

---

### Task 7: Credentials (token + pinned certificate)

**Files:**
- Create: `companion-rs/crates/bureau-core/src/credentials.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

Rules (Python `board.py` Generation.check, `config.get_board_credential`), simplified for M0 as the spec allows (TLS only):
- Keychain value parsed by `parse_board_credential`; missing → empty legacy.
- A legacy token plus a saved certificate counts as TLS with that certificate's digest (Python migrates it in the keychain; Rust M0 only reads).
- `$BUREAU_TOKEN` overrides the keychain entirely: TLS with the saved certificate if there is one. (Python keeps the stored transport; M0 does not read the keychain at all then, which keeps tests away from the real keychain.)
- Token must be non-empty and printable ASCII 33–126.
- TLS needs a certificate whose SHA-256 equals `cert_sha256`.
- No certificate, or `plaintext` → refused: "paired without encryption: pair again". The Rust companion never speaks `ws://`.

- [ ] **Step 1: Write the failing tests** (bottom of `credentials.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::CertificateDer;

    fn cert() -> CertificateDer<'static> {
        CertificateDer::from(std::fs::read(format!("{}/../../../protocol/fixtures/tls/tls_test.crt.der", env!("CARGO_MANIFEST_DIR"))).unwrap())
    }

    fn tls_record(digest: &str) -> String {
        format!(r#"{{"v":1,"token":"good-token","transport":"tls","cert_sha256":"{digest}"}}"#)
    }

    #[test]
    fn tls_record_with_its_certificate_connects() {
        let c = cert();
        let creds = resolve(Some(&tls_record(&sha256_hex(&c))), Some(c.clone()), None).unwrap();
        assert_eq!(creds.token.expose(), "good-token");
        assert_eq!(creds.pin, c);
    }

    #[test]
    fn a_different_certificate_is_refused() {
        let e = resolve(Some(&tls_record(&"0".repeat(64))), Some(cert()), None).unwrap_err();
        assert!(matches!(e, LoadError::Credential(_)));
    }

    #[test]
    fn legacy_token_with_a_certificate_counts_as_tls() {
        assert!(resolve(Some("good-token"), Some(cert()), None).is_ok());
    }

    #[test]
    fn no_certificate_means_pair_again() {
        let e = resolve(Some("good-token"), None, None).unwrap_err().to_string();
        assert!(e.contains("pair again"), "{e}");
        let plain = r#"{"v":1,"token":"good-token","transport":"plaintext","cert_sha256":""}"#;
        assert!(resolve(Some(plain), Some(cert()), None).is_err());
    }

    #[test]
    fn environment_token_wins_and_skips_the_keychain() {
        let creds = resolve(None, Some(cert()), Some("env-token".into())).unwrap();
        assert_eq!(creds.token.expose(), "env-token");
    }

    #[test]
    fn missing_or_odd_tokens_are_refused() {
        assert!(matches!(resolve(None, Some(cert()), None), Err(LoadError::NoToken)));
        assert!(resolve(None, Some(cert()), Some("has space".into())).is_err());
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p bureau-core credentials`
Expected: FAIL to compile.

- [ ] **Step 3: Implement**

```rust
//! What the companion connects with: the token from the keychain (or $BUREAU_TOKEN) and the
//! certificate pinned at pairing, checked against each other. Read again before every connection,
//! so `bureau pair` takes effect without a restart.

use std::path::Path;

use rustls::pki_types::CertificateDer;

use crate::secrets::{CredentialError, SECRETS, Token, Transport, parse_board_credential};
use crate::tls::{CertError, load_cert, sha256_hex};

#[derive(Debug, Clone)]
pub struct Credentials {
    pub token: Token,
    pub pin: CertificateDer<'static>,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("no board token: pair this computer with `bureau pair`")]
    NoToken,
    #[error("{0}")]
    Credential(String),
    #[error(transparent)]
    Cert(#[from] CertError),
    #[error("couldn't read the OS keychain: {0}")]
    Keychain(String),
}

impl From<CredentialError> for LoadError {
    fn from(e: CredentialError) -> Self {
        LoadError::Credential(e.to_string())
    }
}

const PAIR_AGAIN: &str = "this computer was paired without encryption; pair again with `bureau pair`";

/// Pure rules: `stored` is the keychain's `board-token` value, `pin` the saved certificate.
pub fn resolve(stored: Option<&str>, pin: Option<CertificateDer<'static>>, env_token: Option<String>) -> Result<Credentials, LoadError> {
    let token = match env_token.filter(|t| !t.is_empty()) {
        Some(t) => Token::new(t),
        None => {
            let Some(raw) = stored.filter(|r| !r.is_empty()) else { return Err(LoadError::NoToken) };
            let cred = parse_board_credential(raw)?;
            match (cred.transport, &pin) {
                (Transport::Plaintext, _) | (_, None) => return Err(LoadError::Credential(PAIR_AGAIN.into())),
                (Transport::Tls, Some(p)) if sha256_hex(p) != cred.cert_sha256 => {
                    return Err(LoadError::Credential(
                        "the saved board certificate does not match the board credential; run `bureau pair` again".into(),
                    ));
                }
                _ => cred.token,
            }
        }
    };
    if token.is_empty() {
        return Err(LoadError::NoToken);
    }
    if !token.expose().bytes().all(|b| (33..127).contains(&b)) {
        return Err(LoadError::Credential("the board token contains invalid characters".into()));
    }
    let pin = pin.ok_or_else(|| LoadError::Credential(PAIR_AGAIN.into()))?;
    Ok(Credentials { token, pin })
}

/// The credentials saved on this computer (config folder + OS keychain).
pub fn load(dir: &Path) -> Result<Credentials, LoadError> {
    let pin = load_cert(dir)?.map(|(_, der)| der);
    let env_token = std::env::var("BUREAU_TOKEN").ok();
    let stored = if env_token.as_deref().is_some_and(|t| !t.is_empty()) {
        None
    } else {
        match crate::system_keyring() {
            Some(k) => k.get(SECRETS[0].keyring_user).map_err(|e| LoadError::Keychain(e.to_string()))?,
            None => None,
        }
    };
    resolve(stored.as_deref(), pin, env_token)
}
```

In `lib.rs` add `pub mod credentials;`.

- [ ] **Step 4: Run the tests**

Run: `cargo test -p bureau-core credentials`
Expected: 6 passed.

- [ ] **Step 5: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: board credentials checked against the pinned certificate"
```

---

### Task 8: The board link (TCP → TLS → WebSocket)

**Files:**
- Create: `companion-rs/crates/bureau-core/src/link.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

Rules: straight to the board, no proxy; 10 s for name lookup + TCP + TLS + WebSocket handshake together (`app.py` CONNECT_TIMEOUT_S: the first `bureau.local` lookup on Windows has taken 5.6 s); the TLS name is always `bureau-board.invalid`; the URL is `wss://<host>:<tls_port>/ws`.

- [ ] **Step 1: Implement** (exercised by Task 6's handshake test for TLS, by the real-board check in Task 9 and the mock-board test in Task 15)

```rust
//! Connecting to the board: TCP straight to it (never a proxy), TLS with the pinned verifier,
//! then the WebSocket handshake on /ws.

use std::time::Duration;

use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::credentials::Credentials;
use crate::tls::{client_config, is_certificate_error, server_name};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub type BoardSocket = WebSocketStream<TlsStream<TcpStream>>;

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("the board didn't answer within {} s", CONNECT_TIMEOUT.as_secs())]
    Timeout,
    #[error("the board's certificate isn't the one saved when this computer was paired; pair again")]
    Certificate,
    #[error("couldn't reach the board: {0}")]
    Unreachable(String),
}

pub fn url(host: &str, port: u16) -> String {
    if host.contains(':') { format!("wss://[{host}]:{port}/ws") } else { format!("wss://{host}:{port}/ws") }
}

pub async fn connect(host: &str, port: u16, creds: &Credentials) -> Result<BoardSocket, LinkError> {
    tokio::time::timeout(CONNECT_TIMEOUT, connect_inner(host, port, creds)).await.map_err(|_| LinkError::Timeout)?
}

async fn connect_inner(host: &str, port: u16, creds: &Credentials) -> Result<BoardSocket, LinkError> {
    let tcp = TcpStream::connect((host, port)).await.map_err(|e| LinkError::Unreachable(e.to_string()))?;
    tcp.set_nodelay(true).ok();
    let config = client_config(creds.pin.clone()).map_err(|e| LinkError::Unreachable(e.to_string()))?;
    let tls = TlsConnector::from(config).connect(server_name(), tcp).await.map_err(|e| {
        if is_certificate_error(&e) { LinkError::Certificate } else { LinkError::Unreachable(e.to_string()) }
    })?;
    let request = url(host, port).into_client_request().map_err(|e| LinkError::Unreachable(e.to_string()))?;
    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(1 << 20); // the board never sends anything near this
    let (ws, _response) = tokio_tungstenite::client_async_with_config(request, tls, Some(ws_config))
        .await
        .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    #[test]
    fn url_brackets_ipv6() {
        assert_eq!(super::url("bureau.local", 443), "wss://bureau.local:443/ws");
        assert_eq!(super::url("fe80::1", 443), "wss://[fe80::1]:443/ws");
    }
}
```

In `lib.rs` add `pub mod link;`. (If your tokio-tungstenite version makes `WebSocketConfig` fields private, use its builder method `WebSocketConfig::default().max_message_size(Some(1 << 20))`.)

- [ ] **Step 2: Run the tests**

Run: `cargo test -p bureau-core link`
Expected: 1 passed.

- [ ] **Step 3: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: board link over pinned TLS"
```

---

### Task 9: CHECKPOINT: `bureau probe` against the real board

This is the spec's one-day spike. It proves, on your PC and your board, that rustls talks to the board's mbedTLS, that the pin and the token from Credential Manager are right. **If it fails, stop and report the exact error; do not continue with Task 10.**

**Files:**
- Modify: `companion-rs/crates/bureau-cli/src/main.rs`

- [ ] **Step 1: Write the CLI with `probe`**

```rust
use clap::{Parser, Subcommand};

use bureau_core::config;
use bureau_core::credentials;
use bureau_core::link;
use bureau_core::paths::config_dir;
use bureau_core::protocol::{Hello, Message, Reply, classify_reply, hello};

#[derive(Parser)]
#[command(name = "bureau", version, about = "Bureau desk display companion")]
struct Cli {
    /// The board's name or address (default: [board] host in config.toml)
    #[arg(long, global = true)]
    host: Option<String>,
    /// The board's encrypted port (default: [board] tls_port)
    #[arg(long, global = true)]
    port: Option<u16>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in once and report what the board answers (doesn't take the board from another companion)
    Probe,
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "computer".into())
        .split('.')
        .next()
        .unwrap_or("computer")
        .to_string()
}

pub fn os_name() -> &'static str {
    if cfg!(windows) { "windows" } else if cfg!(target_os = "macos") { "macos" } else { "linux" }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let cli = Cli::parse();
    let dir = config_dir();
    let cfg = match config::load(&dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let host = cli.host.clone().unwrap_or(cfg.board.host.clone());
    let port = cli.port.unwrap_or(cfg.board.tls_port);
    match cli.command {
        Some(Command::Probe) => probe(&dir, &host, port).await,
        None => {
            eprintln!("nothing to do yet: try `bureau probe`");
            std::process::ExitCode::FAILURE
        }
    }
}

async fn probe(dir: &std::path::Path, host: &str, port: u16) -> std::process::ExitCode {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as Ws;

    let creds = match credentials::load(dir) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("credentials: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!("pinned certificate {}", bureau_core::tls::fingerprint(&creds.pin));
    let mut ws = match link::connect(host, port, &creds).await {
        Ok(ws) => ws,
        Err(e) => {
            eprintln!("{e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    println!("TLS and WebSocket up: {}", link::url(host, port));
    // yield: true, so a running Python companion keeps the board (the answer is then `busy`,
    // which still proves the token: the board checks it first).
    let h = hello(&Hello {
        token: creds.token.expose(),
        version: env!("CARGO_PKG_VERSION"),
        os: os_name(),
        computer: &computer_name(),
        capabilities: &[],
        yield_: true,
    });
    if ws.send(Ws::text(h.encode())).await.is_err() {
        eprintln!("the board closed the connection");
        return std::process::ExitCode::FAILURE;
    }
    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next()).await;
    let _ = ws.close(None).await;
    let text = match reply {
        Ok(Some(Ok(frame))) if frame.is_text() => frame.into_text().map(|t| t.to_string()).unwrap_or_default(),
        _ => {
            eprintln!("no answer to hello within 5 s");
            return std::process::ExitCode::FAILURE;
        }
    };
    match Message::decode(&text).map(|m| classify_reply(&m)) {
        Ok(Reply::Welcome(w)) => println!("signed in: board firmware {}", w.firmware.as_deref().unwrap_or("?")),
        Ok(Reply::Busy { by, .. }) => println!("token accepted; the board is in use by {}", if by.is_empty() { "another companion" } else { &by }),
        Ok(Reply::Refused { code }) => {
            eprintln!("refused: {code}");
            return std::process::ExitCode::FAILURE;
        }
        Ok(Reply::Unexpected(t)) => {
            eprintln!("expected welcome, got {t}");
            return std::process::ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("bad answer: {e}");
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}
```

Add dependencies: `cargo add -p bureau-cli futures-util tokio-tungstenite --no-default-features`.

- [ ] **Step 2: Run it on this PC, with the Python tray app still running**

Run: `cargo run -p bureau-cli -- probe`
Expected: three lines:
```
pinned certificate 43C3 2691 3E1C AAB4
TLS and WebSocket up: wss://bureau.local:443/ws
token accepted; the board is in use by GEORGE-PC
```
(or `signed in: board firmware 0.2.xxxx` if no companion is running). The fingerprint must be the one the board shows in Settings > Computer.

If it fails: `certificate` → the verifier rejects the real board (compare with Task 6 results); a TLS alert like `HandshakeFailure` → no common cipher suite between rustls and the board's mbedTLS; `credentials:` → the Credential Manager read (Task 5). Stop and report.

- [ ] **Step 3: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: bureau probe, checked against the real board"
```

---

### Task 10: Reconnect policy (`next_step`)

**Files:**
- Create: `companion-rs/crates/bureau-core/src/reconnect.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

A straight port of `app.py` `next_step` and its constants; the tests are the Python table (`companion/tests/test_board_link.py::test_next_step`).

- [ ] **Step 1: Write the failing tests** (bottom of `reconnect.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use Level::*;
    use Outcome::*;

    fn s(secs: f64) -> Duration {
        Duration::from_secs_f64(secs)
    }

    #[test]
    fn matches_the_python_table() {
        // outcome, delay, session, yielding, credentials_changed -> state, sleep, next delay, level, keep yielding
        let cases: &[(Outcome, f64, Option<f64>, bool, bool, (Option<State>, f64, f64, Option<Level>, bool))] = &[
            (Lost, 1.0, None, false, false, (None, 1.0, 2.0, Some(Warn), false)),
            (Lost, 16.0, None, false, false, (None, 16.0, 30.0, Some(Warn), false)),
            (Lost, 30.0, None, false, false, (None, 30.0, 30.0, Some(Warn), false)),
            (Lost, 4.0, None, true, false, (None, 4.0, 8.0, Some(Debug), true)),
            (Lost, 8.0, Some(31.0), false, false, (None, 1.0, 2.0, Some(Warn), false)),
            (Lost, 8.0, Some(5.0), false, false, (None, 8.0, 16.0, Some(Warn), false)),
            (Closed, 2.0, Some(1.0), false, false, (None, 2.0, 4.0, None, false)),
            (Crashed, 2.0, None, false, false, (None, 2.0, 4.0, Some(Error), false)),
            (Auth, 1.0, None, true, false, (Some(State::Error), 30.0, 30.0, Some(Error), false)),
            (Auth, 8.0, None, false, true, (Some(State::Error), 1.0, 2.0, Some(Info), false)),
            (Certificate, 1.0, None, true, false, (Some(State::Error), 30.0, 30.0, Some(Error), false)),
            (Busy, 8.0, None, false, false, (Some(State::Busy), 10.0, 1.0, Some(Warn), true)),
        ];
        for (outcome, delay, session, yielding, changed, want) in cases {
            let step = next_step(*outcome, s(*delay), session.map(s), *yielding, *changed);
            let got = (step.state, step.sleep.as_secs_f64(), step.delay.as_secs_f64(), step.level, step.keep_yielding);
            assert_eq!(got, *want, "{outcome:?} delay={delay} session={session:?} yielding={yielding}");
        }
    }

    #[test]
    fn error_states_say_pair_again() {
        for o in [Auth, Certificate] {
            assert!(next_step(o, s(1.0), None, false, false).detail.contains("pair again"));
        }
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p bureau-core reconnect`
Expected: FAIL to compile.

- [ ] **Step 3: Implement**

```rust
//! What the reconnect loop does after each attempt, as a pure function (no sockets, no clock):
//! how long to wait, what to show, how loudly to log, whether to keep deferring to another
//! companion. A port of app.py `next_step`.

use std::time::Duration;

pub const BUSY_RETRY: Duration = Duration::from_secs(10);
pub const BACKOFF_START: Duration = Duration::from_secs(1);
pub const BACKOFF_MAX: Duration = Duration::from_secs(30);
pub const REFUSED_RETRY: Duration = Duration::from_secs(30);
pub const STABLE_SESSION: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A session that ended quietly.
    Closed,
    /// Another companion has the board.
    Busy,
    /// Our token was refused (or our saved credentials are unusable).
    Auth,
    /// Not the board we paired with.
    Certificate,
    /// The connection failed or dropped.
    Lost,
    /// A bug.
    Crashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Busy,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// None leaves the shown state as it is.
    pub state: Option<State>,
    pub detail: String,
    pub sleep: Duration,
    /// The backoff for the attempt after the next one.
    pub delay: Duration,
    pub level: Option<Level>,
    pub keep_yielding: bool,
}

pub fn next_step(outcome: Outcome, delay: Duration, session: Option<Duration>, yielding: bool, credentials_changed: bool) -> Step {
    let mut delay = delay;
    let (mut state, mut detail, mut level, mut keep) = (None, String::new(), None, yielding);
    match outcome {
        Outcome::Busy => {
            return Step {
                state: Some(State::Busy),
                detail: String::new(),
                sleep: BUSY_RETRY,
                delay: BACKOFF_START,
                level: Some(Level::Warn),
                keep_yielding: true,
            };
        }
        Outcome::Auth => {
            keep = false;
            state = Some(State::Error);
            detail = "the board rejected this computer; pair again".into();
            if credentials_changed {
                level = Some(Level::Info);
                delay = BACKOFF_START;
            } else {
                level = Some(Level::Error);
                delay = REFUSED_RETRY;
            }
        }
        Outcome::Certificate => {
            keep = false;
            state = Some(State::Error);
            detail = "the board's certificate changed; pair again".into();
            level = Some(Level::Error);
            delay = REFUSED_RETRY;
        }
        Outcome::Lost => level = Some(if yielding { Level::Debug } else { Level::Warn }),
        Outcome::Crashed => level = Some(Level::Error),
        Outcome::Closed => {}
    }
    if session.is_some_and(|s| s >= STABLE_SESSION) {
        delay = BACKOFF_START;
    }
    Step { state, detail, sleep: delay, delay: (delay * 2).min(BACKOFF_MAX), level, keep_yielding: keep }
}
```

In `lib.rs` add `pub mod reconnect;`.

- [ ] **Step 4: Run the tests**

Run: `cargo test -p bureau-core reconnect`
Expected: 2 passed.

- [ ] **Step 5: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: reconnect policy, ported with the Python test table"
```

---

### Task 11: Feeds

**Files:**
- Create: `companion-rs/crates/bureau-core/src/feed.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

A feed makes one kind of outbound message on its own period. A feed's error is reported and the feed carries on; only a closed channel (the session ended) stops it.

- [ ] **Step 1: Write the failing test** (bottom of `feed.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    struct Counter(u32);
    impl Feed for Counter {
        fn name(&self) -> &'static str { "counter" }
        fn period(&self) -> Duration { Duration::from_millis(10) }
        fn capabilities(&self) -> Vec<&'static str> { vec![] }
        fn next(&mut self) -> Result<Option<Message>, String> {
            self.0 += 1;
            match self.0 {
                2 => Err("a hiccup".into()),       // reported, the feed goes on
                3 => Ok(None),                      // nothing new this time
                _ => Ok(Some(Message::new("counter", Map::new()))),
            }
        }
    }

    #[tokio::test]
    async fn feeds_survive_errors_and_stop_when_the_session_ends() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let errors = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = errors.clone();
        let task = tokio::spawn(run_feeds(vec![Box::new(Counter(0))], tx, move |name, e| seen.lock().unwrap().push(format!("{name}: {e}"))));
        for _ in 0..3 {
            assert_eq!(rx.recv().await.unwrap().kind, "counter");
        }
        drop(rx);
        tokio::time::timeout(Duration::from_secs(2), task).await.unwrap().unwrap();
        assert_eq!(errors.lock().unwrap().as_slice(), ["counter: a hiccup"]);
    }
}
```

- [ ] **Step 2: Run it to see it fail**

Run: `cargo test -p bureau-core feed`
Expected: FAIL to compile.

- [ ] **Step 3: Implement**

```rust
//! One Feed per outbound message type, each on its own period (feeds.py's Feed/FeedRunner).

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::protocol::Message;

pub trait Feed: Send + 'static {
    fn name(&self) -> &'static str;
    fn period(&self) -> Duration;
    /// What this feed adds to `hello` (empty if it can't provide anything here).
    fn capabilities(&self) -> Vec<&'static str>;
    /// The message to send now; None when there is nothing new.
    fn next(&mut self) -> Result<Option<Message>, String>;
}

/// Runs every feed until the receiving side (the session) is gone. `on_error` hears each failure.
pub async fn run_feeds<F>(feeds: Vec<Box<dyn Feed>>, tx: mpsc::Sender<Message>, on_error: F)
where
    F: Fn(&'static str, &str) + Send + Sync + Clone + 'static,
{
    let mut tasks = JoinSet::new();
    for mut feed in feeds {
        let tx = tx.clone();
        let on_error = on_error.clone();
        tasks.spawn(async move {
            let mut tick = tokio::time::interval(feed.period());
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                match feed.next() {
                    Ok(Some(msg)) => {
                        if tx.send(msg).await.is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(e) => on_error(feed.name(), &e),
                }
                if tx.is_closed() {
                    return;
                }
            }
        });
    }
    drop(tx);
    while tasks.join_next().await.is_some() {}
}
```

In `lib.rs` add `pub mod feed;`.

- [ ] **Step 4: Run the test**

Run: `cargo test -p bureau-core feed`
Expected: 1 passed.

- [ ] **Step 5: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: feeds and their runner"
```

---

### Task 12: Stats from the Windows API

**Files:**
- Modify: `companion-rs/crates/bureau-providers/src/lib.rs`
- Create: `companion-rs/crates/bureau-providers/src/windows.rs`

`stats.cpu.load` from `GetSystemTimes` deltas (kernel time includes idle); `stats.ram` from `GlobalMemoryStatusEx` (used = total − available, as psutil reports it on Windows). Unknown values are `null`, never 0. `temp` is always `null` on Windows (no reliable user-mode API: spec). The stats feed sends every second, even with nothing known (it is the board's heartbeat: offline after 5 s of silence).

- [ ] **Step 1: Write the failing tests** (bottom of `lib.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cpu_load_from_time_deltas() {
        // (idle, kernel incl. idle, user)
        assert_eq!(cpu_load((100, 200, 100), (175, 300, 200)), Some(62.5)); // busy 125 of 200
        assert_eq!(cpu_load((100, 200, 100), (100, 200, 100)), None); // no time passed
        assert_eq!(cpu_load((100, 200, 100), (300, 300, 100)), Some(0.0)); // idle can't exceed total
    }

    #[test]
    fn ram_in_megabytes() {
        let r = ram_mb(32 * 1024 * 1024 * 1024, 18 * 1024 * 1024 * 1024);
        assert_eq!((r.used_mb, r.total_mb), (14 * 1024, 32 * 1024));
    }

    #[test]
    fn unknown_load_is_null_and_missing_sections_are_left_out() {
        let s = Stats { cpu: Some(Cpu { load: None }), ram: None };
        assert_eq!(serde_json::Value::Object(s.to_data()), json!({"cpu": {"load": null, "temp": null}}));
    }

    #[test]
    fn stats_feed_always_sends() {
        struct Nothing;
        impl StatsProvider for Nothing {
            fn capabilities(&self) -> Vec<&'static str> { vec![] }
            fn read(&mut self) -> Stats { Stats::default() }
        }
        let mut f = StatsFeed::new(Box::new(Nothing));
        use bureau_core::feed::Feed;
        let m = f.next().unwrap().unwrap();
        assert_eq!((m.kind.as_str(), m.data.len()), ("stats", 0));
    }
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p bureau-providers`
Expected: FAIL to compile.

- [ ] **Step 3: Implement `lib.rs`**

```rust
//! What the companion reads from this computer, through the OS's own API.

use std::time::Duration;

use bureau_core::feed::Feed;
use bureau_core::protocol::Message;
use serde_json::{Map, Value, json};

#[cfg(windows)]
pub mod windows;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cpu {
    pub load: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ram {
    pub used_mb: u64,
    pub total_mb: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    pub cpu: Option<Cpu>,
    pub ram: Option<Ram>,
}

impl Stats {
    /// The `stats` payload: only the sections this computer has; unknown values as null.
    pub fn to_data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        if let Some(cpu) = self.cpu {
            data.insert("cpu".into(), json!({"load": cpu.load, "temp": null}));
        }
        if let Some(ram) = self.ram {
            data.insert("ram".into(), json!({"used_mb": ram.used_mb, "total_mb": ram.total_mb}));
        }
        data
    }
}

pub trait StatsProvider: Send {
    fn capabilities(&self) -> Vec<&'static str>;
    fn read(&mut self) -> Stats;
}

/// Percent busy between two (idle, kernel, user) samples; kernel time includes idle time.
pub fn cpu_load(prev: (u64, u64, u64), now: (u64, u64, u64)) -> Option<f64> {
    let idle = now.0.saturating_sub(prev.0);
    let total = now.1.saturating_sub(prev.1) + now.2.saturating_sub(prev.2);
    if total == 0 {
        return None;
    }
    let busy = total.saturating_sub(idle) as f64 / total as f64 * 100.0;
    Some((busy.clamp(0.0, 100.0) * 10.0).round() / 10.0)
}

pub fn ram_mb(total_bytes: u64, available_bytes: u64) -> Ram {
    const MB: u64 = 1024 * 1024;
    Ram { used_mb: total_bytes.saturating_sub(available_bytes) / MB, total_mb: total_bytes / MB }
}

/// This OS's stats provider (M0: Windows; elsewhere nothing yet, so nothing is advertised).
pub fn system_stats() -> Box<dyn StatsProvider> {
    #[cfg(windows)]
    {
        Box::new(windows::WindowsStats::default())
    }
    #[cfg(not(windows))]
    {
        struct NoStats;
        impl StatsProvider for NoStats {
            fn capabilities(&self) -> Vec<&'static str> { vec![] }
            fn read(&mut self) -> Stats { Stats::default() }
        }
        Box::new(NoStats)
    }
}

pub struct StatsFeed {
    provider: Box<dyn StatsProvider>,
}

impl StatsFeed {
    pub fn new(provider: Box<dyn StatsProvider>) -> Self {
        Self { provider }
    }
}

impl Feed for StatsFeed {
    fn name(&self) -> &'static str {
        "stats"
    }
    fn period(&self) -> Duration {
        Duration::from_secs(1) // also the heartbeat: the board marks us offline after 5 s
    }
    fn capabilities(&self) -> Vec<&'static str> {
        self.provider.capabilities()
    }
    fn next(&mut self) -> Result<Option<Message>, String> {
        Ok(Some(Message::new("stats", self.provider.read().to_data())))
    }
}
```

- [ ] **Step 4: Implement `windows.rs`**

```rust
//! Stats through the Windows API.

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::{Cpu, Stats, StatsProvider, cpu_load, ram_mb};

fn ticks(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

#[derive(Default)]
pub struct WindowsStats {
    prev: Option<(u64, u64, u64)>,
}

impl WindowsStats {
    fn times() -> Option<(u64, u64, u64)> {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        // SAFETY: three valid out-pointers to FILETIMEs on our stack.
        unsafe { GetSystemTimes(Some(&mut idle as *mut _), Some(&mut kernel as *mut _), Some(&mut user as *mut _)) }.ok()?;
        Some((ticks(idle), ticks(kernel), ticks(user)))
    }
}

impl StatsProvider for WindowsStats {
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["stats.cpu", "stats.ram"]
    }

    fn read(&mut self) -> Stats {
        let now = Self::times();
        let load = match (self.prev, now) {
            (Some(p), Some(n)) => cpu_load(p, n),
            _ => None, // the first reading has nothing to compare with: unknown, not 0
        };
        self.prev = now;
        let mut mem = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: `mem` is a valid MEMORYSTATUSEX with dwLength set, as the API requires.
        let ram = unsafe { GlobalMemoryStatusEx(&mut mem) }.ok().map(|_| ram_mb(mem.ullTotalPhys, mem.ullAvailPhys));
        Stats { cpu: Some(Cpu { load }), ram }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_computer() {
        let mut s = WindowsStats::default();
        let first = s.read();
        assert_eq!(first.cpu.unwrap().load, None);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let second = s.read();
        let load = second.cpu.unwrap().load.expect("a load after two samples");
        assert!((0.0..=100.0).contains(&load));
        let ram = second.ram.expect("memory status");
        assert!(ram.total_mb > 512 && ram.used_mb <= ram.total_mb);
    }
}
```

- [ ] **Step 5: Run the tests**

Run: `cargo test -p bureau-providers`
Expected: 4 passed everywhere, 5 on Windows.

- [ ] **Step 6: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: CPU and RAM through the Windows API, and the stats feed"
```

---

### Task 13: The instance lock (`companion.lock`)

**Files:**
- Create: `companion-rs/crates/bureau-core/src/lock.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`

Same file as Python (`<config dir>/companion.lock`), so Python and Rust exclude each other. `std::fs::File::try_lock` is `LockFileEx` (exclusive, fail immediately) on Windows, overlapping Python's one-byte `msvcrt.locking`, and `flock` on Unix, the same call Python makes.

- [ ] **Step 1: Write the failing test** (bottom of `lock.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCK_NAME);
        let first = InstanceLock::acquire(&path).unwrap().expect("free at first");
        assert!(InstanceLock::acquire(&path).unwrap().is_none(), "a second holder must be refused");
        drop(first);
        assert!(InstanceLock::acquire(&path).unwrap().is_some(), "free again once released");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOCK_NAME);
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), &path).unwrap();
        assert!(InstanceLock::acquire(&path).is_err());
    }
}
```

- [ ] **Step 2: Run it to see it fail**

Run: `cargo test -p bureau-core lock`
Expected: FAIL to compile.

- [ ] **Step 3: Implement**

```rust
//! One companion per computer (single_instance.py): Python and Rust lock the same file.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::Path;

pub const LOCK_NAME: &str = "companion.lock";

pub const ALREADY_RUNNING: &str = "another Bureau companion is already running on this computer \
    (`bureau run` or the tray icon). Stop it first; two companions on one board keep replacing each other.";

pub struct InstanceLock {
    _file: File, // the OS releases the lock when this closes
}

impl InstanceLock {
    /// Some(lock) when this process now holds it; None when another companion does.
    pub fn acquire(path: &Path) -> io::Result<Option<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(io::Error::other("the companion lock file is a symlink"));
        }
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        file.set_len(0)?;
        write!(file, "{}", std::process::id())?;
        file.flush()?;
        Ok(Some(Self { _file: file }))
    }
}
```

In `lib.rs` add `pub mod lock;`.

- [ ] **Step 4: Run the test**

Run: `cargo test -p bureau-core lock`
Expected: passes (1 on Windows, 2 on Unix).

- [ ] **Step 5: Check against the Python lock on this PC (manual, Windows)**

With the Python tray app running:

```powershell
cargo test -p bureau-core lock          # unaffected: uses a temp folder
$env:RUST_LOG="info"; cargo run -p bureau-cli -- run   # after Task 14: must print the ALREADY_RUNNING text and exit 1
```

Record the result in the commit message of Task 14.

- [ ] **Step 6: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: companion.lock shared with the Python companion"
```

---

### Task 14: The session and `bureau run`

**Files:**
- Create: `companion-rs/crates/bureau-core/src/session.rs`
- Create: `companion-rs/crates/bureau-cli/src/run.rs`
- Modify: `companion-rs/crates/bureau-core/src/lib.rs`, `companion-rs/crates/bureau-cli/src/main.rs`

The session: send `hello`, wait 5 s for the answer, then send what the feeds make and read what the board sends until the connection ends. `error replaced/busy` at any time → Busy. M0 ignores every other board message (`action` handling is M1) except logging `diag`'s firmware at debug level.

- [ ] **Step 1: Implement `session.rs`**

```rust
//! One connection's life after the link is up: hello, welcome, then feeds out and board messages in.

use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::feed::{Feed, run_feeds};
use crate::link::BoardSocket;
use crate::protocol::{Message, Reply, Welcome, classify_reply};
use crate::text::{printable, scrub};

pub const HELLO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// The board closed the connection, or we stopped.
    Closed,
    /// Another companion has the board (`replaced` or `busy`); the text says who.
    Busy(String),
    /// The board refused our hello (`bad_token`, ...).
    Refused(String),
    /// The connection broke, or the board said something that isn't the protocol.
    Lost(String),
}

pub struct SessionResult {
    pub end: End,
    /// How long we were signed in; None if the board never welcomed us.
    pub signed_in_for: Option<Duration>,
    pub welcome: Option<Welcome>,
}

fn describe_busy(code: &str, by: &str) -> String {
    let who = if by.is_empty() { "another companion".to_string() } else { format!("another companion (on {by})") };
    let verb = if code == "replaced" { "took over" } else { "is using" };
    format!("{who} {verb} the board")
}

pub async fn run(mut ws: BoardSocket, hello: Message, token: &str, feeds: Vec<Box<dyn Feed>>) -> SessionResult {
    let not_signed_in = |end| SessionResult { end, signed_in_for: None, welcome: None };
    if ws.send(Ws::text(hello.encode())).await.is_err() {
        return not_signed_in(End::Lost("the board closed the connection".into()));
    }
    let first = match tokio::time::timeout(HELLO_TIMEOUT, ws.next()).await {
        Ok(Some(Ok(frame))) if frame.is_text() => frame.into_text().map(|t| t.to_string()).unwrap_or_default(),
        Ok(Some(Ok(_))) => return not_signed_in(End::Lost("expected welcome, got a binary frame".into())),
        Ok(Some(Err(e))) => return not_signed_in(End::Lost(e.to_string())),
        Ok(None) => return not_signed_in(End::Lost("the board closed the connection".into())),
        Err(_) => return not_signed_in(End::Lost("no answer to hello within 5 s".into())),
    };
    let welcome = match Message::decode(&first).map(|m| classify_reply(&m)) {
        Ok(Reply::Welcome(w)) => w,
        Ok(Reply::Busy { code, by }) => return not_signed_in(End::Busy(describe_busy(&code, &by))),
        Ok(Reply::Refused { code }) => return not_signed_in(End::Refused(scrub(&code, &[token]))),
        Ok(Reply::Unexpected(t)) => return not_signed_in(End::Lost(format!("expected welcome, got {t}"))),
        Err(e) => return not_signed_in(End::Lost(e.to_string())),
    };
    let started = Instant::now();
    let (tx, mut rx) = mpsc::channel::<Message>(32);
    let feeds_task = tokio::spawn(run_feeds(feeds, tx, |name, e| tracing::warn!("{name}: {e}")));
    let end = loop {
        tokio::select! {
            out = rx.recv() => {
                let Some(msg) = out else { break End::Closed };
                if let Err(e) = ws.send(Ws::text(msg.encode())).await {
                    break End::Lost(e.to_string());
                }
            }
            incoming = ws.next() => match incoming {
                None => break End::Closed,
                Some(Err(e)) => break End::Lost(e.to_string()),
                Some(Ok(frame)) if frame.is_close() => break End::Closed,
                Some(Ok(frame)) if frame.is_text() => {
                    let text = frame.into_text().map(|t| t.to_string()).unwrap_or_default();
                    match Message::decode(&text) {
                        Ok(m) => match classify_reply(&m) {
                            Reply::Busy { code, by } => break End::Busy(describe_busy(&code, &by)),
                            _ if m.kind == "diag" => tracing::debug!(
                                "board diag: firmware {}",
                                m.data.get("firmware").and_then(|v| v.as_str()).map(|s| printable(s, 32)).unwrap_or_default()
                            ),
                            _ => {} // M0 ignores the rest (actions arrive in M1)
                        },
                        Err(e) => tracing::warn!("bad message from board: {e}"),
                    }
                }
                Some(Ok(_)) => {} // ping/pong are answered by tungstenite; binary isn't expected
            }
        }
    };
    drop(rx);
    feeds_task.abort();
    let _ = ws.close(None).await;
    SessionResult { end, signed_in_for: Some(started.elapsed()), welcome: Some(welcome) }
}
```

In `lib.rs` add `pub mod session;`.

- [ ] **Step 2: Implement `run.rs`** (the loop: credentials re-read every time, link, session, `next_step`)

```rust
//! `bureau run`: connect, run a session, decide what next (reconnect::next_step), repeat.

use std::path::Path;

use bureau_core::config::BoardConfig;
use bureau_core::credentials::{self, LoadError};
use bureau_core::feed::Feed;
use bureau_core::link::{self, LinkError};
use bureau_core::lock::{ALREADY_RUNNING, InstanceLock, LOCK_NAME};
use bureau_core::protocol::{Hello, hello};
use bureau_core::reconnect::{BACKOFF_START, Level, Outcome, next_step};
use bureau_core::session::{self, End};
use bureau_providers::{StatsFeed, system_stats};

use crate::{computer_name, os_name};

fn make_feeds() -> Vec<Box<dyn Feed>> {
    vec![Box::new(StatsFeed::new(system_stats()))]
}

fn log(level: Option<Level>, text: &str) {
    match level {
        Some(Level::Debug) => tracing::debug!("{text}"),
        Some(Level::Info) => tracing::info!("{text}"),
        Some(Level::Warn) => tracing::warn!("{text}"),
        Some(Level::Error) => tracing::error!("{text}"),
        None => {}
    }
}

pub async fn run(dir: &Path, board: &BoardConfig) -> std::process::ExitCode {
    let _lock = match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(l)) => l,
        Ok(None) => {
            eprintln!("{ALREADY_RUNNING}");
            return std::process::ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("couldn't take the companion lock: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let mut delay = BACKOFF_START;
    let mut yielding = false;
    let mut last_token: Option<String> = None;
    loop {
        let attempt = async {
            let creds = credentials::load(dir)?;
            let changed = last_token.as_deref().is_some_and(|t| t != creds.token.expose());
            last_token = Some(creds.token.expose().to_string());
            let feeds = make_feeds();
            let caps: Vec<&'static str> = feeds.iter().flat_map(|f| f.capabilities()).collect();
            let computer = computer_name();
            let h = hello(&Hello {
                token: creds.token.expose(),
                version: env!("CARGO_PKG_VERSION"),
                os: os_name(),
                computer: &computer,
                capabilities: &caps,
                yield_: yielding,
            });
            tracing::info!("connecting to {}", link::url(&board.host, board.tls_port));
            let ws = link::connect(&board.host, board.tls_port, &creds).await?;
            let result = session::run(ws, h, creds.token.expose(), feeds).await;
            Ok::<_, AttemptError>((result, changed))
        };
        let (outcome, session_len, text, changed) = tokio::select! {
            r = attempt => match r {
                Ok((result, changed)) => {
                    if let Some(w) = &result.welcome {
                        tracing::info!("connected to board (firmware {})", w.firmware.as_deref().unwrap_or("?"));
                    }
                    let (o, t) = match result.end {
                        End::Closed => (Outcome::Closed, "the board closed the connection".to_string()),
                        End::Busy(who) => (Outcome::Busy, who),
                        End::Refused(code) => (Outcome::Auth, format!("refused: {code}")),
                        End::Lost(why) => (Outcome::Lost, why),
                    };
                    (o, result.signed_in_for, t, changed)
                }
                Err(AttemptError::Link(LinkError::Certificate)) => (Outcome::Certificate, None, LinkError::Certificate.to_string(), false),
                Err(AttemptError::Link(e)) => (Outcome::Lost, None, e.to_string(), false),
                Err(AttemptError::Credentials(e)) => (Outcome::Auth, None, e.to_string(), false),
            },
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("stopping");
                return std::process::ExitCode::SUCCESS;
            }
        };
        let step = next_step(outcome, delay, session_len, yielding, changed);
        log(step.level, &if step.detail.is_empty() { text } else { format!("{text}: {}", step.detail) });
        if outcome == Outcome::Busy && !yielding {
            tracing::info!("waiting for the other companion to stop (checking every {} s)", step.sleep.as_secs());
        }
        yielding = step.keep_yielding;
        delay = step.delay;
        tokio::select! {
            _ = tokio::time::sleep(step.sleep) => {}
            _ = tokio::signal::ctrl_c() => return std::process::ExitCode::SUCCESS,
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum AttemptError {
    #[error(transparent)]
    Credentials(#[from] LoadError),
    #[error(transparent)]
    Link(#[from] LinkError),
}
```

Add: `cargo add -p bureau-cli thiserror`. In `main.rs`: add `mod run;`, a `Run` variant (`/// Connect to the board and keep sending (the default)`), make `None` and `Some(Command::Run)` call `run::run(&dir, &BoardConfig { host, tls_port: port, ..cfg.board.clone() }).await`, and import `bureau_core::config::BoardConfig`.

- [ ] **Step 3: Build and run the unit tests**

Run: `cargo test --workspace`
Expected: all pass.

- [ ] **Step 4: Run against the real board (manual)**

1. Right-click the Bureau tray icon > Quit (the Python companion).
2. `$env:RUST_LOG="info"; cargo run -p bureau-cli -- run`
3. Expected log: `connecting to wss://bureau.local:443/ws`, `connected to board (firmware 0.2.xxxx)`. On the board: the System page shows CPU and RAM moving; GPU, disk and network tiles are hidden (not 0).
4. Unplug the board's power for 20 s and plug it back: the log shows `Lost` warnings with growing waits (1, 2, 4, 8 s…, at most 30), then reconnects by itself.
5. Ctrl-C stops it. Start the Python tray app again.

- [ ] **Step 5: Commit** (include what you saw in step 4 and Task 13 step 5)

```bash
git add companion-rs
git commit -m "companion-rs: session and bureau run with the Python reconnect policy

Checked on the board: signed in over wss, CPU/RAM shown, reconnected after a power cut,
refused to start while the Python tray app held companion.lock."
```

---

### Task 15: End-to-end against the Python mock board

**Files:**
- Modify: `companion/src/bureau/tools/mock_board.py` (`--tls-dir`)
- Create: `companion-rs/crates/bureau-cli/tests/mock_board.rs`

The test starts `bureau-mock-board --tls --tls-dir <tmp>`, points a temporary config folder at it (`config.toml` with the port, `board-cert.pem` = the mock's certificate, `BUREAU_TOKEN=dev`), runs the real `bureau run` binary for 5 seconds and checks the mock board's output. It needs Python and uv, so it is `#[ignore]` locally and run by CI with `--include-ignored`.

- [ ] **Step 1: Add `--tls-dir` to the mock board**

In `companion/src/bureau/tools/mock_board.py`, after the `--tls` argument:

```python
    ap.add_argument("--tls-dir", type=Path,
                    help="with --tls: write the throwaway identity here (board.crt, board.keyfile) "
                         "instead of a new temporary folder, so a test can pin board.crt")
```

and in `serve()` replace `crt, key = make_identity(Path(tempfile.mkdtemp(prefix="bureau-mock-tls-")))` with:

```python
            folder = args.tls_dir or Path(tempfile.mkdtemp(prefix="bureau-mock-tls-"))
            crt, key = make_identity(folder)
```

Check it: `cd companion && uv run bureau-mock-board --tls --tls-dir ../companion-rs/target/mock-tls --port 18765` prints `mock board on wss://127.0.0.1:18765/ws`, and `../companion-rs/target/mock-tls/board.crt` exists. Ctrl-C. Then `uv run pytest -q` still passes.

- [ ] **Step 2: Write the test**

```rust
//! `bureau run` against the Python mock board over wss, as separate processes.
//! Needs uv: run with `cargo test -p bureau-cli -- --include-ignored`. BUREAU_MOCK_BOARD overrides
//! the command (default: `uv run --project <repo>/companion bureau-mock-board`).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "needs uv and the Python mock board; CI runs it with --include-ignored"]
fn run_signs_in_and_sends_valid_stats_over_wss() {
    let tmp = tempfile::tempdir().unwrap();
    let tls_dir = tmp.path().join("tls");
    let config_dir = tmp.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let port = free_port();

    let mock_cmd = std::env::var("BUREAU_MOCK_BOARD")
        .unwrap_or_else(|_| format!("uv run --project {} bureau-mock-board", repo().join("companion").display()));
    let mut parts = mock_cmd.split_whitespace();
    let mut mock = Command::new(parts.next().unwrap());
    mock.args(parts)
        .args(["--tls", "--tls-dir"])
        .arg(&tls_dir)
        .args(["--port", &port.to_string(), "--token", "dev"])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut mock = Kill(mock.spawn().expect("start the mock board"));

    let (tx, rx) = mpsc::channel::<String>();
    let stdout = mock.0.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    let mut lines = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60); // the first `uv run` may sync
    while !lines.iter().any(|l: &String| l.starts_with("mock board on")) {
        let left = deadline.saturating_duration_since(Instant::now());
        lines.push(rx.recv_timeout(left).expect("the mock board didn't start"));
    }

    std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();
    std::fs::write(config_dir.join("config.toml"), format!("[board]\nhost = \"127.0.0.1\"\ntls_port = {port}\n")).unwrap();

    let companion = Command::new(env!("CARGO_BIN_EXE_bureau"))
        .arg("run")
        .env("BUREAU_CONFIG_DIR", &config_dir)
        .env("BUREAU_TOKEN", "dev")
        .env("RUST_LOG", "info")
        .spawn()
        .unwrap();
    let companion = Kill(companion);
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
            lines.push(l);
        }
    }
    drop(companion);

    let all = lines.join("\n");
    assert!(all.contains("hello from bureau 0.3.0"), "no hello:\n{all}");
    let stats = lines.iter().filter(|l| l.contains("stats ")).count();
    assert!(stats >= 3, "expected a stats message every second, got {stats}:\n{all}");
    assert!(!all.contains("PROTOCOL VIOLATION"), "the mock board found a problem:\n{all}");
}
```

- [ ] **Step 3: Run it**

Run: `cargo test -p bureau-cli -- --include-ignored`
Expected: 1 passed. (On Windows the mock board's stdout lines start with a timestamp; the `contains` checks don't depend on it.)

- [ ] **Step 4: Commit**

```bash
git add companion-rs companion/src/bureau/tools/mock_board.py
git commit -m "companion-rs: end-to-end test of bureau run against the mock board over wss"
```

---

### Task 16: `bureau doctor`

**Files:**
- Create: `companion-rs/crates/bureau-cli/src/doctor.rs`
- Modify: `companion-rs/crates/bureau-cli/src/main.rs`

Prints what this machine supports, never a secret. This is also the real-entries keychain check from the spec: on your PC every secret the Python app saved must show as `found`.

- [ ] **Step 1: Implement**

```rust
//! `bureau doctor`: what this computer has, without printing any secret.

use std::path::Path;

use bureau_core::config::Config;
use bureau_core::lock::{InstanceLock, LOCK_NAME};
use bureau_core::secrets::SECRETS;
use bureau_core::tls::{fingerprint, load_cert};
use bureau_providers::system_stats;

pub fn doctor(dir: &Path, cfg: &Config) -> std::process::ExitCode {
    println!("Bureau {} ({} {})", env!("CARGO_PKG_VERSION"), crate::os_name(), std::env::consts::ARCH);
    println!("Config      {}", dir.display());
    println!("Board       {} (encrypted port {})", cfg.board.host, cfg.board.tls_port);
    match load_cert(dir) {
        Ok(Some((_, der))) => println!("Certificate pinned, fingerprint {}", fingerprint(&der)),
        Ok(None) => println!("Certificate none saved: pair this computer"),
        Err(e) => println!("Certificate {e}"),
    }
    match bureau_core::credentials::load(dir) {
        Ok(_) => println!("Sign-in     ready (token matches the pinned certificate)"),
        Err(e) => println!("Sign-in     {e}"),
    }
    println!("Secrets");
    match bureau_core::system_keyring() {
        Some(k) => {
            for s in SECRETS {
                let state = if std::env::var(s.env).is_ok_and(|v| !v.is_empty()) {
                    format!("from ${}", s.env)
                } else {
                    match k.find(s.keyring_user) {
                        Ok(Some((_, target))) => format!("found (Credential Manager: {target})"),
                        Ok(None) => "missing".into(),
                        Err(e) => format!("unreadable: {e}"),
                    }
                };
                println!("  {:<14} {state}", s.label);
            }
        }
        None => println!("  no keychain support on this OS yet: use the environment variables"),
    }
    match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(_)) => println!("Companion   not running"),
        Ok(None) => println!("Companion   running (companion.lock is held)"),
        Err(e) => println!("Companion   {e}"),
    }
    let mut stats = system_stats();
    println!("Readings    {}", if stats.capabilities().is_empty() { "none on this OS yet".into() } else { stats.capabilities().join(", ") });
    let _ = stats.read();
    std::thread::sleep(std::time::Duration::from_millis(250));
    let s = stats.read();
    if let Some(cpu) = s.cpu {
        println!("  CPU         {}", cpu.load.map(|l| format!("{l:.1} %")).unwrap_or_else(|| "—".into()));
    }
    if let Some(ram) = s.ram {
        println!("  RAM         {} / {} MB", ram.used_mb, ram.total_mb);
    }
    std::process::ExitCode::SUCCESS
}
```

In `main.rs`: `mod doctor;`, a `Doctor` variant (`/// Show what this computer supports`), and `Some(Command::Doctor) => doctor::doctor(&dir, &cfg)`.

- [ ] **Step 2: Run it on this PC**

Run: `cargo run -p bureau-cli -- doctor`
Expected: `Certificate pinned, fingerprint 43C3 2691 3E1C AAB4`; `Sign-in ready`; `board token found (Credential Manager: bureau)` (or `board-token@bureau`); Transit, GitHub and Govee keys `found`; STM `missing` unless you set it; `Companion running` while the tray app runs; CPU and RAM values. No token or key appears anywhere in the output.

- [ ] **Step 3: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: bureau doctor (reads the Python app's keychain entries)"
```

---

### Task 17: Firmware host tests use the Rust TLS check; remove tls_handshake.py

**Files:**
- Modify: `firmware/tests/build.sh:84-85`
- Delete: `firmware/tests/tls_handshake.py`
- Modify: `firmware/tests/test_tls_identity.c:3` (comment)
- Modify: `protocol/fixtures/README.md`

- [ ] **Step 1: Replace the Python call in `build.sh`** (lines 84–85)

```bash
# Real handshakes with those identities, through the Rust companion's pinned verifier
# (companion-rs/crates/bureau-core/tests/tls_board_identities.rs). CI sets BUREAU_REQUIRE_CARGO.
if command -v cargo >/dev/null 2>&1; then
    BUREAU_TLS_IDENTITY_DIR="$PWD/build" cargo test -q --manifest-path ../../companion-rs/Cargo.toml \
        -p bureau-core --test tls_board_identities
elif [ -n "${BUREAU_REQUIRE_CARGO:-}" ]; then
    echo "tls handshake tests: cargo is required here" >&2
    exit 1
else
    echo "tls handshake tests: skipped (no cargo); the companion-rs CI job runs them on protocol/fixtures/tls"
fi
```

- [ ] **Step 2: Update the comment in `test_tls_identity.c` line 3** to:

```c
// build/tls_{test,other}.{crt,key}.der for the Rust TLS test (companion-rs, tls_board_identities.rs),
// which runs real handshakes with them.
```

- [ ] **Step 3: Delete the Python script**

```bash
git rm firmware/tests/tls_handshake.py
```

- [ ] **Step 4: Add the Rust reader to `protocol/fixtures/README.md`'s table**

```markdown
| `companion-rs/crates/bureau-core/tests/fixtures.rs` | Every file decodes as a protocol message of its folder's type and survives a round trip. |
| `companion-rs/crates/bureau-core/tests/tls_board_identities.rs` | `tls/`: real TLS 1.2 handshakes with the board's own identities through the companion's pinned verifier. |
```

- [ ] **Step 5: Run the firmware host tests (WSL, with cargo installed there, or expect the "skipped" line)**

Run (WSL): `firmware/tests/build.sh`
Expected: all firmware tests pass; the last lines show the 3 Rust TLS tests passing, or the "skipped (no cargo)" notice.

- [ ] **Step 6: Commit**

```bash
git add firmware/tests protocol/fixtures/README.md
git commit -m "firmware tests: TLS handshakes through the Rust companion's verifier, not Python"
```

---

### Task 18: CI half `companion-rs`

**Files:**
- Modify: `.github/workflows/ci.yml`

- [ ] **Step 1: Triggers.** Add `companion-rs/**` to both `paths:` lists (pull_request and push). Add a `workflow_dispatch` input:

```yaml
      companion_rs:
        description: Rust companion tests (Linux and Windows) and the Pi build
        type: boolean
        default: true
```

- [ ] **Step 2: The `changes` job.** Add the output `companion_rs: ${{ steps.diff.outputs.companion_rs }}` and, in its script after the `firmware=` line:

```bash
          companion_rs=$both; grep -qE '^(companion-rs/|companion/src/bureau/tools/mock_board\.py$)' <<<"$files" && companion_rs=true
          echo "companion_rs=$companion_rs" >> "$GITHUB_OUTPUT"
```

and extend the `echo "companion=... firmware=..."` line with `companion_rs=$companion_rs`.

- [ ] **Step 3: The job** (after the `companion` job)

```yaml
  companion-rs:
    name: companion-rs (${{ matrix.os }})
    needs: changes
    if: ${{ !cancelled() && (github.event_name == 'workflow_dispatch' && inputs.companion_rs || needs.changes.outputs.companion_rs == 'true') }}
    runs-on: ${{ matrix.os }}
    strategy:
      fail-fast: false
      matrix:
        os: [blacksmith-4vcpu-ubuntu-2404, windows-2025]
    defaults:
      run:
        working-directory: companion-rs
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1  # v7
        with:
          persist-credentials: false
      - uses: astral-sh/setup-uv@2a39bcff78b189a5800d31cfcf0205c7a3e8381e  # v10
        with:
          version: '0.13.12'
          enable-cache: true
          cache-dependency-glob: companion/uv.lock
      # rustup reads rust-toolchain.toml and installs 1.100.0 with rustfmt and clippy.
      - run: rustup show active-toolchain
      - run: cargo fmt --all --check
      - run: cargo clippy --workspace --all-targets -- -D warnings
      # --include-ignored: also the end-to-end test against the Python mock board (needs uv).
      - run: cargo test --workspace -- --include-ignored
      - name: Raspberry Pi build (aarch64, CLI only)
        if: runner.os == 'Linux'
        env:
          CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER: aarch64-linux-gnu-gcc
          CC_aarch64_unknown_linux_gnu: aarch64-linux-gnu-gcc
        run: |
          sudo apt-get update -qq && sudo apt-get install -y -qq gcc-aarch64-linux-gnu
          rustup target add aarch64-unknown-linux-gnu
          cargo build --release -p bureau-cli --target aarch64-unknown-linux-gnu
```

- [ ] **Step 4: The firmware host tests must run the Rust TLS test.** In the `firmware-host-tests` job, replace `- run: firmware/tests/build.sh` with:

```yaml
      - run: firmware/tests/build.sh
        env:
          BUREAU_REQUIRE_CARGO: '1'
```

- [ ] **Step 5: Update the header comment's minute estimate** (top of the file): add "companion-rs/ -> the Rust companion jobs (Linux 3, Windows 5 x2)" to the list of halves.

- [ ] **Step 6: Check the YAML locally**

Run: `cd companion && uv run python -c "import yaml,sys; yaml.safe_load(open('../.github/workflows/ci.yml'))" && echo ok`
Expected: `ok` (if `yaml` is missing: `uv run --with pyyaml python -c ...`).

- [ ] **Step 7: Commit**

```bash
git add .github/workflows/ci.yml
git commit -m "ci: companion-rs half (Linux, Windows, Pi build); firmware host tests require cargo"
```

---

### Task 18b: Version info on bureau.exe (antivirus hygiene, as main's 9520e96 did for the Python exes)

**Files:**
- Create: `companion-rs/crates/bureau-cli/build.rs`
- Modify: `companion-rs/crates/bureau-cli/Cargo.toml`

- [ ] **Step 1: Add the build dependency** (in WSL): `cargo add -p bureau-cli --build winresource`. Cross-compiling to `x86_64-pc-windows-gnu` uses mingw's `x86_64-w64-mingw32-windres`, already installed; the MSVC build in CI uses `rc.exe`.

- [ ] **Step 2: Write `build.rs`** (same strings as `companion/release/bureau.spec`)

```rust
//! Windows version info on bureau.exe: a named, versioned exe looks less like malware to
//! antivirus heuristics than an anonymous one (see main's 9520e96 for the Python exes).

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let mut res = winresource::WindowsResource::new();
    res.set("CompanyName", "Bureau")
        .set("ProductName", "Bureau")
        .set("FileDescription", "Bureau companion (command line)")
        .set("InternalName", "bureau")
        .set("OriginalFilename", "bureau.exe")
        .set("LegalCopyright", "MIT License")
        .set("ProductVersion", version)
        .set("FileVersion", version);
    res.compile().expect("compile the Windows version resource");
}
```

- [ ] **Step 3: Check it** (WSL): `cargo build -p bureau-cli --target x86_64-pc-windows-gnu`, copy `bureau.exe` to `companion-rs\target\win\`, then on Windows:
`(Get-Item companion-rs\target\win\bureau.exe).VersionInfo | Format-List CompanyName,ProductName,FileDescription,FileVersion`
Expected: Bureau, Bureau, "Bureau companion (command line)", 0.3.0. Run `companion-rs\target\win\bureau.exe --version`: prints `bureau 0.3.0`, not blocked.

- [ ] **Step 4: Commit**

```bash
git add companion-rs
git commit -m "companion-rs: Windows version info on bureau.exe"
```

---

### Task 19: ADR 0005, AGENTS.md, and the final check

**Files:**
- Create: `docs/adr/0005-companion-in-rust.md`
- Modify: `AGENTS.md`

- [ ] **Step 1: Write the ADR**

```markdown
# 0005: The companion in Rust

Date: 2026-12-03. Supersedes 0004 (the Windows companion in C#, never merged).

## Context

The companion was Python (`companion/`), packaged with PyInstaller, which Trend Micro blocked;
a C# port for Windows only was started on a local branch. The owner wants one companion for
Windows, macOS, Linux and a headless Raspberry Pi 5, reading each computer through its own OS API.

## Decision

One Rust workspace, `companion-rs/`: `bureau-core` (protocol, config, keychain naming, TLS
pinning, board link, session, reconnect policy, feeds), `bureau-providers` (OS readings),
`bureau-cli` (the `bureau` binary), and from M1 a Tauri 2 tray app. It keeps the Python
companion's files and keychain entries, its `companion.lock` and its Claude spool format, so
either can run (never both). It speaks only `wss://` with the pinned certificate (ADR 0003): a
computer paired before TLS pairs again. The design and milestones are in
`docs/superpowers/specs/2026-12-03-rust-companion-design.md`.

## Consequences

- The Python companion gets bug fixes only until M4 deletes it; new features are built in Rust.
- The Python mock board stays the protocol's independent reference until it is ported (M4).
- The firmware's TLS identity test now handshakes through the Rust verifier.
- A fresh, unsigned Rust executable will likely need an antivirus exception, as the earlier builds did.
```

- [ ] **Step 2: AGENTS.md.** In the architecture block, add under the companion column:

```
PC companion, Rust (companion-rs/, replacing companion/ by milestone M4)
  crates/bureau-core/        protocol, config, keychain, TLS pin, link, session, reconnect, feeds
  crates/bureau-providers/   OS readings through each OS's own API (Windows in M0)
  crates/bureau-cli/         the `bureau` binary
```

In "Build and test", add:

```bash
# Rust companion
cd companion-rs && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
# On Windows: run cargo in WSL (Trend Micro blocks cargo's build scripts); see the plan's ground rules
cargo test -p bureau-cli -- --include-ignored   # + the end-to-end test against the Python mock board (needs uv)
```

and one sentence under it: "The Python companion takes bug fixes only; new companion features go in `companion-rs/` (ADR 0005)."

- [ ] **Step 3: Full check**

```bash
cd companion-rs && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace -- --include-ignored
cd ../companion && uv run pytest -q
```

Expected: everything passes.

- [ ] **Step 4: Commit**

```bash
git add docs/adr/0005-companion-in-rust.md AGENTS.md
git commit -m "docs: ADR 0005 (companion in Rust), AGENTS.md build and layout"
```

- [ ] **Step 5: Hand back.** Report: the probe and `run` results on the real board (Tasks 9, 14), the doctor output with secrets shown only as found/missing (Task 16), the test counts. Ask before pushing the branch or opening a pull request (CI minutes are counted).

---

## M0 done when (from the spec)

- `bureau run` connects over wss to the real board with the existing pairing (Task 14 step 4).
- It passes the mock-board test (Task 15) and every unit test.
- `bureau doctor` finds the Python app's keychain entries on this PC (Task 16).
- The firmware's own TLS identities pass the Rust handshake test (Tasks 6, 17).
