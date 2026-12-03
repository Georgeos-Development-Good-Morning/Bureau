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

/// Text that came over the network, safe to print or log: no control characters (no ESC
/// sequences, no CR/LF that could forge a log line), clipped to `max_bytes`.
pub fn printable(text: &str, max_bytes: usize) -> String {
    let kept: String = text.chars().filter(|c| !c.is_control()).collect();
    clip_utf8(&kept, max_bytes).to_string()
}

/// `text` with every secret of 4 bytes or more replaced by `[redacted]`.
pub fn scrub(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for s in secrets.iter().filter(|s| s.len() >= 4) {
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
    fn scrub_hides_every_secret() {
        let s = scrub("bad token abcd1234 sent abcd1234", &["abcd1234", ""]);
        assert_eq!(s, "bad token [redacted] sent [redacted]");
        assert_eq!(scrub("short", &["ab"]), "short"); // under 4 bytes: not a secret worth hiding
    }
}
