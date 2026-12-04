//! Finding a board on the network: a one-shot mDNS query for `_bureau._tcp` (RFC 6762), as
//! pairing.py does it. One UDP query to the multicast group of our own, then the answers are
//! read for a moment; `hickory-proto` (messages only: no resolver, no runtime) builds the query
//! and parses the answers. Everything in an answer comes from any host on the LAN, so a packet
//! that does not parse is ignored, the records read are bounded, and names are made printable
//! before they are shown.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::{Name, RData, RecordType};
use tokio::net::UdpSocket;
use tokio::time::Instant;

use crate::text::printable;

pub const SERVICE: &str = "_bureau._tcp.local";
pub const MDNS_GROUP: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
const MAX_RECORDS: usize = 64; // records read from one answer...
const MAX_ALL_RECORDS: usize = 512; // ...and from every answer to one query

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The mDNS instance name, e.g. "Bureau".
    pub name: String,
    /// e.g. "bureau.local".
    pub host: String,
    /// The plain port the record names (80); pairing uses the TLS port.
    pub port: u16,
    /// IPv4 address, empty when unknown.
    pub address: String,
    /// Its HTTPS port from the `tls` TXT entry; 0 when it doesn't say (older firmware).
    pub tls_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    Ptr(String),
    Srv { port: u16, target: String },
    A(Ipv4Addr),
    Txt(BTreeMap<String, String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub name: String, // lower case
    pub data: Data,
}

/// A PTR query for `_bureau._tcp.local` asking for a unicast answer (the QU bit).
pub fn build_query(txid: u16) -> Vec<u8> {
    let mut message = Message::new(txid, MessageType::Query, OpCode::Query);
    message.metadata.recursion_desired = false;
    let name = Name::from_ascii(SERVICE).expect("SERVICE is a valid name");
    let mut query = Query::query(name, RecordType::PTR);
    query.set_mdns_unicast_response(true);
    message.add_query(query);
    message.to_vec().expect("one short query always encodes")
}

/// The labels of a name joined with dots (no escapes, no trailing dot): what the board named
/// itself, to be made printable by the caller.
fn dotted(name: &Name) -> String {
    name.iter()
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(".")
}

/// A TXT record's `key=value` strings (printable, short). Anything odd is skipped.
fn txt(strings: &[Box<[u8]>]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for item in strings.iter().take(16) {
        let item: String = item
            .iter()
            .map(|&b| if b < 128 { b as char } else { '\u{FFFD}' })
            .collect();
        if let Some((k, v)) = item.split_once('=') {
            out.insert(printable(k, 16).to_lowercase(), printable(v, 32));
        }
    }
    out
}

/// Every PTR, SRV, A and TXT record of an mDNS response (AAAA is understood by the parser and
/// not kept: a board is shown by its IPv4 address); a packet that is not a response, or does
/// not parse, gives nothing.
pub fn parse_records(packet: &[u8]) -> Vec<Record> {
    let Ok(message) = Message::from_vec(packet) else {
        return Vec::new();
    };
    if message.metadata.message_type != MessageType::Response {
        return Vec::new(); // a query, not a response
    }
    message
        .all_sections()
        .take(MAX_RECORDS)
        .filter_map(|record| {
            let data = match &record.data {
                RData::PTR(ptr) => Data::Ptr(dotted(&ptr.0)),
                RData::SRV(srv) => Data::Srv {
                    port: srv.port,
                    target: dotted(&srv.target),
                },
                RData::A(a) => Data::A(a.0),
                RData::TXT(t) => Data::Txt(txt(&t.txt_data)),
                _ => return None,
            };
            Some(Record {
                name: dotted(&record.name).to_lowercase(),
                data,
            })
        })
        .collect()
}

fn tls_port(text: Option<&String>) -> u16 {
    text.filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|t| t.parse::<u32>().ok())
        .filter(|n| (1..65536).contains(n))
        .map_or(0, |n| n as u16)
}

