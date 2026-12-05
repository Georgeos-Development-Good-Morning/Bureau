//! A fake Bureau board for developing and testing without hardware, written from PROTOCOL.md.
//!
//! It speaks the board's protocol: checks `hello`, replies `welcome`, pairs, takes firmware
//! updates, serves the debug pages, prints everything it receives and says `PROTOCOL VIOLATION`
//! for whatever a companion sends that the board would not take. The message checks
//! ([`checks::CHECKS`], one row per type) are an independent reading of the contract; the example
//! messages in `protocol/fixtures/` must pass them (`tests/fixtures.rs`).
//!
//! This crate replaces `companion/src/bureau/tools/mock_board.py` (M4 step 6, ADR 0005). It does
//! not depend on `bureau-core`, on purpose: a check that shared the companion's types could share
//! its mistakes.

pub mod board;
pub mod checks;
pub mod http;
pub mod identity;
pub mod text;

use std::sync::Arc;

use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

pub use board::{Board, Options, OtaOptions, Shared};

/// Accepts connections until the task is dropped: each is a WebSocket session or one HTTP
/// request, over TLS when an acceptor is given.
pub async fn serve(board: Shared, listener: TcpListener, tls: Option<TlsAcceptor>) {
    loop {
        let Ok((tcp, _)) = listener.accept().await else {
            continue;
        };
        let (board, tls) = (Arc::clone(&board), tls.clone());
        tokio::spawn(async move {
            match tls {
                Some(acceptor) => {
                    // a client that never finishes the handshake is let go
                    let shaken = tokio::time::timeout(http::SETUP_TIMEOUT, acceptor.accept(tcp));
                    if let Ok(Ok(stream)) = shaken.await {
                        http::serve_conn(board, stream).await;
                    }
                }
                None => http::serve_conn(board, tcp).await,
            }
        });
    }
}
