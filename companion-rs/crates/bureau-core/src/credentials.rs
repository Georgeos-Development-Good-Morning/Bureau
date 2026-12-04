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

const MISSING_CERT: &str = "the saved board certificate is missing or does not match the board credential; run `bureau pair` again";

const PAIR_AGAIN: &str =
    "this computer was paired without encryption; pair again with `bureau pair`";

/// Pure rules: `stored` is the keychain's `board-token` value, `pin` the saved certificate.
pub fn resolve(
    stored: Option<&str>,
    pin: Option<CertificateDer<'static>>,
    env_token: Option<String>,
) -> Result<Credentials, LoadError> {
    let token = match env_token.filter(|t| !t.is_empty()) {
        Some(t) => Token::new(t),
        None => {
            let Some(raw) = stored.filter(|r| !r.is_empty()) else {
                return Err(LoadError::NoToken);
            };
            let cred = parse_board_credential(raw)?;
            match (cred.transport, &pin) {
                (Transport::Plaintext, _) => {
                    return Err(LoadError::Credential(PAIR_AGAIN.into()));
                }
                (Transport::Tls, None) => {
                    return Err(LoadError::Credential(MISSING_CERT.into()));
                }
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
        return Err(LoadError::Credential(
            "the board token contains invalid characters".into(),
        ));
    }
    let pin = pin.ok_or_else(|| LoadError::Credential(PAIR_AGAIN.into()))?; // an env token with no pairing at all
    Ok(Credentials { token, pin })
}

/// The credentials saved on this computer (config folder + OS keychain).
pub fn load(dir: &Path) -> Result<Credentials, LoadError> {
    let pin = load_cert(dir)?.map(|(_, der)| der);
    // From memory: `take_env_secrets` removed it from the environment at startup.
    let env_token = crate::secrets::env_secret(SECRETS[0].env);
    let stored = if env_token.as_deref().is_some_and(|t| !t.is_empty()) {
        None
    } else {
        match crate::system_keyring() {
            Some(k) => k
                .get(SECRETS[0].keyring_user)
                .map_err(|e| LoadError::Keychain(e.to_string()))?,
            None => None,
        }
    };
    resolve(stored.as_deref(), pin, env_token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::CertificateDer;

    fn cert() -> CertificateDer<'static> {
        CertificateDer::from(
            std::fs::read(
                crate::manifest_dir!().join("../../../protocol/fixtures/tls/tls_test.crt.der"),
            )
            .unwrap(),
        )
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
        let e = resolve(Some("good-token"), None, None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("pair again"), "{e}");
        let plain = r#"{"v":1,"token":"good-token","transport":"plaintext","cert_sha256":""}"#;
        assert!(resolve(Some(plain), Some(cert()), None).is_err());
    }

    #[test]
    fn a_tls_record_without_its_certificate_says_so() {
        let e = resolve(Some(&tls_record(&sha256_hex(&cert()))), None, None)
            .unwrap_err()
            .to_string();
        assert!(e.contains("missing or does not match"), "{e}");
        assert!(e.contains("bureau pair"), "{e}");
        assert!(!e.contains("without encryption"), "{e}");
    }

    #[test]
    fn environment_token_wins_and_skips_the_keychain() {
        let creds = resolve(None, Some(cert()), Some("env-token".into())).unwrap();
        assert_eq!(creds.token.expose(), "env-token");
    }

    #[test]
    fn missing_or_odd_tokens_are_refused() {
        assert!(matches!(
            resolve(None, Some(cert()), None),
            Err(LoadError::NoToken)
        ));
        assert!(resolve(None, Some(cert()), Some("has space".into())).is_err());
    }
}
