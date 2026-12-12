//! ADR 0003 / AGENTS.md: "nothing else may relax a TLS context", and the board is never reached
//! over anything but the pinned connection. This is an allow-list, not a tripwire: it counts, in
//! every Rust source of the workspace (`src/` with its `tests/` folders, `examples/`, `tests/`,
//! `build.rs`; test code included), every word that builds or configures a TLS context or a
//! network client (including the shared builder `build_client` and its alias `HttpClient`, which
//! are how the code outside `github_http.rs` makes a client), and each (file, word) pair must match `ALLOWED` exactly. A word in a file that
//! is not listed, or a different count, fails the test.
//!
//! Words are counted anywhere in the text (comments and tests too, no cut at the first
//! `#[cfg(test)]`), so code after a test module, in a `tests/` folder or in `build.rs` is
//! covered, and so are spellings that avoid a method call (`ClientConfig::dangerous(&mut c)`).
//! This file is the only one not scanned: it has to spell the words out.
//!
//! What to do when this test fails:
//!  * a word you did not mean to add: remove it; the TLS or HTTP client you are using is not
//!    the one that is allowed for that job (the board: `tls.rs`/`link.rs`/`boardhttp.rs`; any
//!    other host: a client of its own in `bureau-runtime`, made with `github_http::build_client`);
//!  * a new client on purpose (for example the self-update download of task C14): add one row to
//!    `ALLOWED` with the file and every word it uses with its exact count, with a comment saying
//!    which host it talks to, why that host is not the board, and what it trusts. The review of
//!    that row is the point of this test.
//!
//! The board's certificate is read unverified in one place only (`peek.rs`, called from
//! `bureau pair` in `pair.rs`, before anything is sent).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// This file, which spells the words out: relative to `crates/`.
const SELF: &str = "bureau-core/tests/unverified_tls_only_in_peek.rs";

/// Words that build or relax a TLS context, pick its trust roots, or open a connection to a
/// host. Substrings, counted anywhere in the text.
const WORDS: &[&str] = &[
    "ClientConfig",
    "ServerCertVerifier",
    "dangerous",
    "TlsConnector",
    "Client::builder",
    "reqwest::Client",
    "ClientBuilder",
    // The shared builder and the alias of the type it returns (`bureau-runtime/src/github_http.rs`):
    // anyone who imports them holds a client that reaches any host, so they are counted too.
    "build_client",
    "build_pinned_client",
    "HttpClient",
    "Client::new",
    // A default client of a known type trusts the OS roots and follows any redirect: counted
    // wherever it is spelled, for the plain type, the alias and the builder.
    "Client::default",
    "HttpClient::default",
    "ClientBuilder::default",
    "reqwest::get",
    "reqwest::{",
    // A glob import brings `Client`, `ClientBuilder` and the rest in without naming them, so
    // the words above never see them: the glob itself is the word.
    "reqwest::*",
    "reqwest::blocking",
    "rustls::*",
    "rustls::client::*",
    "rustls::client::danger::*",
    "tokio_rustls::*",
    "tokio_tungstenite::*",
    "connect_async",
    "client_async",
    "with_root_certificates",
    "use_preconfigured_tls",
    "platform_verifier",
    "tls_certs_",
    "add_root_certificate",
    "tls_backend_",
    "danger_accept",
    "ws://",
    "Connector::Plain",
    "https_only(false)",
    "peek_certificate",
    // The settings that keep the board's client and the services' clients where they are (no
    // proxy, https only, the redirect policy), counted exactly so that removing or changing one
    // fails a test: `.no_proxy()` and `https_only(true)` of `boardhttp.rs`, `Policy::none()` of
    // `web_http.rs`. `Policy::` alone would also count the unrelated `feed::Policy::new`, so the
    // redirect policy's constructors are named.
    "no_proxy",
    "https_only(true)",
    "Policy::none(",
    "Policy::limited(",
    "Policy::custom(",
    "Policy::default(",
    ".redirect(",
    // A crate renamed so that the words above are not written: `use reqwest as r;`.
    "reqwest as",
    "extern crate",
    // Other builder knobs that change what a client trusts, logs or connects to.
    "tls_sslkeylogfile",
    "KeyLogFile",
    "key_log",
    "connector_layer",
    "dns_resolver",
    ".resolve(",
    ".resolve_to_addrs(",
    ".proxy(",
    "use_native_tls",
];

