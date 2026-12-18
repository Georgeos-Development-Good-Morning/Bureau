//! Shared by the mock board's tests: where the example messages are.

#![allow(dead_code)] // each test binary uses part of this

use std::path::{Path, PathBuf};

pub fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/fixtures")
}

/// `(type/name, path)` of every example message, sorted.
pub fn files() -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    for dir in std::fs::read_dir(fixtures_dir()).unwrap().flatten() {
        let kind = dir.file_name().to_string_lossy().into_owned();
        if !dir.path().is_dir() || kind == "tls" || kind == "board" {
            continue; // tls: certificates, not messages; board: what the board sends
        }
        for f in std::fs::read_dir(dir.path()).unwrap().flatten() {
            let path = f.path();
            if path.extension().is_some_and(|e| e == "json") {
                let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
                out.push((format!("{kind}/{stem}"), path));
            }
        }
    }
    out.sort();
    out
}

/// `(type/name, path)` of every example message the board sends (`protocol/fixtures/board/`), sorted.
pub fn board_files() -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    for dir in std::fs::read_dir(fixtures_dir().join("board"))
        .unwrap()
        .flatten()
    {
        let kind = dir.file_name().to_string_lossy().into_owned();
        for f in std::fs::read_dir(dir.path()).unwrap().flatten() {
            let path = f.path();
            if path.extension().is_some_and(|e| e == "json") {
                let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
                out.push((format!("{kind}/{stem}"), path));
            }
        }
    }
    out.sort();
    out
}

/// Examples of what the board tolerates but a companion must not send: the mock board flags them.
pub const TOLERATED: &[(&str, &str)] = &[
    ("lights/all-seventeen", "at most 16 entries"),
    ("lights/all-bad-id", "the board drops"),
];
