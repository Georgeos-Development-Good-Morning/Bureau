//! Its own test binary: it changes the process environment, which no other test may see.
//! The token goes in a header of every request, so the board is reached directly: a proxy set
//! in the environment (by the user, or by something that wants the traffic) is never used.

use std::time::Duration;

use bureau_core::credentials::Credentials;
use bureau_core::link::BoardLink;
use bureau_core::secrets::Token;
use bureau_core::testing::{fixture_cert, tls_server};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn proxy_variables_in_the_environment_are_ignored() {
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let proxy = format!("http://127.0.0.1:{closed}");
    // SAFETY: the only test in this binary, and set before any client or thread reads them.
    unsafe {
        for name in [
            "HTTPS_PROXY",
            "https_proxy",
            "ALL_PROXY",
            "all_proxy",
            "HTTP_PROXY",
            "http_proxy",
        ] {
            std::env::set_var(name, &proxy);
        }
        std::env::remove_var("NO_PROXY");
        std::env::remove_var("no_proxy");
    }
    let server = tls_server("test", |mut conn| async move {
        let mut buf = vec![0u8; 4096];
        let _ = conn.read(&mut buf).await;
        let body = "ok";
        let text = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = conn.write_all(text.as_bytes()).await;
        let _ = conn.flush().await;
    })
    .await;
    let board = BoardLink::with_credentials(
        "127.0.0.1",
        server.port,
        Credentials {
            token: Token::new("s3cret-token"),
            pin: fixture_cert("test"),
        },
    )
    .http()
    .await
    .unwrap();
    let reply = board
        .get("/update/status", &[], Duration::from_secs(5))
        .await
        .expect("reached the board directly, not through the proxy in the environment");
    assert_eq!(reply.status, 200);
}
