//! Small text rules shared by everything that prints or sends text.

/// The longest prefix of `text` that fits in `max_bytes` without cutting a character.
pub fn clip_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Close to Python's `str.isprintable()`: no control characters, no whitespace other than an
/// ASCII space, and none of the invisible format characters (soft hyphen, zero-width and
/// bidirectional controls, byte order mark, ...).
fn is_printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    !(c.is_control()
        || c.is_whitespace()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
        ))
}

/// Text that came over the network, safe to print or log: no control characters (no ESC
/// sequences, no CR/LF that could forge a log line), clipped to `max_bytes`.
pub fn printable(text: &str, max_bytes: usize) -> String {
    let kept: String = text.chars().filter(|c| is_printable(*c)).collect();
    clip_utf8(&kept, max_bytes).to_string()
}

/// A text file read at most `max_bytes` deep: None when it can't be read, isn't UTF-8, or is
/// bigger than that (a state file that big isn't ours; it is never read whole into memory).
pub fn read_capped(path: &std::path::Path, max_bytes: u64) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(max_bytes.saturating_add(1))
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= max_bytes).then_some(text)
}

/// `text` with every secret of 4 bytes or more replaced by `[redacted]`.
pub fn scrub(text: &str, secrets: &[&str]) -> String {
    // Longest first, so a secret that contains another is hidden whole, not left in pieces.
    let mut list: Vec<&str> = secrets.iter().copied().filter(|s| s.len() >= 4).collect();
    list.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    list.dedup();
    let mut out = text.to_string();
    for s in list {
        out = out.replace(s, "[redacted]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_whole_characters() {
        assert_eq!(clip_utf8("abc", 31), "abc");
        assert_eq!(clip_utf8("ééé", 5), "éé"); // é is 2 bytes: a third would make 6
        assert_eq!(clip_utf8("", 3), "");
    }

    #[test]
    fn printable_drops_control_characters() {
        assert_eq!(printable("ok\x1b[31m\r\nforged", 64), "ok[31mforged");
        assert_eq!(printable("0.2.8110", 4), "0.2.");
    }

    #[test]
    fn printable_follows_python_isprintable() {
        assert_eq!(printable("a\u{2028}b\u{202E}c\u{00A0}d", 64), "abcd");
        assert_eq!(
            printable("a b\tc\u{200B}d\u{FEFF}e\u{00AD}f", 64),
            "a bcdef"
        );
    }

    #[test]
    fn scrub_hides_the_longest_secret_first() {
        let s = scrub("x abcd1234 y", &["abcd", "abcd1234", "abcd"]);
        assert!(!s.contains("1234"), "{s}");
        assert_eq!(s, "x [redacted] y");
    }

    #[test]
    fn scrub_hides_every_secret() {
        let s = scrub("bad token abcd1234 sent abcd1234", &["abcd1234", ""]);
        assert_eq!(s, "bad token [redacted] sent [redacted]");
        assert_eq!(scrub("short", &["ab"]), "short"); // under 4 bytes: not a secret worth hiding
    }

    #[test]
    fn a_file_is_read_only_up_to_its_cap() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        std::fs::write(&p, "12345").unwrap();
        assert_eq!(read_capped(&p, 5).as_deref(), Some("12345"));
        assert_eq!(read_capped(&p, 4), None, "one byte over");
        assert_eq!(read_capped(&dir.path().join("none"), 5), None);
        std::fs::write(&p, [0xff, 0xfe]).unwrap();
        assert_eq!(read_capped(&p, 5), None, "not text");
    }
}
