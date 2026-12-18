//! How the companion trusts the board (ADR 0003, PROTOCOL.md "TLS"): the certificate saved at
//! pairing is the only trust anchor, the name checked is the fixed `bureau-board.invalid`, and
//! the presented certificate must be exactly the saved one. No other TLS context exists.

use std::path::Path;
use std::sync::Arc;

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};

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

/// The one TLS provider the companion uses, everywhere: ring's. Every TLS context (the board
/// pin here, reqwest's for GitHub and the internet) is made from this.
///
/// rustls 0.23.48 deprecates `ring::default_provider` only because ring has no post-quantum
/// key exchange, and offers no other way to build a ring provider (its parts are private). The
/// board's TLS (mbedTLS) has no post-quantum groups either, and aws-lc is not wanted (a C/CMake
/// build for the Windows cross-compile), so ring stays, allowed here and nowhere else.
#[allow(deprecated)]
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

/// The saved certificate in `dir`, None if there is none. The file is read through a size-limited
/// handle (no check-then-read gap), must be a regular file (not a symlink), and must make a
/// usable pin.
pub fn load_cert(dir: &Path) -> Result<Option<(String, CertificateDer<'static>)>, CertError> {
    use std::io::Read;
    let path = dir.join(CERT_FILE);
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(CertError::Unreadable),
        Ok(m) if !m.is_file() => return Err(CertError::Unreadable),
        Ok(_) => {}
    }
    let file = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(CertError::Unreadable),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CERT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| CertError::Unreadable)?;
    if bytes.len() > MAX_CERT_BYTES {
        return Err(CertError::TooLarge);
    }
    let pem = String::from_utf8(bytes).map_err(|_| CertError::Malformed)?;
    let der = parse_cert_pem(&pem)?;
    PinnedVerifier::new(der.clone()).map_err(|_| CertError::Malformed)?;
    Ok(Some((pem, der)))
}

/// Lower-case hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(der: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, der).as_ref())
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

/// The rustls error in this error's chain (also behind an `io::Error`), if there is one.
pub fn find_rustls_error<'a>(
    e: &'a (dyn std::error::Error + 'static),
) -> Option<&'a rustls::Error> {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        if let Some(r) = err.downcast_ref::<rustls::Error>() {
            return Some(r);
        }
        if let Some(io) = err.downcast_ref::<std::io::Error>()
            && let Some(inner) = io.get_ref()
            && let Some(r) = find_rustls_error(inner)
        {
            return Some(r);
        }
        cur = err.source();
    }
    None
}