/// (file relative to `crates/`, [(word, exact count)]). A file not here may use none of `WORDS`.
const ALLOWED: &[(&str, &[(&str, usize)])] = &[
    // The pinned verifier (`PinnedVerifier`): the one `ServerCertVerifier` that verifies fully
    // against the saved certificate and the fixed name, and the one `ClientConfig` (with its
    // `dangerous()`, rustls's name for "custom verifier") every connection to the board uses.
    (
        "bureau-core/src/tls.rs",
        &[
            ("ClientConfig", 3),
            ("ServerCertVerifier", 4),
            ("dangerous", 2),
        ],
    ),
    // The unverified read of the board's certificate at pairing: nothing is sent over it. Its
    // own tests call `peek_certificate` too.
    (
        "bureau-core/src/peek.rs",
        &[
            ("ClientConfig", 2),
            ("ServerCertVerifier", 2),
            ("TlsConnector", 2),
            ("dangerous", 1),
            ("peek_certificate", 7),
        ],
    ),
    // Not TLS: the test reads Tauri's `dangerousDisableAssetCspModification` key to check it is
    // not set (the page's CSP must stay on).
    ("../app/src-tauri/tests/web_page.rs", &[("dangerous", 1)]),
    // The board's websocket: TCP, then `TlsConnector` with `tls::client_config(pin)`, then
    // tungstenite over that stream (`client_async`, never `connect_async`, so never plaintext).
    (
        "bureau-core/src/link.rs",
        &[("TlsConnector", 2), ("client_async", 1)],
    ),
    // The board's HTTPS calls (updates, diag): reqwest with `use_preconfigured_tls` of the pinned
    // config, the board's address resolved for the fixed name, no proxy, `https_only(true)`.
    (
        "bureau-core/src/boardhttp.rs",
        &[
            ("Client::builder", 1),
            ("reqwest::{", 1),
            ("use_preconfigured_tls", 1),
            ("no_proxy", 1),
            ("https_only(true)", 1),
            ("Policy::none(", 1),
            (".redirect(", 1),
            (".resolve_to_addrs(", 1),
        ],
    ),
    // GitHub (releases), never the board: reqwest with the system's roots, which is right for a
    // public host; redirects only to GitHub's hosts. It carries no board token. A client that
    // can't be built is an error: there is no `Client::new()` fallback (that word is counted
    // everywhere and allowed nowhere).
    // `HttpClient` (the alias) and `build_client` (the builder) are defined here for
    // `web_http.rs` and `uptime_http.rs`.
    (
        "bureau-runtime/src/github_http.rs",
        &[
            ("Client::builder", 1),
            ("reqwest::Client", 7),
            ("ClientBuilder", 1),
            ("build_client", 4),
            ("build_pinned_client", 1),
            ("HttpClient", 1),
            // `build_pinned_client`: no proxy (a proxy would look the name up itself), no
            // redirect followed, the addresses fixed to those the caller checked.
            ("no_proxy", 1),
            ("Policy::none(", 1),
            ("Policy::custom(", 2),
            (".redirect(", 1),
            (".resolve_to_addrs(", 1),
        ],
    ),
    // The shared builder (`build_client`) and the alias of its type (`HttpClient`) are counted in
    // every file, so a new client made through them is as visible as one made with reqwest.
    // The Transit app, STM and GitHub's API (`web_http.rs`, never the board): no client of its
    // own; it takes `github_http::build_client` (the builder that can't fall back to a default
    // client) with `Policy::none()`: the system's roots and proxy, TLS verified, no redirect
    // followed (the key is in a header). Its addresses are fixed to the services' hosts
    // (`HttpWeb::permitted`) and it carries no board token.
    (
        "bureau-runtime/src/web_http.rs",
        &[("build_client", 3), ("HttpClient", 4), ("Policy::none(", 1)],
    ),
    // The calendar feeds of `[countdowns] urls` (`calendar_http.rs`, never the board): the shared
    // `build_client` (system roots and proxy, TLS verified, no fallback client) with its own
    // redirect policy (`Policy::custom`: five hops at most, http(s) only, never from https down
    // to http), for the addresses the person copied from their calendar (any host, by design).
    // It sends no key and no token.
    (
        "bureau-runtime/src/calendar_http.rs",
        &[
            ("build_client", 2),
            ("HttpClient", 2),
            ("Policy::custom(", 1),
        ],
    ),
    // The website checks (`uptime_http.rs`, never the board): `build_pinned_client`, one client per
    // hop, for the user's own `[[sites]]` urls (any host, by design: they are what the person
    // asked to watch). Redirects are followed by hand, each hop judged by the addresses it
    // resolves to, and the connection goes only to those addresses. It sends no key and no token.
    (
        "bureau-runtime/src/uptime_http.rs",
        &[("build_pinned_client", 4)],
    ),
    // The builder and the alias are defined here (and used by its own tests).
    // `bureau pair`: the one caller of `peek_certificate` (a call and its `use`).
    ("bureau-cli/src/pair.rs", &[("peek_certificate", 2)]),
    // The pairing test pairs with the mock board on 127.0.0.1 the way `bureau pair` does:
    // one `use` and two calls (the helper `paired` and the fingerprint test). Test only, loopback.
    (
        "bureau-cli/tests/mock_pair_update.rs",
        &[("peek_certificate", 3)],
    ),
    // Test-only fakes, on loopback against test servers, not shipped:
    // a TLS client built from `tls::client_config`, to prove the verifier's verdicts.
    (
        "bureau-core/tests/tls_board_identities.rs",
        &[("TlsConnector", 3)],
    ),
    // a websocket client over an in-memory stream, to read what tungstenite logs.
    (
        "bureau-core/tests/token_not_logged.rs",
        &[("client_async", 1), ("ws://", 1)],
    ),
    // The mock board's own session tests (`bureau-mock-board`, never shipped): a plaintext
    // websocket client to the mock on 127.0.0.1 (a port the test just bound), to check the
    // board's side of the conversation without TLS. It is not a companion, carries no real token
    // and trusts nothing: there is nothing to pin. (TLS is covered by the end-to-end tests.)
    (
        "bureau-mock-board/tests/session.rs",
        &[("connect_async", 1), ("ws://", 2)],
    ),
    // The same for what the mock board sends, against the board's example messages: plain
    // `ws://` to an in-process mock board on loopback, no TLS context.
    (
        "bureau-mock-board/tests/board_fixtures.rs",
        &[("connect_async", 1), ("ws://", 1)],
    ),
    // The secrets audit (task D9), test only, not shipped, loopback only: the program's own
    // `build_client` and `HttpClient` (the services' door, rerouted to a loopback server at the
    // last step), and a websocket client over an in-memory stream to a fake board.
    (
        "bureau-runtime/src/secrets_audit.rs",
        &[
            ("HttpClient", 2),
            ("build_client", 2),
            ("client_async", 1),
            ("ws://", 1),
            ("Policy::none(", 1),
        ],
    ),
    // Test only: starts the board's client with a proxy in the environment to prove it is ignored.
    (
        "bureau-core/tests/boardhttp_ignores_proxy.rs",
        &[("no_proxy", 1)],
    ),
];

