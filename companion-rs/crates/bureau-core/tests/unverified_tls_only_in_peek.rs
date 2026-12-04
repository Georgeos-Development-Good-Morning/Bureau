//! ADR 0003 / AGENTS.md: "nothing else may relax a TLS context", and the board is never reached
//! over anything but the pinned connection. This is an allow-list, not a tripwire: it counts, in
//! every Rust source of the workspace (`src/` with its `tests/` folders, `examples/`, `tests/`,
//! `build.rs`; test code included), every word that builds or configures a TLS context or a
//! network client, and each (file, word) pair must match `ALLOWED` exactly. A word in a file that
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
//!    other host: a client of its own in `bureau-cli`);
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
    "Client::new",
    "reqwest::get",
    "reqwest::{",
    "connect_async",
    "client_async",
    "with_root_certificates",
    "platform_verifier",
    "tls_certs_",
    "add_root_certificate",
    "tls_backend_",
    "danger_accept",
    "ws://",
    "Connector::Plain",
    "https_only(false)",
    "peek_certificate",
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
        &[("Client::builder", 1), ("reqwest::{", 1)],
    ),
    // GitHub (releases), never the board: reqwest with the system's roots, which is right for a
    // public host; redirects only to GitHub's hosts. It carries no board token. A client that
    // can't be built is an error: there is no `Client::new()` fallback (that word is counted
    // everywhere and allowed nowhere).
    // `reqwest::Client` is also the one alias (`HttpClient`) that `web_http.rs` names the type by.
    (
        "bureau-cli/src/github_http.rs",
        &[("Client::builder", 1), ("reqwest::Client", 5)],
    ),
    // The Transit app and STM (`bureau-cli/src/web_http.rs`, never the board) is deliberately NOT
    // listed: it names none of the words. It builds no client of its own but uses
    // `github_http::build_client` (the one builder that can't fall back to a default client) with
    // `Policy::none()`: the system's roots and proxy, TLS verified, no redirect followed (the key
    // is in a header). Its addresses are fixed to the two services' hosts (`HttpWeb::permitted`)
    // and it carries no board token. A client built there would use a word above and fail this
    // test until it is reviewed and listed.
    // `bureau pair`: the one caller of `peek_certificate` (a call and its `use`).
    ("bureau-cli/src/pair.rs", &[("peek_certificate", 2)]),
    // The parity test pairs with the Python mock board on 127.0.0.1 the way `bureau pair` does:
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
];

const LOCK_FORBIDDEN: &[&str] = &["native-tls", "openssl", "openssl-sys", "webpki-roots"];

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
        for part in ["src", "examples", "tests"] {
            if krate.join(part).is_dir() {
                sources(&krate.join(part), &mut files);
            }
        }
        if krate.join("build.rs").is_file() {
            files.push(krate.join("build.rs"));
        }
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
            // The parity test against the Python mock board (loopback, test only).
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
    for forbidden in LOCK_FORBIDDEN {
        let line = format!("name = \"{forbidden}\"");
        assert!(
            !lock.lines().any(|l| l.trim_end() == line),
            "Cargo.lock has a package {forbidden}: a TLS stack or trust store other than the pinned \
             rustls one. ADR 0003."
        );
    }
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
fn the_scan_reads_every_kind_of_folder() {
    let files = workspace_sources();
    let has = |part: &str| files.iter().any(|(f, _)| f.contains(part));
    assert!(has("bureau-core/src/tls.rs"));
    assert!(has("bureau-cli/build.rs"), "build.rs files are scanned");
    assert!(has("bureau-core/tests/"), "integration tests are scanned");
    assert!(!files.iter().any(|(f, _)| f == SELF));
}
