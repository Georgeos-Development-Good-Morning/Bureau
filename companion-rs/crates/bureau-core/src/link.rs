//! Connecting to the board: TCP straight to it (never a proxy), TLS with the pinned verifier,
//! then the WebSocket handshake on /ws.

use std::time::Duration;

use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::credentials::Credentials;
use crate::tls::{client_config, is_certificate_error, server_name};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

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

pub fn url(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("wss://[{host}]:{port}/ws")
    } else {
        format!("wss://{host}:{port}/ws")
    }
}

pub async fn connect(host: &str, port: u16, creds: &Credentials) -> Result<BoardSocket, LinkError> {
    tokio::time::timeout(CONNECT_TIMEOUT, connect_inner(host, port, creds))
        .await
        .map_err(|_| LinkError::Timeout)?
}

async fn connect_inner(
    host: &str,
    port: u16,
    creds: &Credentials,
) -> Result<BoardSocket, LinkError> {
    let tcp = TcpStream::connect((host, port))
        .await
        .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    tcp.set_nodelay(true).ok();
    let config =
        client_config(creds.pin.clone()).map_err(|e| LinkError::Unreachable(e.to_string()))?;
    let tls = TlsConnector::from(config)
        .connect(server_name(), tcp)
        .await
        .map_err(|e| {
            if is_certificate_error(&e) {
                LinkError::Certificate
            } else {
                LinkError::Unreachable(e.to_string())
            }
        })?;
    let request = url(host, port)
        .into_client_request()
        .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    let mut ws_config = WebSocketConfig::default();
    ws_config.max_message_size = Some(1 << 20); // the board never sends anything near this
    let (ws, _response) =
        tokio_tungstenite::client_async_with_config(request, tls, Some(ws_config))
            .await
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;
    Ok(ws)
}

#[cfg(test)]
mod tests {
    #[test]
    fn url_brackets_ipv6() {
        assert_eq!(super::url("bureau.local", 443), "wss://bureau.local:443/ws");
        assert_eq!(super::url("fe80::1", 443), "wss://[fe80::1]:443/ws");
    }
}