// `webpki-root-certs` and `rustls-native-certs` are in Cargo.lock on purpose (the platform
// verifier of rustls that the services' clients use, with the OS roots), so they are not here.
const LOCK_FORBIDDEN: &[&str] = &[
    "native-tls",
    "openssl",
    "openssl-sys",
    "webpki-roots",
    "hyper-tls",
    "ureq",
    "curl",
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every scanned source as (path relative to `crates/`, text).
fn workspace_sources() -> Vec<(String, String)> {
    let crates = bureau_core::manifest_dir!().join("..");
    let mut files = Vec::new();
    let mut krates: Vec<_> = std::fs::read_dir(&crates)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    krates.sort();
    for krate in krates {
        for part in ["src", "examples", "tests", "benches"] {
            if krate.join(part).is_dir() {
                sources(&krate.join(part), &mut files);
            }
        }
        if krate.join("build.rs").is_file() {
            files.push(krate.join("build.rs"));
        }
    }
    // The tray app (`companion-rs/app/src-tauri`) is not under `crates/` but is just as much the
    // companion: it opens connections and reads secrets.
    let tauri = crates.join("..").join("app").join("src-tauri");
    for part in ["src", "tests"] {
        if tauri.join(part).is_dir() {
            sources(&tauri.join(part), &mut files);
        }
    }
    if tauri.join("build.rs").is_file() {
        files.push(tauri.join("build.rs"));
    }
    files
        .into_iter()
        .map(|p| {
            let rel = p
                .strip_prefix(&crates)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&p).unwrap();
            (rel, text)
        })
        .filter(|(rel, _)| rel != SELF)
        .collect()
}

