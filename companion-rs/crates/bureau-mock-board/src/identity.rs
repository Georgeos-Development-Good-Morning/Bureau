//! A throwaway TLS identity shaped like the board's own (firmware/main/tls_identity.c): an ECDSA
//! P-256 key and a self-signed certificate naming `<hostname>.local` and the pinned server name,
//! `CA:FALSE`, valid until 2125. For `--tls` and the tests only.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rcgen::{CertificateParams, DistinguishedName, DnType, IsCa, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::TlsAcceptor;

/// TLS_SERVER_NAME in firmware/main/tls_identity.h: the name every companion verifies.
pub const SERVER_NAME: &str = "bureau-board.invalid";
/// How many bytes of the certificate's SHA-256 the board shows as its fingerprint.
const FP_BYTES: usize = 8;

pub struct Identity {
    pub cert_pem: String,
    pub key_pem: String,
    pub cert_der: Vec<u8>,
    key_der: Vec<u8>,
}

pub fn make_identity(hostname: &str) -> Identity {
    let mut params = CertificateParams::new(vec![format!("{hostname}.local"), SERVER_NAME.into()])
        .expect("valid names");
    let mut name = DistinguishedName::new();
    name.push(DnType::CommonName, hostname);
    params.distinguished_name = name;
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    params.not_after = rcgen::date_time_ymd(2125, 12, 31);
    let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a P-256 key");
    let cert = params.self_signed(&key).expect("a self-signed certificate");
    Identity {
        cert_pem: cert.pem(),
        key_pem: key.serialize_pem(),
        cert_der: cert.der().to_vec(),
        key_der: key.serialize_der(),
    }
}

/// Writes `data` to `path` readable by its owner only (0600 on Unix, from the moment it exists).
fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // A file that was already there keeps its old mode through `open`.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(data)
}

impl Identity {
    /// Writes `board.crt` and `board.keyfile` into `folder`; returns their paths.
    pub fn write(&self, folder: &Path) -> std::io::Result<(PathBuf, PathBuf)> {
        std::fs::create_dir_all(folder)?;
        let (crt, key) = (folder.join("board.crt"), folder.join("board.keyfile"));
        write_private(&crt, self.cert_pem.as_bytes())?;
        write_private(&key, self.key_pem.as_bytes())?;
        Ok((crt, key))
    }

    pub fn fingerprint(&self) -> String {
        fingerprint(&self.cert_der)
    }

    // ring, as the companion (`bureau_core::tls::provider`, which says why the deprecation is
    // allowed); not called from there because this crate deliberately has no bureau-core.
    #[allow(deprecated)]
    pub fn acceptor(&self) -> TlsAcceptor {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(self.cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_der.clone())),
            )
            .expect("a usable identity");
        TlsAcceptor::from(Arc::new(config))
    }
}

/// The first 8 bytes of the certificate's SHA-256 as the board shows it: `AB12 CD34 EF56 7890`.
pub fn fingerprint(der: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, der);
    let hex = hex(&digest.as_ref()[..FP_BYTES]).to_uppercase();
    hex.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fingerprint_has_four_groups_of_four() {
        let id = make_identity("bureau");
        let fp = id.fingerprint();
        assert_eq!(fp.split(' ').count(), 4, "{fp}");
        assert!(
            fp.split(' ')
                .all(|g| g.len() == 4 && g.bytes().all(|b| b.is_ascii_hexdigit()))
        );
        assert!(id.cert_pem.starts_with("-----BEGIN CERTIFICATE-----"));
    }
}
