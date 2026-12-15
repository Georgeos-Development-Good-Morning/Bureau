//! The values kept in the OS keychain, named exactly as the Python companion names them.

use serde_json::Value;

use crate::keyring::{CredentialStore, Keyring};

pub const KEYRING_SERVICE: &str = "bureau";

pub struct Secret {
    pub name: &'static str,
    pub env: &'static str,
    pub keyring_user: &'static str,
    pub label: &'static str,
}

/// The board's token (and pinned certificate's digest): read through `credentials`, written only
/// by pairing.
pub const TOKEN: Secret = Secret {
    name: "token",
    env: "BUREAU_TOKEN",
    keyring_user: "board-token",
    label: "board token",
};
pub const STM: Secret = Secret {
    name: "stm",
    env: "BUREAU_STM_KEY",
    keyring_user: "stm-api-key",
    label: "STM key",
};
pub const TRANSIT: Secret = Secret {
    name: "transit",
    env: "BUREAU_TRANSIT_KEY",
    keyring_user: "transit-app-api-key",
    label: "Transit key",
};
/// The GitHub token: the GitHub tab's, and the one the release checks send (the repository is
/// private), whether or not config.toml has `[github]`.
pub const GITHUB: Secret = Secret {
    name: "github",
    env: "BUREAU_GITHUB_TOKEN",
    keyring_user: "github-token",
    label: "GitHub token",
};
pub const GOVEE: Secret = Secret {
    name: "govee",
    env: "BUREAU_GOVEE_KEY",
    keyring_user: "govee-api-key",
    label: "Govee API key",
};

/// Every secret, in the order `bureau doctor` and the settings window list them.
pub const SECRETS: &[Secret] = &[TOKEN, STM, TRANSIT, GITHUB, GOVEE];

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

/// Where a secret's value comes from (`bureau doctor` says it; never the value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Its environment variable, which beats the keychain.
    Env(&'static str),
    /// The OS keychain, under this target name.
    Keychain(String),
    Missing,
}

/// Looks an environment variable up by name.
pub type EnvLookup = dyn Fn(&str) -> Option<String> + Send + Sync;

/// The one place that knows where a secret is: its environment variable, else the OS keychain.
/// A value is trimmed, and one that is empty or only spaces counts as not set (in the variable
/// and in the keychain). The keychain sits behind `CredentialStore` (`MemoryStore` in tests) and
/// the environment is a function given at construction, so tests touch neither the real
/// keychain nor the process environment. `system()` is the real one.
pub struct Secrets<S> {
    keyring: Option<Keyring<S>>,
    env: Box<EnvLookup>,
    /// `Keyring::set` reads, moves the previous holder aside, then writes: two saves at once
    /// could lose one.
    saving: std::sync::Mutex<()>,
}

impl<S: CredentialStore> Secrets<S> {
    /// `keyring` None: this OS has no keychain support yet, only the variables work.
    pub fn new(
        keyring: Option<Keyring<S>>,
        env: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            keyring,
            env: Box::new(env),
            saving: std::sync::Mutex::new(()),
        }
    }

    pub fn has_keychain(&self) -> bool {
        self.keyring.is_some()
    }

    /// The keychain itself, for what is not a secret lookup (pairing's record, tests).
    pub fn keyring(&self) -> Option<&Keyring<S>> {
        self.keyring.as_ref()
    }

    /// The value and where it came from; `Missing` with an empty token when neither has it. The
    /// keychain is read only when the variable is not set; `Err` only when that read fails.
    pub fn find(&self, secret: &Secret) -> std::io::Result<(Token, Source)> {
        let filled = |v: String| {
            let t = v.trim();
            (!t.is_empty()).then(|| t.to_string())
        };
        if let Some(v) = (self.env)(secret.env).and_then(filled) {
            return Ok((Token::new(v), Source::Env(secret.env)));
        }
        let Some(keyring) = &self.keyring else {
            return Ok((Token::new(""), Source::Missing));
        };
        Ok(match keyring.find(secret.keyring_user)? {
            Some((value, target)) => match filled(value) {
                Some(v) => (Token::new(v), Source::Keychain(target)),
                None => (Token::new(""), Source::Missing),
            },
            None => (Token::new(""), Source::Missing),
        })
    }

    /// The value, or an empty token when it is not set or the keychain can't be read.
    pub fn value(&self, secret: &Secret) -> Token {
        self.find(secret)
            .map_or_else(|_| Token::new(""), |(token, _)| token)
    }

    /// `value` by the secret's name (`stm`, `transit`, `github`, `govee`); empty for an unknown
    /// name.
    pub fn value_of(&self, name: &str) -> Token {
        by_name(name).map_or_else(|| Token::new(""), |s| self.value(s))
    }

    /// Whether it is set (in the variable or the keychain). A keychain that can't be read: no.
    pub fn saved(&self, secret: &Secret) -> bool {
        !self.value(secret).is_empty()
    }

    /// Where it comes from, for `bureau doctor`.
    pub fn source(&self, secret: &Secret) -> std::io::Result<Source> {
        self.find(secret).map(|(_, source)| source)
    }

    /// Stores `value` in the keychain under the name the Python companion uses. The caller
    /// checks the value first (`settings::validate_secret`). A set variable still wins.
    pub fn save(&self, secret: &Secret, value: &str) -> std::io::Result<()> {
        let Some(keyring) = &self.keyring else {
            return Err(std::io::Error::other("this OS has no keychain support yet"));
        };
        let _one = self.saving.lock().unwrap_or_else(|e| e.into_inner());
        keyring.set(secret.keyring_user, value)
    }
}