/// How many times each word occurs in `text`; words that don't occur are left out.
fn count_words(text: &str) -> BTreeMap<&'static str, usize> {
    WORDS
        .iter()
        .filter_map(|w| {
            let n = text.matches(w).count();
            (n > 0).then_some((*w, n))
        })
        .collect()
}

/// What is wrong with `files` against `allowed`: one line per problem.
fn problems(files: &[(String, String)], allowed: &[(&str, &[(&str, usize)])]) -> Vec<String> {
    let mut out = Vec::new();
    for (file, text) in files {
        let found = count_words(text);
        let ok: BTreeMap<&str, usize> = allowed
            .iter()
            .filter(|(f, _)| f == file)
            .flat_map(|(_, words)| words.iter().copied())
            .collect();
        for (word, n) in &found {
            match ok.get(word) {
                None => out.push(format!(
                    "{file}: {n} x {word:?} and this file is not allowed to use it. A client or TLS \
                     context here needs review (ADR 0003): remove it, or add the row to ALLOWED \
                     (see the top of this test)."
                )),
                Some(m) if m != n => out.push(format!(
                    "{file}: {n} x {word:?}, allowed {m}. If the change is on purpose, review it \
                     and update the count in ALLOWED."
                )),
                Some(_) => {}
            }
        }
        for (word, m) in &ok {
            if !found.contains_key(word) {
                out.push(format!(
                    "{file}: allowed {m} x {word:?} but it has none: tighten ALLOWED."
                ));
            }
        }
    }
    for (file, _) in allowed {
        if !files.iter().any(|(f, _)| f == file) {
            out.push(format!(
                "ALLOWED names {file}, which was not scanned: renamed or removed?"
            ));
        }
    }
    out
}

#[test]
fn only_the_listed_files_build_a_tls_context_or_a_network_client() {
    let files = workspace_sources();
    assert!(
        files.len() > 30,
        "found {} sources: wrong folder?",
        files.len()
    );
    let problems = problems(&files, ALLOWED);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn the_only_caller_of_peek_certificate_is_bureau_pair() {
    let files = workspace_sources();
    for (file, text) in &files {
        let calls = text.matches("peek_certificate(").count();
        let allowed = match file.as_str() {
            "bureau-cli/src/pair.rs" => 1,
            // The mock-board end-to-end test (loopback, test only).
            "bureau-cli/tests/mock_pair_update.rs" => 2,
            // The definition and its own tests.
            "bureau-core/src/peek.rs" => calls,
            _ => 0,
        };
        assert_eq!(calls, allowed, "{file}: peek_certificate( called here");
    }
    let pair = files
        .iter()
        .find(|(f, _)| f == "bureau-cli/src/pair.rs")
        .unwrap();
    let before_tests = pair.1.split("#[cfg(test)]").next().unwrap();
    assert_eq!(
        before_tests.matches("peek_certificate(").count(),
        1,
        "pair.rs calls it once, outside its tests"
    );
}

#[test]
fn the_lock_file_has_no_second_tls_stack_or_bundled_roots() {
    let lock = std::fs::read_to_string(bureau_core::manifest_dir!().join("../../Cargo.lock"))
        .expect("Cargo.lock is committed");
    let found = forbidden_in(&lock);
    assert!(
        found.is_empty(),
        "Cargo.lock has {found:?}: a TLS stack, HTTP client or trust store other than the pinned \
         rustls one. ADR 0003."
    );
}

/// The packages of `lock` that are on the deny list.
fn forbidden_in(lock: &str) -> Vec<&'static str> {
    LOCK_FORBIDDEN
        .iter()
        .copied()
        .filter(|name| {
            let line = format!("name = \"{name}\"");
            lock.lines().any(|l| l.trim_end() == line)
        })
        .collect()
}

