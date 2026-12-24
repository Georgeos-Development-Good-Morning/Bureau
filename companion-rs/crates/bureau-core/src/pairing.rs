//! `bureau pair`, the parts that touch the board and the disk: the `pair` exchange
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

use crate::credentials::Credentials;
use crate::keyring::{CredentialStore, Keyring};
use crate::link::{self, LinkError, Who};
use crate::lock::InstanceLock;
use crate::protocol::Message;
use crate::secrets::{
    BoardCredential, SECRETS, Token, Transport, board_credential_json, parse_board_credential,
    valid_token,
};
use crate::tls::{self, CERT_FILE, load_cert, sha256_hex};

pub const PAIR_TIMEOUT: Duration = Duration::from_secs(10);
pub const LOCK_NAME: &str = "pairing.lock";

/// What the board's `error` codes mean to a person.
fn explain(code: &str) -> Option<String> {
    let pair = crate::command::run("pair");
    Some(match code {
        "bad_code" => {
            format!("that code is wrong. Check the code on the board's screen and run `{pair}` again.")
        }
        "pair_closed" => {
            format!("the board isn't showing a pairing code (or it expired). On the board open Settings > Computer > Pair a computer, then run `{pair}` again.")
        }
        "pair_locked" => {
            "too many wrong codes: the board stopped pairing for a minute. Wait, open Pair a computer again for a new code, and retry.".to_string()
        }
        "bad_version" => {
            "the board speaks another protocol version; update the board or the companion.".to_string()
        }
        "hello_required" => {
            format!("the board's firmware is too old to pair. Update it over USB (README, \"Flash the firmware\"), then run `{pair}` again.")
        }
        "pair_storage" => {
            format!("the board could not save the pairing (its flash refused). Restart the board and run `{pair}` again.")
        }
        "tls_required" => {
            format!("the board pairs only over its secure port; run `{pair}` again so it pairs over https.")
        }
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

pub fn pair_message(code: &str, who: &Who) -> Message {
    let data = serde_json::json!({
        "code": code,
        "companion": {"name": who.computer, "version": who.version, "os": who.os},
    });
    Message::new("pair", data.as_object().cloned().unwrap_or_default())
}

fn refused(code: &str, message: &str) -> PairError {
    PairError::Refused {
        code: code.into(),
        message: message.into(),
    }
}

fn map_link(e: LinkError) -> PairError {
    match e {
        LinkError::Certificate => PairError::Changed,
        other => PairError::Unreachable(other.to_string()),
    }
}

/// Sends `pair` over a connection that trusts `pin` alone and returns the token from `paired`.
/// The board shows `who.computer` for this computer.
pub async fn request_token(
    host: &str,
    port: u16,
    pin: &CertificateDer<'static>,
    code: &str,
    who: &Who,
    limit: Duration,
) -> Result<Token, PairError> {
    if !is_code(code) {
        return Err(refused("bad_code", "the code is six digits"));
    }
    let mut ws = link::connect_pinned(host, port, pin)
        .await
        .map_err(map_link)?;
    let frame = pair_message(code, who).encode();
    ws.send(Ws::text(frame))
        .await
        .map_err(|e| PairError::Unreachable(e.to_string()))?;
    let text = tokio::time::timeout(limit, async {
        loop {
            match ws.next().await {
                Some(Ok(Ws::Ping(_) | Ws::Pong(_))) => {}
                Some(Ok(Ws::Text(t))) => return Ok(t.to_string()),
                Some(Ok(Ws::Binary(_))) => {
                    return Err(PairError::BadReply("unexpected answer from the board"));
                }
                // The board hangs up without a word right after a wrong guess (rate limit).
                _ => {
                    return Err(refused(
                        "busy",
                        "the board hung up: wait a second and try again",
                    ));
                }
            }
        }
    })
    .await
    .map_err(|_| PairError::Unreachable("the board didn't answer".into()))??;
    let reply = Message::decode(&text)
        .map_err(|_| PairError::BadReply("unexpected answer from the board"))?;
    read_pair_reply(&reply)
}

/// The board's answer to `pair` (PROTOCOL.md `paired`, or `error`): the token it handed out, or
/// why it refused.
pub fn read_pair_reply(reply: &Message) -> Result<Token, PairError> {
    if reply.kind == "error" {
        let code = reply
            .data
            .get("code")
            .and_then(|c| c.as_str())
            .unwrap_or("");
        return Err(match explain(code) {
            Some(text) => refused(code, &text),
            None => refused("board_error", "the board refused the pairing request"),
        });
    }
    let token = reply
        .data
        .get("token")
        .and_then(|t| t.as_str())
        .unwrap_or("");
    let is_hex64 = token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if reply.kind != "paired" || !is_hex64 {
        return Err(PairError::BadReply("unexpected answer from the board"));
    }
    Ok(Token::new(token))
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error(
        "another process is saving board credentials; run `{pair}` again",
        pair = crate::command::run("pair")
    )]
    Busy,
    #[error(
        "paired, but the board credentials couldn't be prepared ({0}). Check the config folder and keychain, then run `{pair}` again.",
        pair = crate::command::run("pair")
    )]
    Prepare(String),
    #[error(
        "paired, but the token couldn't be saved to the OS keychain ({0}). Fix the keychain and run `{pair}` again.",
        pair = crate::command::run("pair")
    )]
    Keychain(String),
}