/// The store `system()` uses: Windows' Credential Manager; elsewhere none yet (M2/M3).
#[cfg(windows)]
pub type SystemStore = crate::keyring_windows::WinCredStore;
#[cfg(not(windows))]
pub type SystemStore = crate::keyring::MemoryStore;

/// The real secrets: the variables `take_env_secrets` kept and this OS's keychain (with the
/// service `keyring_service` names).
pub fn system() -> Secrets<SystemStore> {
    Secrets::new(crate::system_keyring(), env_secret)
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

    use crate::keyring::MemoryStore;
    use std::collections::HashMap;

    fn with(env: &[(&'static str, &'static str)], kc: &[(&str, &str)]) -> Secrets<MemoryStore> {
        let k = Keyring::new(MemoryStore::default(), KEYRING_SERVICE);
        for (user, value) in kc {
            k.set(user, value).unwrap();
        }
        let env: HashMap<&str, &str> = env.iter().copied().collect();
        Secrets::new(Some(k), move |name| env.get(name).map(|v| v.to_string()))
    }

    #[test]
    fn secrets_are_found_by_name() {
        assert_eq!(
            by_name("github").map(|s| (s.env, s.keyring_user)),
            Some(("BUREAU_GITHUB_TOKEN", "github-token"))
        );
        assert!(by_name("nope").is_none());
    }

    #[test]
    fn the_variable_beats_the_keychain_and_both_are_trimmed() {
        let s = with(
            &[("BUREAU_GITHUB_TOKEN", "  env-1 ")],
            &[("github-token", "kc-1")],
        );
        let (token, source) = s.find(&GITHUB).unwrap();
        assert_eq!(
            (token.expose(), source),
            ("env-1", Source::Env("BUREAU_GITHUB_TOKEN"))
        );
        let s = with(&[], &[("github-token", " kc-1\n")]);
        let (token, source) = s.find(&GITHUB).unwrap();
        assert_eq!(token.expose(), "kc-1");
        assert!(matches!(source, Source::Keychain(t) if t == "bureau"));
        assert_eq!(s.value_of("github").expose(), "kc-1");
        assert!(s.saved(&GITHUB) && !s.saved(&STM));
    }

    #[test]
    fn a_variable_or_keychain_value_of_only_spaces_is_not_set() {
        for env in ["", "   ", "\t\n"] {
            let s = with(&[("BUREAU_STM_KEY", env)], &[("stm-api-key", "kc")]);
            assert_eq!(s.value(&STM).expose(), "kc", "{env:?} falls through");
            let s = with(&[("BUREAU_STM_KEY", env)], &[]);
            assert_eq!(s.source(&STM).unwrap(), Source::Missing, "{env:?}");
            assert!(!s.saved(&STM));
        }
        let s = with(&[], &[("stm-api-key", "  ")]);
        assert_eq!(s.source(&STM).unwrap(), Source::Missing);
    }

    #[test]
    fn without_a_keychain_only_the_variables_count_and_nothing_can_be_saved() {
        let env = |n: &str| (n == "BUREAU_GOVEE_KEY").then(|| "gv".to_string());
        let s: Secrets<MemoryStore> = Secrets::new(None, env);
        assert!(!s.has_keychain());
        assert_eq!(s.value(&GOVEE).expose(), "gv");
        assert_eq!(s.source(&GITHUB).unwrap(), Source::Missing);
        assert!(s.save(&GITHUB, "x").is_err());
    }

    #[test]
    fn a_save_goes_to_the_keychain_and_a_set_variable_still_wins() {
        let s = with(&[("BUREAU_TRANSIT_KEY", "env")], &[]);
        s.save(&TRANSIT, "kc-2").unwrap();
        assert_eq!(
            s.keyring()
                .unwrap()
                .get("transit-app-api-key")
                .unwrap()
                .as_deref(),
            Some("kc-2")
        );
        assert_eq!(s.value(&TRANSIT).expose(), "env");
        assert_eq!(s.value_of("nope").expose(), "");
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
