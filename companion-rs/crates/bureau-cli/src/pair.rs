//! `bureau pair`: find the board, show its certificate's fingerprint for the
//! person to compare with the board's screen, ask for the code, trade it for a token over a
//! connection that trusts that certificate alone, and save both.
//!
//! Trust on first use, and nothing weaker: there is no `--plaintext` (a board that can't speak
//! TLS is told to update first). The certificate is read unverified in exactly one place
//! (`bureau_core::peek`), nothing is sent over that connection, and the code goes only over the
//! one `peek`'s fingerprint was confirmed for.

use std::path::Path;
use std::time::Duration;

use bureau_core::command;
use bureau_core::keyring::{CredentialStore, Keyring};
use bureau_core::link::{CONNECT_TIMEOUT, Who};
use bureau_core::mdns::Found;
use bureau_core::pairing::{PairError, is_code, request_token, save_pairing};
use bureau_core::peek::peek_certificate;
use bureau_core::text::printable;
use bureau_core::tls::{self, fingerprint};
use futures_util::future::BoxFuture;

use crate::console::Console;

const PAIR_LIMIT: Duration = Duration::from_secs(10);

pub type Finder<'a> = &'a (dyn Fn() -> BoxFuture<'static, Vec<Found>> + Sync);

pub struct Options<'a> {
    /// `--host`: skip looking for boards.
    pub host: Option<&'a str>,
    /// `--port`: the board's HTTPS port (what the connection to the board uses).
    pub port: Option<u16>,
    /// `--name`: what the board shows for this computer.
    pub name: Option<&'a str>,
    pub cfg_host: &'a str,
    pub cfg_tls_port: u16,
    /// This companion; the board shows `--name` instead of its computer's name when given.
    pub who: Who,
}

fn describe(b: &Found) -> String {
    let mut s = format!("{} at {}", b.name, b.host);
    if !b.address.is_empty() {
        s.push_str(&format!(" ({})", b.address));
    }
    s
}