fn store_record<S: CredentialStore>(
    keyring: &Keyring<S>,
    token: &Token,
    transport: &str,
    digest: &str,
) -> std::io::Result<()> {
    keyring.set(
        SECRETS[0].keyring_user,
        &board_credential_json(token, transport, digest),
    )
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
    let Ok(
        old @ BoardCredential {
            transport: Transport::Legacy,
            ..
        },
    ) = parse_board_credential(&raw)
    else {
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

/// After a sign-in with `used`: a bare token (saved before the board had TLS) that is still the
/// saved one gets the record every new pairing has, bound to the certificate the board has just
/// proven and accepted it under. From then on it can't go out under another certificate. Nobody
/// is locked out: the pair that is bound is the pair that worked. True if it was bound now.
pub fn bind_legacy<S: CredentialStore>(
    dir: &Path,
    used: &Credentials,
    keyring: &Keyring<S>,
) -> Result<bool, SaveError> {
    let prepare = |e: &dyn std::fmt::Display| SaveError::Prepare(e.to_string());
    let is_bare = || -> std::io::Result<bool> {
        let raw = keyring.get(SECRETS[0].keyring_user)?.unwrap_or_default();
        Ok(parse_board_credential(&raw)
            .is_ok_and(|c| c.transport == Transport::Legacy && c.token == used.token))
    };
    if !is_bare().map_err(|e| prepare(&e))? {
        return Ok(false);
    }
    let _lock = match InstanceLock::acquire(&dir.join(LOCK_NAME)) {
        Ok(Some(lock)) => lock,
        Ok(None) => return Err(SaveError::Busy),
        Err(e) => return Err(prepare(&e)),
    };
    // Looked at again under the lock: a pairing may have replaced both.
    let pin = load_cert(dir).map_err(|e| prepare(&e))?;
    if pin.is_none_or(|(_, der)| der != used.pin) || !is_bare().map_err(|e| prepare(&e))? {
        return Ok(false);
    }
    store_record(keyring, &used.token, "tls", &sha256_hex(&used.pin))
        .map_err(|e| SaveError::Keychain(e.to_string()))?;
    Ok(true)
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
        return Err(SaveError::Prepare(
            "the token has invalid characters".into(),
        ));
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
            pair_message(
                "012345",
                &Who {
                    computer: "laptop".into(),
                    version: "0.1.0".into(),
                    os: "macos".into(),
                }
            )
            .encode(),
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
                let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else {
                    return;
                };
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

    async fn pair(
        server: &crate::testing::TlsServer,
        pin: &str,
        code: &str,
    ) -> Result<Token, PairError> {
        request_token(
            "127.0.0.1",
            server.port,
            &fixture_cert(pin),
            code,
            &Who {
                computer: "laptop".into(),
                version: "0.3.0".into(),
                os: "windows".into(),
            },
            LIMIT,
        )
        .await
    }

    #[tokio::test]
    async fn the_code_goes_out_and_the_token_comes_back() {
        let reply = format!(
            r#"{{"v":1,"type":"paired","data":{{"token":"{GOOD}","board":{{"name":"bureau"}}}}}}"#
        );
        let reply: &'static str = Box::leak(reply.into_boxed_str());
        let (server, frames) = fake_board("test", Some(reply)).await;
        let token = pair(&server, "test", "482913").await.unwrap();
        assert_eq!(token.expose(), GOOD);
        assert_eq!(format!("{token:?}"), "Token(<redacted>)");
        let sent = frames.lock().unwrap().clone();
        assert_eq!(
            sent,
            [
                r#"{"v":1,"type":"pair","data":{"code":"482913","companion":{"name":"laptop","version":"0.3.0","os":"windows"}}}"#
            ]
        );
    }

    #[tokio::test]
    async fn the_boards_refusals_are_explained() {
        for code in [
            "bad_code",
            "pair_closed",
            "pair_locked",
            "bad_version",
            "hello_required",
            "pair_storage",
            "tls_required",
        ] {
            let reply: &'static str = Box::leak(
                format!(r#"{{"v":1,"type":"error","data":{{"code":"{code}"}}}}"#).into_boxed_str(),
            );
            let (server, _) = fake_board("test", Some(reply)).await;
            let e = pair(&server, "test", "482913").await.unwrap_err();
            let PairError::Refused { code: got, message } = &e else {
                panic!("{e:?}")
            };
            assert_eq!(got, code);
            assert!(message.len() > 20, "{message}");
        }
        let (server, _) = fake_board(
            "test",
            Some(r#"{"v":1,"type":"error","data":{"code":"from_the_future"}}"#),
        )
        .await;
        let e = pair(&server, "test", "482913").await.unwrap_err();
        assert!(
            matches!(&e, PairError::Refused { code, .. } if code == "board_error"),
            "{e:?}"
        );
    }

    #[tokio::test]
    async fn a_board_that_hangs_up_after_a_wrong_guess_says_wait() {
        let (server, _) = fake_board("test", None).await;
        let e = pair(&server, "test", "000000").await.unwrap_err();
        assert!(
            matches!(&e, PairError::Refused { code, .. } if code == "busy"),
            "{e:?}"
        );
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
        let (server, frames) = fake_board(
            "other",
            Some(r#"{"v":1,"type":"error","data":{"code":"bad_code"}}"#),
        )
        .await;
        let e = pair(&server, "test", "482913").await.unwrap_err();
        assert!(matches!(e, PairError::Changed), "{e:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            frames.lock().unwrap().is_empty(),
            "the code must not be sent to a board that wasn't checked"
        );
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
            self.cert_was_saved
                .lock()
                .unwrap()
                .push(self.cert_path.exists());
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
            format!(
                r#"{{"v":1,"token":"{GOOD}","transport":"tls","cert_sha256":"{}"}}"#,
                sha256_hex(&pin)
            )
        );
        let saved = load_cert(dir.path()).unwrap().unwrap().1;
        assert_eq!(saved, pin);
        // The next `bureau run` accepts exactly this pair.
        let creds = resolve(Some(&raw), Some(saved), None).unwrap();
        assert_eq!(creds.token.expose(), GOOD);
        assert_eq!(
            *probe.cert_was_saved.lock().unwrap(),
            [true],
            "the pin must exist before the token is written"
        );
    }

    #[test]
    fn pairing_again_replaces_both() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        save_pairing(
            dir.path(),
            &Token::new(GOOD),
            &fixture_cert("test"),
            &ring(&probe),
        )
        .unwrap();
        let second = "f".repeat(64);
        save_pairing(
            dir.path(),
            &Token::new(second.clone()),
            &fixture_cert("other"),
            &ring(&probe),
        )
        .unwrap();
        let raw = stored(&probe).unwrap();
        assert!(
            raw.contains(&second) && raw.contains(&sha256_hex(&fixture_cert("other"))),
            "{raw}"
        );
        assert_eq!(
            load_cert(dir.path()).unwrap().unwrap().1,
            fixture_cert("other")
        );
    }

    #[test]
    fn a_keychain_that_refuses_puts_the_previous_certificate_back() {
        let dir = tempfile::tempdir().unwrap();
        let ok = Arc::new(Probe::new(dir.path(), usize::MAX));
        save_pairing(
            dir.path(),
            &Token::new(GOOD),
            &fixture_cert("test"),
            &ring(&ok),
        )
        .unwrap();
        let locked = Arc::new(Probe::new(dir.path(), 0));
        let e = save_pairing(
            dir.path(),
            &Token::new("f".repeat(64)),
            &fixture_cert("other"),
            &ring(&locked),
        )
        .unwrap_err();
        assert!(matches!(e, SaveError::Keychain(_)), "{e:?}");
        assert_eq!(
            load_cert(dir.path()).unwrap().unwrap().1,
            fixture_cert("test")
        );
        assert!(!e.to_string().contains(&"f".repeat(64)));
    }

    #[test]
    fn a_first_pairing_that_fails_leaves_no_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let locked = Arc::new(Probe::new(dir.path(), 0));
        let e = save_pairing(
            dir.path(),
            &Token::new(GOOD),
            &fixture_cert("test"),
            &ring(&locked),
        )
        .unwrap_err();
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
        probe
            .inner
            .write("bureau", "board-token", "old-bare-token")
            .unwrap();
        let e = save_pairing(
            dir.path(),
            &Token::new(GOOD),
            &fixture_cert("other"),
            &ring(&probe),
        )
        .unwrap_err();
        assert!(matches!(e, SaveError::Keychain(_)), "{e:?}");
        let raw = stored(&probe).unwrap();
        assert_eq!(
            raw,
            format!(
                r#"{{"v":1,"token":"old-bare-token","transport":"tls","cert_sha256":"{}"}}"#,
                sha256_hex(&old)
            ),
            "the old token is now bound to the old pin"
        );
        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, old);
    }

    #[test]
    fn a_bare_token_is_bound_to_the_certificate_it_signed_in_under() {
        let dir = tempfile::tempdir().unwrap();
        let (mine, other) = (fixture_cert("test"), fixture_cert("other"));
        tls::save_cert(dir.path(), &mine).unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        let save = |v: &str| probe.inner.write("bureau", "board-token", v).unwrap();
        let used = |token: &str, pin: &CertificateDer<'static>| Credentials {
            token: Token::new(token),
            pin: pin.clone(),
        };
        save("old-bare-token");
        // Another token (a variable's) or another certificate signed in: nothing is known of
        // the saved pair, so it stays as it is.
        for u in [used("env-token", &mine), used("old-bare-token", &other)] {
            assert!(!bind_legacy(dir.path(), &u, &ring(&probe)).unwrap());
            assert_eq!(stored(&probe).as_deref(), Some("old-bare-token"));
        }
        let worked = used("old-bare-token", &mine);
        assert!(bind_legacy(dir.path(), &worked, &ring(&probe)).unwrap());
        let raw = stored(&probe).unwrap();
        let again = resolve(Some(&raw), Some(mine.clone()), None).unwrap();
        assert_eq!(again.token.expose(), "old-bare-token", "it still signs in");
        assert!(resolve(Some(&raw), Some(other), None).is_err(), "now bound");
        // Once is enough.
        assert!(!bind_legacy(dir.path(), &worked, &ring(&probe)).unwrap());
    }

    #[test]
    fn an_unreadable_saved_certificate_is_set_aside_then_removed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CERT_FILE), "garbage").unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        save_pairing(
            dir.path(),
            &Token::new(GOOD),
            &fixture_cert("test"),
            &ring(&probe),
        )
        .unwrap();
        assert_eq!(
            load_cert(dir.path()).unwrap().unwrap().1,
            fixture_cert("test")
        );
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
        let e = save_pairing(
            dir.path(),
            &Token::new(GOOD),
            &fixture_cert("test"),
            &ring(&locked),
        )
        .unwrap_err();
        assert!(matches!(e, SaveError::Keychain(_)), "{e:?}");
        assert_eq!(
            std::fs::read(dir.path().join(CERT_FILE)).unwrap(),
            b"garbage"
        );
    }

    #[test]
    fn two_pairings_at_once_do_not_interleave() {
        let dir = tempfile::tempdir().unwrap();
        let _held = InstanceLock::acquire(&dir.path().join(LOCK_NAME))
            .unwrap()
            .unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        let e = save_pairing(
            dir.path(),
            &Token::new(GOOD),
            &fixture_cert("test"),
            &ring(&probe),
        )
        .unwrap_err();
        assert!(matches!(e, SaveError::Busy), "{e:?}");
        assert!(!dir.path().join(CERT_FILE).exists());
        assert_eq!(probe.writes.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_token_with_odd_characters_is_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let probe = Arc::new(Probe::new(dir.path(), usize::MAX));
        let e = save_pairing(
            dir.path(),
            &Token::new("has space"),
            &fixture_cert("test"),
            &ring(&probe),
        )
        .unwrap_err();
        assert!(matches!(e, SaveError::Prepare(_)), "{e:?}");
        assert!(!dir.path().join(CERT_FILE).exists());
    }
}