pub fn boards_from(records: &[Record]) -> Vec<Found> {
    let service = SERVICE.to_lowercase();
    let mut found: Vec<Found> = Vec::new();
    for ptr in records {
        let Data::Ptr(instance) = &ptr.data else {
            continue;
        };
        if ptr.name != service {
            continue;
        }
        let key = instance.to_lowercase();
        let (port, target) = records
            .iter()
            // the first record for a name wins: a later answer must not replace what was seen
            .find_map(|r| match &r.data {
                Data::Srv { port, target } if r.name == key => Some((*port, target.clone())),
                _ => None,
            })
            .unwrap_or((80, String::new()));
        let host = match target.trim_end_matches('.') {
            "" => format!(
                "{}.local",
                instance.split('.').next().unwrap_or("").to_lowercase()
            ),
            t => t.to_string(),
        };
        let name = if key.ends_with(&format!(".{service}")) {
            instance[..instance.len() - service.len() - 1].to_string()
        } else {
            instance.clone()
        };
        let address = records
            .iter()
            .find_map(|r| match &r.data {
                Data::A(ip) if r.name == host.to_lowercase() => Some(ip.to_string()),
                _ => None,
            })
            .unwrap_or_default();
        let tls = records.iter().find_map(|r| match &r.data {
            Data::Txt(t) if r.name == key => Some(tls_port(t.get("tls"))),
            _ => None,
        });
        let board = Found {
            name: printable(&name, 63),
            host: printable(&host, 255),
            port,
            address: printable(&address, 15),
            tls_port: tls.unwrap_or(0),
        };
        match found.iter_mut().find(|f| f.host == board.host) {
            Some(_) => {} // one board per host; the first answer stays
            None => found.push(board),
        }
    }
    found
}

/// RFC 6762 6.7: a responder answers from the port it was asked on (5353). A packet from any other
/// source port is not an answer to this query.
fn from_responder_port(from: SocketAddr, expected: u16) -> bool {
    from.port() == expected
}

/// Boards answering on this network (empty when none, or when mDNS is blocked).
pub async fn discover(timeout: Duration) -> Vec<Found> {
    discover_via(MDNS_GROUP, timeout).await
}

