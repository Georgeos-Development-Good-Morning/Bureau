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
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/fixtures/tls")
        })
}

fn cert(name: &str) -> CertificateDer<'static> {
    CertificateDer::from(std::fs::read(dir().join(format!("tls_{name}.crt.der"))).unwrap())
}

fn key(name: &str) -> PrivateKeyDer<'static> {
    PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(
        std::fs::read(dir().join(format!("tls_{name}.key.der"))).unwrap(),
    ))
}

/// None on success, else the client's error text.
async fn handshake_inner(served: &str, trusted: &str, name: ServerName<'static>) -> Option<String> {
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
            assert!(
                is_certificate_error(&e),
                "not reported as a certificate error: {e}"
            );
            Some(e.to_string())
        }
    };
    let _ = srv.await;
    result
}

/// The handshake under a 10 s limit, so a stuck one fails instead of hanging the run.
async fn handshake(served: &str, trusted: &str, name: ServerName<'static>) -> Option<String> {
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        handshake_inner(served, trusted, name),
    )
    .await
    .expect("the handshake took more than 10 s")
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

#[tokio::test]
async fn a_refused_connection_is_not_a_certificate_error() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let e = TcpStream::connect(("127.0.0.1", port)).await.unwrap_err();
    assert!(!is_certificate_error(&e));
}

#[tokio::test]
async fn a_server_that_closes_right_after_accept_is_not_a_certificate_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        drop(tcp);
    });
    let connector = TlsConnector::from(client_config(cert("test")).unwrap());
    let tcp = TcpStream::connect(addr).await.unwrap();
    let e = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        connector.connect(server_name(), tcp),
    )
    .await
    .expect("no answer within 10 s")
    .unwrap_err();
    assert!(!is_certificate_error(&e), "{e}");
}
