//! `bureau screenshot` and `bureau perf` against the mock board's debug pages, as separate
//! processes over the pinned TLS connection. (debug.rs tests the same code against in-process
//! fakes; this is the real binary, the real pinned client and a board that answers as PROTOCOL.md
//! says the board does.)

mod common;

use std::path::Path;
use std::process::{Command, Output};

use common::start_mock;

/// A config folder pinned to the mock's certificate, pointing at its port.
fn config_for(tmp: &Path, port: u16, tls_dir: &Path) -> std::path::PathBuf {
    let config_dir = tmp.join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::copy(tls_dir.join("board.crt"), config_dir.join("board-cert.pem")).unwrap();
    std::fs::write(
        config_dir.join("config.toml"),
        format!("[board]\nhost = \"127.0.0.1\"\ntls_port = {port}\n"),
    )
    .unwrap();
    config_dir
}

fn bureau(config_dir: &Path, token: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bureau"))
        .args(args)
        .env("BUREAU_CONFIG_DIR", config_dir)
        .env("BUREAU_TOKEN", token)
        .output()
        .unwrap()
}

fn said(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn screenshot_and_perf_work_against_a_board_with_debug_pages_on() {
    let tmp = tempfile::tempdir().unwrap();
    let mock = start_mock(tmp.path(), false, &["--token", "dev", "--debug-pages"]);
    let config_dir = config_for(tmp.path(), mock.port, &mock.tls_dir);

    let png = tmp.path().join("screen.png");
    let out = bureau(&config_dir, "dev", &["screenshot", png.to_str().unwrap()]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(said(&out).contains("saved"), "{}", said(&out));
    let img = image::open(&png).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (800, 480));
    // the mock paints three bands: red, green, blue (RGB565 expanded to 8 bits)
    let (r, g, b) = (
        img.get_pixel(10, 5).0,
        img.get_pixel(400, 240).0,
        img.get_pixel(790, 475).0,
    );
    assert!(
        r[0] > 240 && r[1] < 8 && r[2] < 8,
        "left band is red: {r:?}"
    );
    assert!(
        g[1] > 240 && g[0] < 8 && g[2] < 8,
        "middle band is green: {g:?}"
    );
    assert!(
        b[2] > 240 && b[0] < 8 && b[1] < 8,
        "right band is blue: {b:?}"
    );

    // a name that is not .png keeps the board's own BMP
    let bmp = tmp.path().join("screen.bmp");
    let out = bureau(&config_dir, "dev", &["screenshot", bmp.to_str().unwrap()]);
    assert!(out.status.success(), "{}", said(&out));
    let bytes = std::fs::read(&bmp).unwrap();
    assert_eq!((&bytes[..2], bytes.len()), (&b"BM"[..], 66 + 800 * 480 * 2));

    let out = bureau(&config_dir, "dev", &["perf", "--json"]);
    assert!(out.status.success(), "{}", said(&out));
    let perf: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(perf["frames"]["fps"].is_number(), "{perf}");
    assert!(perf["touch"]["count"].is_number(), "{perf}");
    assert!(perf["heap"]["internal_free"].is_number(), "{perf}");
    let out = bureau(&config_dir, "dev", &["perf"]);
    assert!(out.status.success(), "{}", said(&out));
    assert!(!said(&out).contains("dev\n"), "the token is never printed");
}

#[test]
fn a_board_with_debug_pages_off_or_another_token_says_no() {
    let tmp = tempfile::tempdir().unwrap();
    let off = start_mock(tmp.path(), false, &["--token", "dev"]);
    let config_dir = config_for(tmp.path(), off.port, &off.tls_dir);
    let png = tmp.path().join("never.png");
    let out = bureau(&config_dir, "dev", &["screenshot", png.to_str().unwrap()]);
    assert!(!out.status.success());
    let said_off = said(&out);
    assert!(
        said_off.contains("403") && said_off.contains("Debug pages"),
        "{said_off}"
    );
    assert!(!png.exists(), "nothing is written for a refusal");
    drop(off);

    let tmp = tempfile::tempdir().unwrap();
    let on = start_mock(tmp.path(), false, &["--token", "dev", "--debug-pages"]);
    let config_dir = config_for(tmp.path(), on.port, &on.tls_dir);
    let out = bureau(&config_dir, "not-the-token", &["perf"]);
    assert!(!out.status.success());
    let said_bad = said(&out);
    assert!(
        said_bad.contains("401") && said_bad.contains("bad token"),
        "{said_bad}"
    );
    assert!(
        !said_bad.contains("not-the-token"),
        "the token is never printed"
    );
}