/// The `bureau pair` command; returns the exit code.
pub async fn run<S: CredentialStore>(
    o: &Options<'_>,
    dir: &Path,
    keyring: &Keyring<S>,
    con: &mut dyn Console,
    find: Finder<'_>,
) -> i32 {
    let mut host = o.host.map(str::to_string);
    let (mut tls_port, mut found_host) = (o.port.unwrap_or(o.cfg_tls_port), String::new());
    if host.is_none() {
        con.say("looking for boards on this network...");
        let boards = find().await;
        let chosen = match boards.len() {
            0 => None,
            1 => {
                // Anything on the network can answer an mDNS question: one answer is not trusted
                // any more than three.
                let b = &boards[0];
                let ip = if b.address.is_empty() {
                    &b.host
                } else {
                    &b.address
                };
                let same = con.ask(&format!(
                    "Found {} at {ip}. Use it? [y/N] ",
                    printable(&b.name, 60)
                ));
                if !matches!(same.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                    con.say("not pairing. Use --host to give the board's address.");
                    return 1;
                }
                Some(b.clone())
            }
            _ => {
                for (i, b) in boards.iter().enumerate() {
                    con.say(&format!("  {}. {}", i + 1, describe(b)));
                }
                let pick = con.ask("which one? [1] ");
                let pick = if pick.trim().is_empty() {
                    "1"
                } else {
                    pick.trim()
                };
                match pick.parse::<usize>() {
                    Ok(n)
                        if (1..=boards.len()).contains(&n)
                            && pick.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        Some(boards[n - 1].clone())
                    }
                    _ => {
                        con.say("no such board");
                        return 2;
                    }
                }
            }
        };
        match chosen {
            Some(b) => {
                host = Some(if b.address.is_empty() {
                    b.host.clone()
                } else {
                    b.address.clone()
                });
                if o.port.is_none() && b.tls_port != 0 {
                    tls_port = b.tls_port;
                }
                found_host = b.host.clone();
                con.say(&format!("found {}", describe(&b)));
            }
            None => {
                host = Some(o.cfg_host.to_string());
                con.say(&format!(
                    "no board answered; trying {} (use --host to pick another)",
                    o.cfg_host
                ));
            }
        }
    }
    let host = host.unwrap_or_default();

    con.say("On the board: Settings > Computer > Pair a computer.");
    let pin = match peek_certificate(&host, tls_port, CONNECT_TIMEOUT).await {
        // The same rules `save_cert` applies, before the person is asked for anything.
        Ok(der) if tls::check_savable(&der).is_ok() && tls::client_config(der.clone()).is_ok() => {
            der
        }
        Ok(_) => {
            con.say(&format!("the board at {host}:{tls_port} presented a certificate that can't be used: not pairing."));
            return 1;
        }
        Err(e) => {
            con.say(&format!(
                "couldn't make an encrypted connection to {host}:{tls_port} ({}): not pairing without encryption. \
Check the board's address and network (a board from before TLS needs updating first: `{}`).",
                printable(&e.to_string(), 120),
                command::run("update")
            ));
            return 1;
        }
    };
    con.say(&format!(
        "The board's fingerprint here: {}",
        fingerprint(&pin)
    ));
    let same = con.ask("Does the board's screen show the same fingerprint? [y/N] ");
    if !matches!(same.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        con.say(
            "not paired. If the fingerprints differ, something on this network may be standing between \
this computer and the board: pair from another network, or check the board's address.",
        );
        return 1;
    }
    let typed = con.ask("Code shown on the board: ");
    let code: String = typed.chars().filter(|c| !c.is_whitespace()).collect();
    if !is_code(&code) {
        con.say("the code is the six digits on the board's screen");
        return 2;
    }
    let who = Who {
        computer: o.name.unwrap_or(&o.who.computer).to_string(),
        ..o.who.clone()
    };
    let token = match request_token(&host, tls_port, &pin, &code, &who, PAIR_LIMIT).await {
        Ok(t) => t,
        Err(PairError::Refused { message, .. }) => {
            con.say(&format!("pairing failed: {message}"));
            return 1;
        }
        Err(PairError::Changed) => {
            con.say("pairing failed: the board's certificate changed during pairing");
            return 1;
        }
        Err(PairError::BadReply(m)) => {
            con.say(&format!(
                "pairing failed: the board's answer made no sense ({m})"
            ));
            return 1;
        }
        Err(PairError::Unreachable(m)) => {
            con.say(&format!(
                "couldn't reach the board at {host}:{tls_port}: {}",
                printable(&m, 120)
            ));
            return 1;
        }
    };
    if let Err(e) = save_pairing(dir, &token, &pin, keyring) {
        con.say(&e.to_string());
        return 1;
    }
    con.say(
        "paired over an encrypted connection; the token is in the OS keychain and the board's certificate \
next to config.toml.",
    );
    if tls_port != o.cfg_tls_port {
        con.say(&format!("note: this board speaks TLS on port {tls_port}: set [board] tls_port = {tls_port} in config.toml."));
    }
    if !found_host.is_empty() && !found_host.eq_ignore_ascii_case(o.cfg_host) {
        con.say(&format!(
            "note: config.toml says host = \"{}\" but this board is {found_host}: set [board] host = \"{found_host}\".",
            o.cfg_host
        ));
    }
    con.say(&format!(
        "Start the companion with `{}`.",
        command::run("run")
    ));
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::credentials::resolve;
    use bureau_core::keyring::MemoryStore;
    use bureau_core::testing::{Conn, TlsServer, fixture_cert, tls_server};
    use futures_util::{SinkExt, StreamExt};
    use std::sync::{Arc, Mutex};
    use tokio_tungstenite::tungstenite::Message as Ws;

    const GOOD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// A board that pairs with code 482913 and records the frames it was sent.
    async fn board(identity: &str) -> (TlsServer, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let server = tls_server(identity, move |conn: Conn| {
            let log = log.clone();
            async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else {
                    return;
                };
                let Some(Ok(Ws::Text(t))) = ws.next().await else {
                    return;
                };
                log.lock().unwrap().push(t.to_string());
                let reply = if t.contains("\"482913\"") {
                    format!(r#"{{"v":1,"type":"paired","data":{{"token":"{GOOD}"}}}}"#)
                } else {
                    r#"{"v":1,"type":"error","data":{"code":"bad_code"}}"#.to_string()
                };
                let _ = ws.send(Ws::text(reply)).await;
                let _ = ws.close(None).await;
            }
        })
        .await;
        (server, seen)
    }

    fn found(port: u16, name: &str) -> Found {
        Found {
            name: name.into(),
            host: "bureau.local".into(),
            port: 80,
            address: "127.0.0.1".into(),
            tls_port: port,
        }
    }

    fn opts(port: u16) -> Options<'static> {
        Options {
            host: None,
            port: None,
            name: None,
            cfg_host: "bureau.local",
            cfg_tls_port: port,
            who: Who {
                computer: "LAPTOP".into(),
                version: "0.3.0".into(),
                os: "windows".into(),
            },
        }
    }

    fn finder(boards: Vec<Found>) -> impl Fn() -> BoxFuture<'static, Vec<Found>> + Sync {
        move || {
            let b = boards.clone();
            Box::pin(async move { b })
        }
    }

    fn ring() -> Keyring<MemoryStore> {
        Keyring::new(MemoryStore::default(), "bureau")
    }

    #[tokio::test]
    async fn a_pairing_from_start_to_finish_saves_a_token_bound_to_the_certificate_that_was_checked()
     {
        let (server, seen) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        let mut con = Script::typing(&["y", "y", "482 913"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        let code = run(&opts(server.port), dir.path(), &keys, &mut con, &find).await;
        let out = con.output();
        assert_eq!(code, 0, "{out}");
        assert!(
            out.contains("found Bureau at bureau.local (127.0.0.1)"),
            "{out}"
        );
        assert!(
            out.contains(&format!(
                "The board's fingerprint here: {}",
                fingerprint(&fixture_cert("test"))
            )),
            "{out}"
        );
        assert!(out.contains("paired over an encrypted connection"), "{out}");
        // What was saved is what `bureau run` accepts, and only that certificate.
        let raw = keys.get("board-token").unwrap().unwrap();
        let pin = tls::load_cert(dir.path()).unwrap().unwrap().1;
        assert_eq!(pin, fixture_cert("test"));
        assert_eq!(
            resolve(Some(&raw), Some(pin), None).unwrap().token.expose(),
            GOOD
        );
        assert!(!out.contains(GOOD), "the token is never printed");
        let frames = seen.lock().unwrap();
        assert_eq!(frames.len(), 1);
        assert!(
            frames[0].contains(r#""code":"482913""#) && frames[0].contains(r#""name":"LAPTOP""#),
            "{}",
            frames[0]
        );
    }

    #[tokio::test]
    async fn a_board_that_takes_over_five_seconds_to_show_its_certificate_is_still_paired() {
        // Seen on 2026-12-24: a slow name lookup and a slow handshake add up to about 5 s.
        let (server, _) = board("test").await;
        let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (port, behind) = (relay.local_addr().unwrap().port(), server.port);
        tokio::spawn(async move {
            let mut wait = Duration::from_millis(5500); // the first connection only
            loop {
                let (mut near, _) = relay.accept().await.unwrap();
                tokio::time::sleep(std::mem::take(&mut wait)).await;
                tokio::spawn(async move {
                    let mut far = tokio::net::TcpStream::connect(("127.0.0.1", behind))
                        .await
                        .unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                });
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let mut con = Script::typing(&["y", "y", "482913"]);
        let find = finder(vec![found(port, "Bureau")]);
        let code = run(&opts(port), dir.path(), &ring(), &mut con, &find).await;
        assert_eq!(code, 0, "{}", con.output());
    }

    #[tokio::test]
    async fn a_person_who_does_not_confirm_the_fingerprint_sends_no_code() {
        let (server, seen) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        for answer in ["", "n", "no", "maybe"] {
            let mut con = Script::typing(&["y", answer, "482913"]);
            let find = finder(vec![found(server.port, "Bureau")]);
            assert_eq!(
                run(&opts(server.port), dir.path(), &keys, &mut con, &find).await,
                1,
                "{answer:?}"
            );
            assert!(
                con.output()
                    .contains("not paired. If the fingerprints differ"),
                "{}",
                con.output()
            );
            assert_eq!(con.asked.len(), 2, "never asked for the code");
        }
        assert!(seen.lock().unwrap().is_empty());
        assert!(keys.get("board-token").unwrap().is_none());
        assert!(!dir.path().join(tls::CERT_FILE).exists());
    }

    #[tokio::test]
    async fn a_wrong_code_saves_nothing() {
        let (server, _) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        let mut con = Script::typing(&["y", "yes", "000000"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        assert_eq!(
            run(&opts(server.port), dir.path(), &keys, &mut con, &find).await,
            1
        );
        assert!(
            con.output().contains("pairing failed: that code is wrong"),
            "{}",
            con.output()
        );
        assert!(keys.get("board-token").unwrap().is_none());
        assert!(!dir.path().join(tls::CERT_FILE).exists());
    }

    #[tokio::test]
    async fn a_code_that_is_not_six_digits_is_not_sent() {
        let (server, seen) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let mut con = Script::typing(&["y", "y", "12345"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        assert_eq!(
            run(&opts(server.port), dir.path(), &ring(), &mut con, &find).await,
            2
        );
        assert!(
            con.output().contains("the code is the six digits"),
            "{}",
            con.output()
        );
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn two_boards_ask_which_and_a_bad_answer_stops() {
        let (server, _) = board("test").await;
        let boards = vec![found(server.port, "Bureau"), found(server.port, "Other")];
        for (answer, code) in [("3", 2), ("x", 2), ("0", 2), ("-1", 2)] {
            let mut con = Script::typing(&[answer]);
            let dir = tempfile::tempdir().unwrap();
            assert_eq!(
                run(
                    &opts(server.port),
                    dir.path(),
                    &ring(),
                    &mut con,
                    &finder(boards.clone())
                )
                .await,
                code,
                "{answer}"
            );
            assert!(
                con.output()
                    .contains("  1. Bureau at bureau.local (127.0.0.1)")
                    && con.output().contains("no such board")
            );
        }
        let mut con = Script::typing(&["2", "y", "482913"]); // choose the second
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            run(
                &opts(server.port),
                dir.path(),
                &ring(),
                &mut con,
                &finder(boards.clone())
            )
            .await,
            0
        );
        let mut con = Script::typing(&["", "y", "482913"]); // Enter picks the first
        assert_eq!(
            run(
                &opts(server.port),
                dir.path(),
                &ring(),
                &mut con,
                &finder(boards)
            )
            .await,
            0
        );
    }

    #[tokio::test]
    async fn no_encryption_means_no_pairing() {
        // Something answers on the port but it is not TLS; and nothing answers at all.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            loop {
                let (mut s, _) = l.accept().await.unwrap();
                let _ = s.write_all(b"HTTP/1.1 400 plain\r\n\r\n").await;
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let keys = ring();
        let mut con = Script::typing(&["y", "y", "482913"]);
        assert_eq!(
            run(
                &opts(port),
                dir.path(),
                &keys,
                &mut con,
                &finder(vec![found(port, "Bureau")])
            )
            .await,
            1
        );
        assert!(
            con.output().contains("not pairing without encryption"),
            "{}",
            con.output()
        );
        assert_eq!(
            con.asked.len(),
            1,
            "no fingerprint to compare: only the board's choice was asked"
        );
        assert!(keys.get("board-token").unwrap().is_none());
        let dead = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut con = Script::typing(&["y"]);
        assert_eq!(
            run(
                &opts(dead),
                dir.path(),
                &keys,
                &mut con,
                &finder(vec![found(dead, "Bureau")])
            )
            .await,
            1
        );
    }

    #[tokio::test]
    async fn the_address_given_on_the_command_line_skips_the_search() {
        let (server, _) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let mut o = opts(server.port);
        o.host = Some("127.0.0.1");
        o.name = Some("Desk PC");
        let never = || -> BoxFuture<'static, Vec<Found>> { panic!("must not look for boards") };
        let mut con = Script::typing(&["y", "482913"]);
        assert_eq!(
            run(&o, dir.path(), &ring(), &mut con, &never).await,
            0,
            "{}",
            con.output()
        );
        assert!(!con.output().contains("looking for boards"));
    }

    #[tokio::test]
    async fn notes_say_what_to_put_in_config_toml() {
        let (server, _) = board("test").await;
        let dir = tempfile::tempdir().unwrap();
        let mut o = opts(1); // config says another port...
        o.cfg_host = "other.local"; // ...and another host
        let mut con = Script::typing(&["y", "y", "482913"]);
        let find = finder(vec![found(server.port, "Bureau")]);
        assert_eq!(
            run(&o, dir.path(), &ring(), &mut con, &find).await,
            0,
            "{}",
            con.output()
        );
        let out = con.output();
        assert!(
            out.contains(&format!(
                "set [board] tls_port = {} in config.toml",
                server.port
            )),
            "{out}"
        );
        assert!(
            out.contains("config.toml says host = \"other.local\" but this board is bureau.local"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn one_board_found_by_mdns_still_needs_a_yes_before_anything_is_dialled() {
        let (server, seen) = board("test").await;
        for answer in ["", "n", "no", "maybe"] {
            let dir = tempfile::tempdir().unwrap();
            let keys = ring();
            let mut con = Script::typing(&[answer, "y", "482913"]);
            let find = finder(vec![found(server.port, "Bureau")]);
            assert_eq!(
                run(&opts(server.port), dir.path(), &keys, &mut con, &find).await,
                1,
                "{answer:?}"
            );
            let out = con.output();
            assert_eq!(con.asked[0], "Found Bureau at 127.0.0.1. Use it? [y/N] ");
            assert_eq!(con.asked.len(), 1, "no fingerprint, no code asked");
            assert!(!out.contains("fingerprint here"), "{out}");
            assert!(keys.get("board-token").unwrap().is_none());
        }
        assert!(seen.lock().unwrap().is_empty(), "nothing was sent");
    }
}
