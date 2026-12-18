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
        assert_eq!(
            der,
            fixture_cert("other"),
            "it reports what it is shown, whichever it is"
        );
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
        let got = tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .unwrap()
            .unwrap();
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