// ---- the control: the scan must catch each way round it --------------------------------------

fn flagged(text: &str, word: &str) {
    let files = vec![("bureau-core/src/new.rs".to_string(), text.to_string())];
    let p = problems(&files, &[]);
    assert!(
        count_words(text).contains_key(word) && p.iter().any(|l| l.contains(word)),
        "{text:?} should be flagged for {word:?}: {p:?}"
    );
}

#[test]
fn the_scan_catches_each_kind_of_evasion() {
    // The method-call form of `dangerous`, which a search for ".dangerous()" misses.
    flagged("let c = ClientConfig::dangerous(&mut c);", "dangerous");
    flagged("rustls::ClientConfig::builder().dangerous()", "dangerous");
    // A verifier implemented under a path, with generics or an alias.
    flagged(
        "impl danger::ServerCertVerifier for Anything {}",
        "ServerCertVerifier",
    );
    flagged(
        "impl<T> rustls::client::danger::ServerCertVerifier for W<T> {}",
        "ServerCertVerifier",
    );
    flagged(
        "use rustls::client::danger::ServerCertVerifier as V;",
        "ServerCertVerifier",
    );
    // A default client, which trusts the OS roots.
    flagged("let c = reqwest::Client::new();", "reqwest::Client");
    // The fallback that github_http.rs used to have: a default client, from a `use`d name too.
    flagged("let c = Client::new();", "Client::new");
    // The shared builder and its alias: a client made through them, from any file, is counted.
    flagged("let c = build_client(Policy::none())?;", "build_client");
    flagged(
        "use crate::github_http::{HttpClient, build_client};",
        "HttpClient",
    );
    flagged(
        "use crate::github_http::build_client as mk;",
        "build_client",
    );
    flagged("struct S { c: HttpClient }", "HttpClient");
    flagged("let b: reqwest::ClientBuilder = make();", "ClientBuilder");
    flagged("use reqwest::{Client as C, Url};", "reqwest::{");
    flagged("let r = reqwest::get(url).await;", "reqwest::get");
    // Connections that are not the pinned one.
    flagged(
        "tokio_tungstenite::connect_async(\"ws://board\").await",
        "connect_async",
    );
    flagged("let u = \"ws://192.168.1.27/ws\";", "ws://");
    flagged("Some(Connector::Plain)", "Connector::Plain");
    flagged("b.https_only(false)", "https_only(false)");
    // Trust roots chosen by a client builder.
    flagged("b.add_root_certificate(cert)", "add_root_certificate");
    flagged("b.tls_certs_merge(certs)", "tls_certs_");
    flagged("b.tls_backend_native()", "tls_backend_");
    flagged("b.danger_accept_invalid_certs(true)", "danger_accept");
    flagged(
        "tls.with_root_certificates(roots)",
        "with_root_certificates",
    );
    flagged(
        "ClientConfig::with_platform_verifier()",
        "platform_verifier",
    );
    // The pinned config handed to a client builder, from anywhere else.
    flagged(
        "b.use_preconfigured_tls((*config).clone())",
        "use_preconfigured_tls",
    );
    // A default client of a known type, which `Client::new` and `builder` searches miss.
    flagged("let c = Client::default();", "Client::default");
    flagged("let c = reqwest::Client::default();", "Client::default");
    flagged("let c = HttpClient::default();", "HttpClient::default");
    flagged(
        "let b = reqwest::ClientBuilder::default();",
        "ClientBuilder::default",
    );
    // Glob imports: nothing in the text names `Client`, `ClientConfig` or `ServerCertVerifier`.
    flagged("use reqwest::*;", "reqwest::*");
    flagged("use reqwest::{self, *};", "reqwest::{");
    flagged("use reqwest::blocking::Client as C;", "reqwest::blocking");
    flagged("use rustls::*;", "rustls::*");
    flagged("use rustls::client::*;", "rustls::client::*");
    flagged(
        "use rustls::client::danger::*;",
        "rustls::client::danger::*",
    );
    flagged("use rustls::{ClientConfig, RootCertStore};", "ClientConfig");
    flagged("use tokio_rustls::*;", "tokio_rustls::*");
    flagged("use tokio_tungstenite::*;", "tokio_tungstenite::*");
    // A call to the unverified read from anywhere.
    flagged(
        "let der = peek_certificate(host, port, t).await;",
        "peek_certificate",
    );
}

