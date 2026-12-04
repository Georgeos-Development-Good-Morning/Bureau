//! Connecting to the board: TCP straight to it (never a proxy), TLS with the pinned verifier,
//! then the WebSocket handshake on /ws.

use std::time::Duration;

use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use rustls::pki_types::CertificateDer;

use crate::credentials::Credentials;
use crate::tls::{client_config, find_rustls_error, is_certificate_error, server_name};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_MESSAGE: usize = 64 * 1024;

pub type BoardSocket = WebSocketStream<TlsStream<TcpStream>>;

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("the board didn't answer within {} s", CONNECT_TIMEOUT.as_secs())]
    Timeout,
    #[error(
        "the board's certificate isn't the one saved when this computer was paired; pair again"
    )]
    Certificate,
    #[error("couldn't reach the board: {0}")]
    Unreachable(String),
}

/// `[fe80::1]` and `fe80::1` are the same host.
pub(crate) fn bare(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
}

/// The WebSocket URL. A zone id (`fe80::1%eth0`) is for the TCP connection only; it stays out
/// of the URL (and so out of the Host header).
pub fn url(host: &str, port: u16) -> String {
    let host = bare(host);
    if host.contains(':') {
        let no_zone = host.split('%').next().unwrap_or(host);
        format!("wss://[{no_zone}]:{port}/ws")
    } else {
        format!("wss://{host}:{port}/ws")
    }
}

pub async fn connect(host: &str, port: u16, creds: &Credentials) -> Result<BoardSocket, LinkError> {
    connect_pinned(host, port, &creds.pin).await
}

/// The same connection from a pin alone: pairing has a certificate the person has just checked
/// and no token yet.
pub async fn connect_pinned(
    host: &str,
    port: u16,
    pin: &CertificateDer<'static>,
) -> Result<BoardSocket, LinkError> {
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        let tls = tls_stream(host, port, pin).await?;
        websocket(host, port, tls).await
    })
    .await
    .map_err(|_| LinkError::Timeout)?
}

/// TCP straight to the board and TLS trusting the pin alone, for the HTTPS calls (updates).
pub async fn connect_tls(
    host: &str,
    port: u16,
    pin: &CertificateDer<'static>,
) -> Result<TlsStream<TcpStream>, LinkError> {
    tokio::time::timeout(CONNECT_TIMEOUT, tls_stream(host, port, pin))
        .await
        .map_err(|_| LinkError::Timeout)?
}

async fn tls_stream(
    host: &str,
    port: u16,
    pin: &CertificateDer<'static>,
) -> Result<TlsStream<TcpStream>, LinkError> {
    let host = bare(host);
    let tcp = TcpStream::connect((host, port))
        .await
        .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    tcp.set_nodelay(true).ok();
    let config = client_config(pin.clone()).map_err(|e| LinkError::Unreachable(e.to_string()))?;
    TlsConnector::from(config)
        .connect(server_name(), tcp)
        .await
        .map_err(|e| {
            if is_certificate_error(&e) {
                LinkError::Certificate
            } else if find_rustls_error(&e).is_some() {
                LinkError::Unreachable(format!("the board failed to prove its identity: {e}"))
            } else {
                LinkError::Unreachable(e.to_string())
            }
        })
}

async fn websocket(
    host: &str,
    port: u16,
    tls: TlsStream<TcpStream>,
) -> Result<BoardSocket, LinkError> {
    let request = url(bare(host), port)
        .into_client_request()
        .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    // As the Python companion: max_size=65536. The board never sends anything near this.
    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(MAX_MESSAGE);
    ws_config.max_frame_size = Some(MAX_MESSAGE);
    let (ws, _response) =
        tokio_tungstenite::client_async_with_config(request, tls, Some(ws_config))
            .await
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::Token;
    use rustls::pki_types::CertificateDer;

    fn creds() -> Credentials {
        Credentials {
            token: Token::new("t"),
            pin: CertificateDer::from(
                std::fs::read(
                    crate::manifest_dir!().join("../../../protocol/fixtures/tls/tls_test.crt.der"),
                )
                .unwrap(),
            ),
        }
    }

    #[test]
    fn url_brackets_ipv6() {
        assert_eq!(url("bureau.local", 443), "wss://bureau.local:443/ws");
        assert_eq!(url("fe80::1", 443), "wss://[fe80::1]:443/ws");
        assert_eq!(url("[fe80::1]", 443), "wss://[fe80::1]:443/ws");
    }

    #[test]
    fn a_zone_id_stays_out_of_the_url_and_the_url_is_valid() {
        let u = url("fe80::1%eth0", 443);
        assert_eq!(u, "wss://[fe80::1]:443/ws");
        assert!(u.into_client_request().is_ok());
        assert_eq!(bare("[fe80::1%eth0]"), "fe80::1%eth0");
    }

    #[tokio::test]
    async fn a_refused_connection_is_unreachable_not_a_certificate_problem() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let err = connect("127.0.0.1", port, &creds()).await.unwrap_err();
        assert!(matches!(err, LinkError::Unreachable(_)), "{err:?}");
    }

    #[tokio::test]
    async fn a_server_that_hangs_up_is_unreachable_not_a_certificate_problem() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (s, _) = l.accept().await.unwrap();
            drop(s);
        });
        let err = tokio::time::timeout(
            Duration::from_secs(10),
            connect("127.0.0.1", port, &creds()),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(matches!(err, LinkError::Unreachable(_)), "{err:?}");
    }
}
