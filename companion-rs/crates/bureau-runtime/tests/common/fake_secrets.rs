//! The made-up secrets of the secrets audit (task D9), and the search for them. Nothing here is a
//! real credential: every value is distinctive on purpose so that a match can only be a leak.
//!
//! Included, with `#[path]`, by the audit in `src/secrets_audit.rs` (which needs the crate's own
//! HTTP doors) and by `tests/secrets_never_appear.rs` (which runs the program itself).

#![allow(dead_code)] // each includer uses part of this

use bureau_core::secrets::SECRETS;

/// The fake value for the secret `name` of `bureau_core::secrets::SECRETS`. A match with no arm
/// is a secret the audit does not cover, and `every_secret_has_a_fake` fails.
pub fn fake_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "token" => "bt-Zq7Lm2Xv9KpRw4NsYh8Dc3",
        // `/`, `+`, `=` and `&` change under URL encoding.
        "stm" => "stm/Kq7+Wd2=Vx9&Lp5Tn3Hb",
        "transit" => "tr@nsit:Mv5Jb8Qe1Tz6Uo0Ra",
        "github" => "ghp_FAKEaudit7H2kLm9QxWv4RtYb6NpZc1Sd3Jf",
        "govee" => "gv-9F2e7a1c-4b3d-8e6f-A0b1-c2d3e4f5a6b7",
        _ => return None,
    })
}

/// The key inside an uptime site's address (`?key=<percent-encoded form>`), as the person would
/// have pasted it into config.toml.
pub const SITE_KEY: &str = "up/Key+7Hs2=Qw9&Zx4Lm8Nv";

/// `SITE_KEY` as written in the address.
pub fn site_key_in_url() -> String {
    percent(SITE_KEY, true)
}

/// Every secret of the audit: (what it is, its value).
pub fn all() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = SECRETS
        .iter()
        .map(|s| {
            (
                s.name.to_string(),
                fake_for(s.name).unwrap_or("").to_string(),
            )
        })
        .collect();
    out.push(("uptime site key".into(), SITE_KEY.into()));
    out
}

pub fn percent(text: &str, upper: bool) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if upper {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push_str(&format!("%{b:02x}"));
        }
    }
    out
}

fn b64(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(alphabet[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

pub const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Padded standard base64, for writing a PEM file.
pub fn base64_padded(bytes: &[u8]) -> String {
    let mut s = b64(bytes, STANDARD);
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    s
}

/// The ways `secret` may be written in a log without being the same text: itself, percent
/// encoded (either case of hex), hex, JSON-escaped, and base64 (standard and URL-safe) as it
/// comes out whatever its alignment inside a larger base64 text (a header `Basic ...`, a
/// `Bearer ...` token wrapped in more bytes), cut to the characters that don't depend on the
/// bytes around it. A form that is the same text as the secret itself is left out.
pub fn variants(secret: &str) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = vec![
        ("as is", secret.to_string()),
        ("percent-encoded", percent(secret, true)),
        ("percent-encoded (lower)", percent(secret, false)),
        ("hex", secret.bytes().map(|b| format!("{b:02x}")).collect()),
        ("HEX", secret.bytes().map(|b| format!("{b:02X}")).collect()),
        (
            "JSON-escaped",
            serde_json::to_string(secret)
                .map(|j| j[1..j.len() - 1].to_string())
                .unwrap_or_default(),
        ),
        (
            "percent-encoded twice",
            percent(&percent(secret, true), true),
        ),
    ];
    for (label, alphabet) in [("base64", STANDARD), ("base64 (URL-safe)", URL_SAFE)] {
        for shift in 0..3usize {
            let mut bytes = vec![b'x'; shift];
            bytes.extend_from_slice(secret.as_bytes());
            let text = b64(&bytes, alphabet);
            // The characters that hold bits of the filler in front are not the secret's.
            let start = (shift * 8).div_ceil(6) + usize::from(shift != 0);
            let end = text.len().saturating_sub(2);
            if end > start + 8 {
                out.push((label, text[start..end].to_string()));
            }
        }
    }
    out.retain(|(label, v)| !v.is_empty() && (*label == "as is" || v != secret));
    out
}

/// What of the audit's secrets (or a form of one) is in `text`: one line each.
pub fn leaks_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (what, value) in all() {
        if value.is_empty() {
            continue;
        }
        for (form, v) in variants(&value) {
            if text.contains(&v) {
                found.push(format!("the {what}, {form}"));
            }
        }
    }
    // The address of the site as written in config.toml, key and all.
    if text.contains(&format!("key={}", site_key_in_url())) {
        found.push("the uptime address with its key".into());
    }
    found
}