#[test]
fn code_after_a_test_module_and_in_other_places_is_still_counted() {
    let after_tests = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n\nfn later() { let _ = reqwest::Client::new(); }\n";
    assert_eq!(count_words(after_tests).get("reqwest::Client"), Some(&1));
    let nested =
        "#[cfg(test)]\nmod tests {\n    fn t() { b.danger_accept_invalid_hostnames(true); }\n}\n";
    assert_eq!(count_words(nested).get("danger_accept"), Some(&1));
    // A count that differs from the allowed one, and a file that isn't listed at all.
    let files = vec![(
        "a/src/x.rs".to_string(),
        "ClientConfig ClientConfig".to_string(),
    )];
    let p = problems(&files, &[("a/src/x.rs", &[("ClientConfig", 1)])]);
    assert!(
        p.iter()
            .any(|l| l.contains("2 x") && l.contains("allowed 1")),
        "{p:?}"
    );
    let p = problems(&files, &[]);
    assert!(p.iter().any(|l| l.contains("not allowed")), "{p:?}");
    let p = problems(&files, &[("a/src/x.rs", &[("ClientConfig", 2)])]);
    assert!(p.is_empty(), "{p:?}");
    let p = problems(&files, &[("a/src/y.rs", &[("ClientConfig", 1)])]);
    assert!(p.iter().any(|l| l.contains("not scanned")), "{p:?}");
}

#[test]
fn a_new_use_of_the_shared_client_builder_fails_until_it_is_listed() {
    let uses = "use crate::github_http::{HttpClient, build_client};
fn f() { let _ = build_client(p); }
";
    let files = vec![("bureau-cli/src/new_feed.rs".to_string(), uses.to_string())];
    // An unlisted file that imports the builder is refused, for each word.
    let p = problems(&files, &[]);
    assert!(p.iter().any(|l| l.contains("build_client")), "{p:?}");
    assert!(p.iter().any(|l| l.contains("HttpClient")), "{p:?}");
    // Listed with the exact counts, it passes; one more use does not.
    let row = [(
        "bureau-cli/src/new_feed.rs",
        &[("build_client", 2usize), ("HttpClient", 1usize)][..],
    )];
    assert!(problems(&files, &row).is_empty());
    let more = vec![(
        "bureau-cli/src/new_feed.rs".to_string(),
        format!("{uses}fn g() {{ let _ = build_client(q); }}"),
    )];
    let p = problems(&more, &row);
    assert!(
        p.iter()
            .any(|l| l.contains("3 x") && l.contains("allowed 2")),
        "{p:?}"
    );
}

#[test]
fn the_scan_reads_every_kind_of_folder() {
    let files = workspace_sources();
    let has = |part: &str| files.iter().any(|(f, _)| f.contains(part));
    assert!(has("bureau-core/src/tls.rs"));
    assert!(has("bureau-cli/build.rs"), "build.rs files are scanned");
    assert!(has("bureau-core/tests/"), "integration tests are scanned");
    assert!(!files.iter().any(|(f, _)| f == SELF));
}