/// `discover` with the query sent to `target` (the multicast group; a test's own responder).
pub async fn discover_via(target: SocketAddr, timeout: Duration) -> Vec<Found> {
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0").await else {
        return Vec::new(); // not port 5353: responders then answer us directly
    };
    let _ = socket.set_multicast_ttl_v4(255);
    let txid = 1 + (std::process::id() as u16 % 0xFFFE);
    if socket.send_to(&build_query(txid), target).await.is_err() {
        return Vec::new();
    }
    let deadline = Instant::now() + timeout;
    let mut records = Vec::new();
    let mut packet = vec![0u8; 9000];
    while let Ok(Ok((n, from))) =
        tokio::time::timeout_at(deadline, socket.recv_from(&mut packet)).await
    {
        if !from_responder_port(from, target.port()) {
            continue; // mDNS answers come from the mDNS port; anything else is not an answer
        }
        records.extend(parse_records(&packet[..n]));
        if records.len() >= MAX_ALL_RECORDS {
            break; // someone on the LAN flooding answers
        }
    }
    boards_from(&records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> Vec<u8> {
        let mut out: Vec<u8> = n
            .split('.')
            .flat_map(|p| [vec![p.len() as u8], p.as_bytes().to_vec()].concat())
            .collect();
        out.push(0);
        out
    }

    fn record(owner: &[u8], rtype: u16, rdata: &[u8]) -> Vec<u8> {
        let mut r = owner.to_vec();
        r.extend_from_slice(&rtype.to_be_bytes());
        r.extend_from_slice(&0x8001u16.to_be_bytes());
        r.extend_from_slice(&120u32.to_be_bytes());
        r.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        r.extend_from_slice(rdata);
        r
    }

    fn header(flags: u16, qd: u16, an: u16, ar: u16) -> Vec<u8> {
        [0, flags, qd, an, 0, ar]
            .iter()
            .flat_map(|f: &u16| f.to_be_bytes())
            .collect()
    }

    /// What an ESP-IDF mdns responder sends: PTR, SRV (with a compressed name) and A.
    fn esp_response() -> Vec<u8> {
        let mut p = header(0x8400, 0, 1, 2);
        let service = name("_bureau._tcp.local");
        let inst_ptr = [
            b"\x06Bureau".to_vec(),
            (0xC000u16 | 12).to_be_bytes().to_vec(),
        ]
        .concat();
        let ptr = record(&service, 12, &inst_ptr);
        let inst_at = 12 + service.len() + 10;
        p.extend(&ptr);
        let srv_rdata = [vec![0, 0, 0, 0, 0, 80], name("bureau.local")].concat();
        p.extend(record(
            &(0xC000u16 | inst_at as u16).to_be_bytes(),
            33,
            &srv_rdata,
        ));
        p.extend(record(&name("bureau.local"), 1, &[192, 168, 1, 42]));
        p
    }

    #[test]
    fn the_query_is_a_unicast_ptr_for_the_service() {
        let q = build_query(7);
        assert_eq!(&q[..12], &[0, 7, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            &q[12..],
            [name("_bureau._tcp.local"), vec![0, 12, 0x80, 0x01]].concat()
        );
    }

    #[test]
    fn a_boards_answer_is_read_through_a_compressed_name() {
        let records = parse_records(&esp_response());
        assert!(records.contains(&Record {
            name: "_bureau._tcp.local".into(),
            data: Data::Ptr("Bureau._bureau._tcp.local".into())
        }));
        assert!(records.contains(&Record {
            name: "bureau.local".into(),
            data: Data::A(Ipv4Addr::new(192, 168, 1, 42))
        }));
        assert_eq!(
            boards_from(&records),
            [Found {
                name: "Bureau".into(),
                host: "bureau.local".into(),
                port: 80,
                address: "192.168.1.42".into(),
                tls_port: 0
            }]
        );
    }

    #[test]
    fn the_tls_txt_entry_gives_the_encrypted_port() {
        let inst = "Bureau._bureau._tcp.local";
        let mut p = header(0x8400, 0, 1, 3);
        p.extend(record(&name("_bureau._tcp.local"), 12, &name(inst)));
        p.extend(record(
            &name(inst),
            33,
            &[vec![0, 0, 0, 0, 0, 80], name("bureau.local")].concat(),
        ));
        p.extend(record(&name(inst), 16, b"\x07tls=443\x05x=yes\x04junk"));
        p.extend(record(&name("bureau.local"), 1, &[192, 168, 1, 42]));
        let boards = boards_from(&parse_records(&p));
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].tls_port, 443);
    }

    #[test]
    fn a_nonsense_tls_port_means_no_tls() {
        for text in ["", "0", "65536", "44x", "-1"] {
            assert_eq!(tls_port(Some(&text.to_string())), 0, "{text:?}");
        }
        assert_eq!(tls_port(Some(&"8443".to_string())), 8443);
        assert_eq!(tls_port(None), 0);
    }

    #[test]
    fn malformed_packets_give_nothing() {
        let query_not_answer = [header(0, 0, 1, 0), b"\x03abc\0".to_vec()].concat();
        let self_pointer = [header(0x8400, 0, 1, 0), vec![0xC0, 0x0C]].concat();
        let label_past_end = [header(0x8400, 0, 1, 0), b"\x3fabc".to_vec()].concat();
        let truncated = [header(0x8400, 0, 5, 0), vec![0, 0, 0, 0]].concat();
        let reserved_label = [header(0x8400, 0, 1, 0), vec![0x80]].concat();
        for packet in [
            vec![],
            vec![0; 11],
            query_not_answer,
            self_pointer,
            label_past_end,
            truncated,
            reserved_label,
        ] {
            assert!(parse_records(&packet).is_empty(), "{packet:?}");
            assert!(boards_from(&parse_records(&packet)).is_empty());
        }
    }

    #[test]
    fn corrupted_answers_never_panic() {
        // A tiny deterministic generator: no extra crate for a fuzz loop.
        let mut seed = 5u64;
        let mut next = move |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % n
        };
        let good = esp_response();
        for _ in 0..3000 {
            let mut b = good.clone();
            for _ in 0..=next(6) {
                let at = next(b.len());
                b[at] = next(256) as u8;
            }
            b.truncate(next(b.len() + 1));
            let _ = boards_from(&parse_records(&b));
        }
    }

    #[test]
    fn every_truncation_of_an_answer_is_ignored_and_an_aaaa_record_is_skipped() {
        let mut p = header(0x8400, 0, 1, 2);
        p.extend(record(
            &name("_bureau._tcp.local"),
            12,
            &name("Bureau._bureau._tcp.local"),
        ));
        p.extend(record(
            &name("bureau.local"),
            28,
            &[0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
        ));
        p.extend(record(&name("bureau.local"), 1, &[192, 168, 1, 42]));
        let whole = parse_records(&p);
        assert_eq!(whole.len(), 2, "PTR and A kept, AAAA skipped: {whole:?}");
        for n in 0..p.len() {
            let _ = boards_from(&parse_records(&p[..n])); // must not panic
        }
    }

    #[test]
    fn names_from_the_network_are_made_printable() {
        let inst = "Evil\x1b[31m._bureau._tcp.local";
        let mut p = header(0x8400, 0, 1, 0);
        p.extend(record(&name("_bureau._tcp.local"), 12, &name(inst)));
        let boards = boards_from(&parse_records(&p));
        assert_eq!(boards[0].name, "Evil[31m");
    }

    #[tokio::test]
    async fn discover_reads_what_a_responder_sends_back() {
        let responder = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = responder.local_addr().unwrap();
        tokio::spawn(async move {
            let mut q = [0u8; 512];
            let (n, from) = responder.recv_from(&mut q).await.unwrap();
            assert_eq!(&q[..n][12..n], &build_query(0)[12..]);
            responder.send_to(&esp_response(), from).await.unwrap();
        });
        let boards = discover_via(target, Duration::from_millis(500)).await;
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].address, "192.168.1.42");
    }

    #[test]
    fn the_first_answer_for_a_board_stays() {
        let mk = |ip: [u8; 4]| {
            let mut p = header(0x8400, 0, 1, 2);
            let inst = "Bureau._bureau._tcp.local";
            p.extend(record(&name("_bureau._tcp.local"), 12, &name(inst)));
            p.extend(record(
                &name(inst),
                33,
                &[vec![0, 0, 0, 0, 0, 80], name("bureau.local")].concat(),
            ));
            p.extend(record(&name("bureau.local"), 1, &ip));
            parse_records(&p)
        };
        let mut all = mk([192, 168, 1, 42]);
        all.extend(mk([10, 6, 6, 6])); // a later answer, same instance and host
        let boards = boards_from(&all);
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0].address, "192.168.1.42");
    }

    #[test]
    fn only_port_5353_answers_count() {
        let from = |port| SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
        assert!(from_responder_port(from(5353), 5353));
        assert!(!from_responder_port(from(40000), 5353));
        assert!(!from_responder_port(from(0), 5353));
    }

    #[tokio::test]
    async fn an_answer_from_another_port_is_ignored() {
        let responder = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = responder.local_addr().unwrap();
        tokio::spawn(async move {
            let mut q = [0u8; 512];
            let (_, from) = responder.recv_from(&mut q).await.unwrap();
            // Answer from a different socket, hence a different source port.
            let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            other.send_to(&esp_response(), from).await.unwrap();
        });
        let boards = discover_via(target, Duration::from_millis(500)).await;
        assert!(boards.is_empty(), "{boards:?}");
    }

    #[tokio::test]
    async fn discover_with_no_answer_is_empty() {
        let quiet = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let boards = discover_via(quiet.local_addr().unwrap(), Duration::from_millis(200)).await;
        assert!(boards.is_empty());
    }
}
