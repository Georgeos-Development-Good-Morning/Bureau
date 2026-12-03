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
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};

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
    if !pem.is_ascii()
        || pem.matches("-----BEGIN ").count() != 1
        || !pem.contains("-----BEGIN CERTIFICATE-----")
    {
        return Err(CertError::Malformed);
    }
    CertificateDer::from_pem_slice(pem.replace("\r\n", "\n").as_bytes())
        .map_err(|_| CertError::Malformed)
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
    ring::digest::digest(&ring::digest::SHA256, der)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// "AB12 CD34 EF56 7890", as the board shows it under the pairing code.
pub fn fingerprint(der: &[u8]) -> String {
    let hex = sha256_hex(der)[..2 * FP_BYTES].to_uppercase();
    hex.as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join(" ")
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
            return Err(rustls::Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        // Intermediates are ignored on purpose: the pin is the whole chain.
        self.inner
            .verify_server_cert(end_entity, &[], server_name, ocsp, now)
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
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../../../protocol/fixtures/tls/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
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
        assert!(fp.split(' ').all(|g| {
            g.len() == 4
                && g.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
        }));
    }

    #[test]
    fn pem_with_one_certificate_is_read() {
        let der = fixture("tls_test.crt.der");
        assert_eq!(
            parse_cert_pem(&to_pem(&der)).unwrap().as_ref(),
            der.as_slice()
        );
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
        assert!(
            v.verify_server_cert(&pin, &[], &server_name(), &[], now)
                .is_ok()
        );
        assert!(
            v.verify_server_cert(&other, &[], &server_name(), &[], now)
                .is_err()
        );
        let wrong_name = rustls::pki_types::ServerName::try_from("evil.example").unwrap();
        assert!(
            v.verify_server_cert(&pin, &[], &wrong_name, &[], now)
                .is_err()
        );
        let year_2200 = UnixTime::since_unix_epoch(std::time::Duration::from_secs(7_258_118_400));
        assert!(
            v.verify_server_cert(&pin, &[], &server_name(), &[], year_2200)
                .is_err(),
            "expired must fail"
        );
    }
}