/// True only when the board presented a certificate that isn't the saved one or isn't valid for
/// it (so the answer is "pair again"): pin mismatch, wrong name, expired, not yet valid, unknown
/// issuer. A bad signature or any other handshake failure means the board failed to prove its
/// identity, which is not the same thing.
pub fn is_certificate_error(e: &(dyn std::error::Error + 'static)) -> bool {
    matches!(
        find_rustls_error(e),
        Some(rustls::Error::InvalidCertificate(
            CertificateError::ApplicationVerificationFailure
                | CertificateError::NotValidForName
                | CertificateError::NotValidForNameContext { .. }
                | CertificateError::Expired
                | CertificateError::ExpiredContext { .. }
                | CertificateError::NotValidYet
                | CertificateError::NotValidYetContext { .. }
                | CertificateError::UnknownIssuer
        ))
    )
}

pub fn base64_encode(data: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
}

/// The certificate as a PEM text: LF line ends, 64 columns, as Python's `ssl.DER_cert_to_PEM_cert`.
pub fn der_to_pem(der: &[u8]) -> String {
    let b64 = base64_encode(der);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}

/// What `save_cert` would refuse, checked without writing: the PEM it would save must be one
/// certificate of at most MAX_CERT_BYTES and make a usable pin. Returns that PEM. Pairing calls
/// this on the peeked certificate before asking for the code.
pub fn check_savable(der: &CertificateDer<'_>) -> Result<String, CertError> {
    let pem = der_to_pem(der.as_ref());
    let parsed = parse_cert_pem(&pem)?;
    PinnedVerifier::new(parsed).map_err(|_| CertError::Malformed)?;
    Ok(pem)
}

/// Saves the board's certificate next to config.toml (a public value, not a secret), replacing
/// any earlier one. Refuses what `load_cert` would refuse, so a bad value never reaches the disk.
pub fn save_cert(dir: &Path, der: &CertificateDer<'_>) -> Result<(), CertError> {
    let pem = check_savable(der)?;
    crate::atomic::write(&dir.join(CERT_FILE), pem.as_bytes()).map_err(|_| CertError::Unreadable)
}

/// Removes the saved certificate. True if there was one.
pub fn forget_cert(dir: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(dir.join(CERT_FILE)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(crate::manifest_dir!().join(format!("../../../protocol/fixtures/tls/{name}")))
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
    fn check_savable_accepts_the_fixture_and_refuses_junk_and_oversize() {
        let der = fixture("tls_test.crt.der");
        let pem = check_savable(&CertificateDer::from(der.clone())).unwrap();
        assert_eq!(pem, der_to_pem(&der));
        assert!(matches!(
            check_savable(&CertificateDer::from(vec![1u8, 2, 3])),
            Err(CertError::Malformed)
        ));
        assert!(matches!(
            check_savable(&CertificateDer::from(vec![0x30u8; MAX_CERT_BYTES])),
            Err(CertError::TooLarge)
        ));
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

    fn temp_with(contents: &[u8]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CERT_FILE), contents).unwrap();
        dir
    }

    #[test]
    fn load_cert_none_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_cert(dir.path()).unwrap().is_none());
    }

    #[test]
    fn load_cert_reads_lf_and_crlf() {
        let pem = to_pem(&fixture("tls_test.crt.der"));
        let lf = temp_with(pem.as_bytes());
        assert!(load_cert(lf.path()).unwrap().is_some());
        let crlf = temp_with(pem.replace('\n', "\r\n").as_bytes());
        let (_, der) = load_cert(crlf.path()).unwrap().unwrap();
        assert_eq!(der.as_ref(), fixture("tls_test.crt.der").as_slice());
    }

    #[test]
    fn load_cert_refuses_oversized_and_junk() {
        let big = temp_with(&vec![b'A'; MAX_CERT_BYTES + 1]);
        assert!(matches!(load_cert(big.path()), Err(CertError::TooLarge)));
        let junk = temp_with(b"not a certificate");
        assert!(matches!(load_cert(junk.path()), Err(CertError::Malformed)));
        let binary = temp_with(&[0xff, 0xfe, 0x00]);
        assert!(matches!(
            load_cert(binary.path()),
            Err(CertError::Malformed)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn load_cert_refuses_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real.pem");
        std::fs::write(&real, to_pem(&fixture("tls_test.crt.der"))).unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join(CERT_FILE)).unwrap();
        assert!(matches!(load_cert(dir.path()), Err(CertError::Unreadable)));
    }

    #[test]
    fn a_certificate_not_yet_valid_is_refused() {
        use rustls::client::danger::ServerCertVerifier;
        let pin = CertificateDer::from(fixture("tls_test.crt.der"));
        let v = PinnedVerifier::new(pin.clone()).unwrap();
        let year_2000 = UnixTime::since_unix_epoch(std::time::Duration::from_secs(946_684_800));
        let err = v
            .verify_server_cert(&pin, &[], &server_name(), &[], year_2000)
            .unwrap_err();
        assert!(
            matches!(
                err,
                rustls::Error::InvalidCertificate(
                    CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. }
                )
            ),
            "{err:?}"
        );
        assert!(is_certificate_error(&err));
    }

    #[test]
    fn only_identity_mismatches_count_as_certificate_errors() {
        use rustls::Error::InvalidCertificate as Bad;
        assert!(is_certificate_error(&Bad(
            CertificateError::ApplicationVerificationFailure
        )));
        assert!(is_certificate_error(&Bad(CertificateError::Expired)));
        assert!(is_certificate_error(&Bad(CertificateError::UnknownIssuer)));
        assert!(!is_certificate_error(&Bad(CertificateError::BadSignature)));
        assert!(!is_certificate_error(&Bad(CertificateError::BadEncoding)));
        assert!(!is_certificate_error(&rustls::Error::General("x".into())));
        assert!(!is_certificate_error(&std::io::Error::other("x")));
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

    #[test]
    fn der_to_pem_is_one_certificate_in_64_columns() {
        let der = fixture("tls_test.crt.der");
        let pem = der_to_pem(&der);
        assert!(
            pem.starts_with("-----BEGIN CERTIFICATE-----\n")
                && pem.ends_with("-----END CERTIFICATE-----\n")
        );
        assert!(pem.lines().all(|l| l.len() <= 64));
        assert!(!pem.contains('\r'));
        assert_eq!(parse_cert_pem(&pem).unwrap().as_ref(), der.as_slice());
        assert!(pem.len() < MAX_CERT_BYTES);
    }

    #[test]
    fn a_saved_certificate_loads_back_and_replaces_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let first = CertificateDer::from(fixture("tls_test.crt.der"));
        let second = CertificateDer::from(fixture("tls_other.crt.der"));
        save_cert(dir.path(), &first).unwrap();
        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, first);
        save_cert(dir.path(), &second).unwrap();
        assert_eq!(load_cert(dir.path()).unwrap().unwrap().1, second);
    }

    #[test]
    fn something_that_is_not_a_certificate_is_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let junk = CertificateDer::from(vec![1u8, 2, 3, 4]);
        assert!(save_cert(dir.path(), &junk).is_err());
        assert!(!dir.path().join(CERT_FILE).exists());
    }

    #[test]
    fn forgetting_says_whether_there_was_one() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!forget_cert(dir.path()).unwrap());
        save_cert(
            dir.path(),
            &CertificateDer::from(fixture("tls_test.crt.der")),
        )
        .unwrap();
        assert!(forget_cert(dir.path()).unwrap());
        assert!(load_cert(dir.path()).unwrap().is_none());
    }
}
