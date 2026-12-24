//! What the companion connects with: the token from the keychain (or $BUREAU_TOKEN) and the
//! certificate pinned at pairing, checked against each other. Read again before every connection,
//! so `bureau pair` takes effect without a restart.

use std::path::Path;

use rustls::pki_types::CertificateDer;

use crate::keyring::CredentialStore;
use crate::secrets::{
    CredentialError, Secrets, Source, TOKEN, Token, Transport, parse_board_credential,
};
use crate::tls::{CertError, load_cert, sha256_hex};

#[derive(Debug, Clone)]
pub struct Credentials {
    pub token: Token,
    pub pin: CertificateDer<'static>,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error(
        "no board token: pair this computer with `{}`",
        crate::command::run("pair")
    )]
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

fn missing_cert() -> String {
    format!(
        "the saved board certificate is missing or does not match the board credential; run `{}` again",
        crate::command::run("pair")
    )
}

fn pair_again() -> String {
    format!(
        "this computer was paired without encryption; pair again with `{}`",
        crate::command::run("pair")
    )
}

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
                    return Err(LoadError::Credential(pair_again()));
                }
                (Transport::Tls, None) => {
                    return Err(LoadError::Credential(missing_cert()));
                }
                (Transport::Tls, Some(p)) if sha256_hex(p) != cred.cert_sha256 => {
                    return Err(LoadError::Credential(format!(
                        "the saved board certificate does not match the board credential; run `{}` again",
                        crate::command::run("pair")
                    )));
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
    let pin = pin.ok_or_else(|| LoadError::Credential(pair_again()))?; // an env token with no pairing at all
    Ok(Credentials { token, pin })
}

/// The credentials saved on this computer (config folder + OS keychain).
pub fn load(dir: &Path) -> Result<Credentials, LoadError> {
    load_with(dir, &crate::secrets::system())
}

/// `load` with the given secrets: `$BUREAU_TOKEN`, else the keychain's `board-token` record,
/// as the secrets module finds them (the keychain is not read when the variable is set).
pub fn load_with<S: CredentialStore>(
    dir: &Path,
    secrets: &Secrets<S>,
) -> Result<Credentials, LoadError> {
    let pin = load_cert(dir)?.map(|(_, der)| der);
    let (value, source) = secrets
        .find(&TOKEN)
        .map_err(|e| LoadError::Keychain(e.to_string()))?;
    match source {
        Source::Env(_) => resolve(None, pin, Some(value.expose().to_string())),
        Source::Keychain(_) => resolve(Some(value.expose()), pin, None),
        Source::Missing => resolve(None, pin, None),
    }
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

    #[test]
    fn load_takes_the_token_from_the_secrets_module() {
        use crate::keyring::{Keyring, MemoryStore};
        let dir = tempfile::tempdir().unwrap();
        crate::tls::save_cert(dir.path(), &cert()).unwrap();
        let ring = || Keyring::new(MemoryStore::default(), crate::secrets::KEYRING_SERVICE);
        // the keychain's record, with the certificate it names
        let k = ring();
        k.set("board-token", &tls_record(&sha256_hex(&cert())))
            .unwrap();
        let creds = load_with(dir.path(), &Secrets::new(Some(k), |_| None)).unwrap();
        assert_eq!(creds.token.expose(), "good-token");
        // a variable (trimmed) beats it; one of only spaces is not set
        let env = |v: &'static str| move |n: &str| (n == "BUREAU_TOKEN").then(|| v.to_string());
        let creds = load_with(dir.path(), &Secrets::new(Some(ring()), env(" env-token "))).unwrap();
        assert_eq!(creds.token.expose(), "env-token");
        assert!(matches!(
            load_with(dir.path(), &Secrets::new(Some(ring()), env("  "))),
            Err(LoadError::NoToken)
        ));
    }
}
