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
    Secret {
        name: "token",
        env: "BUREAU_TOKEN",
        keyring_user: "board-token",
        label: "board token",
    },
    Secret {
        name: "stm",
        env: "BUREAU_STM_KEY",
        keyring_user: "stm-api-key",
        label: "STM key",
    },
    Secret {
        name: "transit",
        env: "BUREAU_TRANSIT_KEY",
        keyring_user: "transit-app-api-key",
        label: "Transit key",
    },
    Secret {
        name: "github",
        env: "BUREAU_GITHUB_TOKEN",
        keyring_user: "github-token",
        label: "GitHub token",
    },
    Secret {
        name: "govee",
        env: "BUREAU_GOVEE_KEY",
        keyring_user: "govee-api-key",
        label: "Govee API key",
    },
];

/// The secrets taken from the environment at startup (see `take_env_secrets`).
static TAKEN: std::sync::OnceLock<Vec<(&'static str, String)>> = std::sync::OnceLock::new();

/// Moves every secret in `SECRETS` out of the process environment into memory, once, as the
/// first thing the process does. Programs the companion starts inherit its environment, and
/// `ShellExecuteExW` has no way to give it a different one, so the only way for a launched
/// program not to see `BUREAU_TOKEN` or an API key is for them not to be there. Read them
/// afterwards with `env_secret`. Later calls change nothing.
///
/// Call it before any other thread exists (changing the environment is not thread safe).
pub fn take_env_secrets() {
    TAKEN.get_or_init(|| {
        let mut taken = Vec::new();
        for s in SECRETS {
            if let Ok(v) = std::env::var(s.env) {
                taken.push((s.env, v));
            }
            // SAFETY: called at the start of `main`, before the runtime or any thread starts.
            unsafe { std::env::remove_var(s.env) };
        }
        taken
    });
}

/// The value of a secret's environment variable: from what `take_env_secrets` kept, or, when
/// that was never called (tests, tools), from the environment itself.
pub fn env_secret(name: &str) -> Option<String> {
    match TAKEN.get() {
        Some(taken) => taken
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.clone()),
        None => std::env::var(name).ok(),
    }
}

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
}

/// The keychain value of `board-token`, as config.stored_board_credential() reads it.
pub fn parse_board_credential(raw: &str) -> Result<BoardCredential, CredentialError> {
    if !raw.trim_start().starts_with(['{', '[']) {
        return Ok(BoardCredential {
            token: Token::new(raw),
            transport: Transport::Legacy,
            cert_sha256: String::new(),
        });
    }
    let obj: Value = serde_json::from_str(raw).map_err(|_| CredentialError::Malformed)?;
    let field = |k: &str| obj.get(k);
    let v_ok = matches!(field("v"), Some(Value::Number(n)) if n.is_u64() && n.as_u64() == Some(1));
    let (Some(Value::String(token)), Some(Value::String(transport)), Some(Value::String(digest))) =
        (field("token"), field("transport"), field("cert_sha256"))
    else {
        return Err(CredentialError::Malformed);
    };
    let hex64 = digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let transport = match transport.as_str() {
        "plaintext" if digest.is_empty() => Transport::Plaintext,
        "tls" if hex64 => Transport::Tls,
        _ => return Err(CredentialError::Malformed),
    };
    if !v_ok || token.is_empty() {
        return Err(CredentialError::Malformed);
    }
    Ok(BoardCredential {
        token: Token::new(token.clone()),
        transport,
        cert_sha256: digest.clone(),
    })
}

/// One of `SECRETS` by its name (`token`, `stm`, `transit`, `github`, `govee`).
pub fn by_name(name: &str) -> Option<&'static Secret> {
    SECRETS.iter().find(|s| s.name == name)
}

/// The value of a secret other than the board token: its environment variable if set and not
/// empty, else what the keychain holds, else "" (config.get_secret).
pub fn secret_value(env_value: Option<String>, stored: Option<String>) -> String {
    env_value
        .filter(|v| !v.is_empty())
        .or(stored)
        .unwrap_or_default()
}

/// A token is printable ASCII without spaces (what a header can carry, and what `resolve` accepts).
pub fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.bytes().all(|b| (33..127).contains(&b))
}

/// The keychain value of `board-token` as `config.write_board_credential` saves it: JSON v1,
/// compact separators, keys in this order.
pub fn board_credential_json(token: &Token, transport: &str, cert_sha256: &str) -> String {
    serde_json::json!({
        "v": 1,
        "token": token.expose(),
        "transport": transport,
        "cert_sha256": cert_sha256,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_found_by_name_and_env_beats_keychain() {
        assert_eq!(
            by_name("github").map(|s| (s.env, s.keyring_user)),
            Some(("BUREAU_GITHUB_TOKEN", "github-token"))
        );
        assert!(by_name("nope").is_none());
        assert_eq!(secret_value(Some("env".into()), Some("kc".into())), "env");
        assert_eq!(
            secret_value(Some(String::new()), Some("kc".into())),
            "kc",
            "an empty variable is not set"
        );
        assert_eq!(secret_value(None, Some("kc".into())), "kc");
        assert_eq!(secret_value(None, None), "");
    }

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
        assert_eq!(
            (c.transport, c.cert_sha256.as_str()),
            (Transport::Tls, digest.as_str())
        );
        let plain = parse_board_credential(
            r#"{"v":1,"token":"abc","transport":"plaintext","cert_sha256":""}"#,
        )
        .unwrap();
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
        assert_eq!(
            users,
            [
                "board-token",
                "stm-api-key",
                "transit-app-api-key",
                "github-token",
                "govee-api-key"
            ]
        );
    }
}