#[test]
fn the_scan_catches_each_setting_that_must_stay_and_each_knob() {
    // A setting that is removed or changed in the real file fails, not just a new word.
    let files = workspace_sources();
    let mutated = |file: &str, from: &str, to: &str| {
        let changed: Vec<(String, String)> = files
            .iter()
            .filter(|(f, _)| f == file)
            .map(|(f, t)| {
                assert!(t.contains(from), "{file} has no {from:?}");
                (f.clone(), t.replacen(from, to, 1))
            })
            .collect();
        problems(&changed, ALLOWED)
            .into_iter()
            .filter(|l| l.starts_with(file))
            .collect::<Vec<_>>()
    };
    for (file, from, to) in [
        ("bureau-core/src/boardhttp.rs", ".no_proxy()", ""),
        ("bureau-core/src/boardhttp.rs", ".https_only(true)", ""),
        (
            "bureau-core/src/boardhttp.rs",
            ".https_only(true)",
            ".https_only(false)",
        ),
        (
            "bureau-core/src/boardhttp.rs",
            ".redirect(Policy::none())",
            "",
        ),
        (
            "bureau-core/src/boardhttp.rs",
            "Policy::none()",
            "Policy::limited(9)",
        ),
        (
            "bureau-runtime/src/web_http.rs",
            "Policy::none()",
            "Policy::limited(3)",
        ),
        (
            "bureau-runtime/src/web_http.rs",
            "Policy::none()",
            "Policy::default()",
        ),
        ("bureau-runtime/src/github_http.rs", ".no_proxy()", ""),
    ] {
        assert!(
            !mutated(file, from, to).is_empty(),
            "{file}: {from:?} -> {to:?} should fail the scan"
        );
    }
    // The unchanged files are fine (the control of the control).
    assert!(mutated("bureau-core/src/boardhttp.rs", ".no_proxy()", ".no_proxy()").is_empty());

    for (text, word) in [
        ("use reqwest as r;", "reqwest as"),
        ("extern crate reqwest as r;", "extern crate"),
        ("b.tls_sslkeylogfile(true)", "tls_sslkeylogfile"),
        ("let l = rustls::KeyLogFile::new();", "KeyLogFile"),
        ("cfg.key_log = Arc::new(x);", "key_log"),
        ("b.connector_layer(layer)", "connector_layer"),
        ("b.dns_resolver(r)", "dns_resolver"),
        ("b.resolve(\"host\", addr)", ".resolve("),
        ("b.resolve_to_addrs(\"host\", &a)", ".resolve_to_addrs("),
        ("b.proxy(p)", ".proxy("),
        ("b.use_native_tls()", "use_native_tls"),
        ("b.no_proxy()", "no_proxy"),
        ("b.https_only(true)", "https_only(true)"),
        ("b.redirect(p)", ".redirect("),
        ("Policy::none()", "Policy::none("),
        ("Policy::limited(3)", "Policy::limited("),
        ("Policy::custom(f)", "Policy::custom("),
        ("Policy::default()", "Policy::default("),
        (
            "let c = build_pinned_client(None, &[])?;",
            "build_pinned_client",
        ),
    ] {
        flagged(text, word);
    }
}

#[test]
fn the_lock_deny_list_catches_each_name_and_only_the_name() {
    for name in LOCK_FORBIDDEN {
        let lock = format!("[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n");
        assert_eq!(forbidden_in(&lock), vec![*name], "{name}");
    }
    // A longer name that merely starts with a forbidden one is not it.
    let lock = "[[package]]\nname = \"curl-sys-not\"\nversion = \"1\"\n[[package]]\nname = \"openssl-probe\"\n";
    assert!(forbidden_in(lock).is_empty());
    for name in ["hyper-tls", "ureq", "curl"] {
        assert!(LOCK_FORBIDDEN.contains(&name), "{name}");
    }
}
