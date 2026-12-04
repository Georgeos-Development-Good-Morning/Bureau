//! ADR 0003 / AGENTS.md: "nothing else may relax a TLS context". The one place a certificate is
//! read without being trusted is `peek.rs` (at pairing, before anything is sent); the one place a
//! custom verifier is built is `tls.rs` (it verifies fully against the pin). This scans every
//! crate's sources for the words that mean "accept more than you were told to trust".

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name != "target" && name != "tests" {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn workspace_sources() -> Vec<PathBuf> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut all = Vec::new();
    for krate in std::fs::read_dir(crates).unwrap() {
        let krate = krate.unwrap().path();
        for part in ["src", "examples"] {
            if krate.join(part).is_dir() {
                sources(&krate.join(part), &mut all);
            }
        }
    }
    all
}

/// Words that relax a TLS context, with the number of uses each allowed file may have.
const RELAXING: &[&str] = &[
    ".dangerous()",
    "impl ServerCertVerifier for",
    "danger_accept_invalid_certs",
    "danger_accept_invalid_hostnames",
    "dangerous_configuration",
    "DangerousClientConfig",
    "NoCertificateVerification",
    "tls_danger",
];

fn allowed(file: &str, word: &str) -> usize {
    match (file, word) {
        ("tls.rs", ".dangerous()" | "impl ServerCertVerifier for") => 1,
        ("peek.rs", ".dangerous()" | "impl ServerCertVerifier for") => 1,
        _ => 0,
    }
}

#[test]
fn only_tls_rs_and_peek_rs_build_a_certificate_verifier() {
    let files = workspace_sources();
    assert!(
        files.len() > 20,
        "found {} sources: wrong folder?",
        files.len()
    );
    let mut problems = Vec::new();
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let in_core = path
            .to_string_lossy()
            .replace('\\', "/")
            .contains("/bureau-core/src/");
        let text = std::fs::read_to_string(&path).unwrap();
        // The test modules at the bottom of tls.rs and peek.rs mention the words in prose; count
        // only what comes before them.
        let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
        for word in RELAXING {
            let found = code.matches(word).count();
            let ok = if in_core { allowed(&name, word) } else { 0 };
            if found != ok {
                problems.push(format!(
                    "{}: {found} x {word:?}, allowed {ok}",
                    path.display()
                ));
            }
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn the_scan_would_notice_a_second_verifier() {
    // The control: the same count over text that has one extra use.
    let tls =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/tls.rs")).unwrap();
    let code = tls.split("#[cfg(test)]\nmod tests {").next().unwrap();
    assert_eq!(code.matches(".dangerous()").count(), 1);
    let with_extra = format!("{code}\n// x.dangerous().with_custom_certificate_verifier(v)");
    assert_eq!(with_extra.matches(".dangerous()").count(), 2);
}
