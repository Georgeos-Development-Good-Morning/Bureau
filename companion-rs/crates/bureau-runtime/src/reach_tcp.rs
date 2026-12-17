//! The door for the Internet view's samples: `bureau_providers::internet::Reach` over plain TCP.
//!
//! It opens a connection to a public resolver and closes it, and can do nothing else: the two
//! addresses are written here, no name is looked up, nothing is sent and nothing is read. (No TLS
//! context, so nothing for `unverified_tls_only_in_peek.rs` to list.)

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::time::{Duration, Instant};

use bureau_providers::internet::Reach;

/// Cloudflare's and Google's public resolvers; the second is asked when the first doesn't answer.
const HOSTS: [SocketAddr; 2] = [
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(1, 1, 1, 1), 443)),
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::new(8, 8, 8, 8), 443)),
];
const LIMIT: Duration = Duration::from_secs(1);

pub struct TcpReach;

impl Reach for TcpReach {
    fn connect(&self) -> Option<Duration> {
        first_of(&HOSTS, LIMIT)
    }
}

/// How long the first of `hosts` that answers took, each given `limit`.
fn first_of(hosts: &[SocketAddr], limit: Duration) -> Option<Duration> {
    hosts.iter().find_map(|host| {
        let start = Instant::now();
        TcpStream::connect_timeout(host, limit)
            .ok()
            .map(|_| start.elapsed())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    /// A loopback address nothing listens on.
    fn closed() -> SocketAddr {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
    }

    #[test]
    fn it_opens_a_connection_sends_nothing_and_falls_back_to_the_second() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let open = server.local_addr().unwrap();
        assert!(first_of(&[closed(), open], Duration::from_secs(3)).is_some());
        let mut got = Vec::new();
        server.accept().unwrap().0.read_to_end(&mut got).unwrap();
        assert!(got.is_empty());
        assert_eq!(first_of(&[closed()], Duration::from_millis(500)), None);
    }
}
