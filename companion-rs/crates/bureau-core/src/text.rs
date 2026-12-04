//! Small text rules shared by everything that prints or sends text.

/// The host of a URL, lower case (like Python's `urlsplit(url).hostname`, but read the way a
/// check will read it: `https:///x` is the address `https://x/`); None without one.
pub fn hostname(url: &str) -> Option<String> {
    use url::{Host, Url};
    match Url::parse(url).ok()?.host()? {
        Host::Domain(name) => Some(name.to_ascii_lowercase()),
        Host::Ipv4(ip) => Some(ip.to_string()),
        Host::Ipv6(ip) => Some(ip.to_string()),
    }
    .filter(|host| !host.is_empty())
}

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

/// The most of an alert's text that `strip_html` looks at.
const HTML_LOOK_AT: usize = 8192;

/// Whether a `<` that is followed by `next` opens a tag, as HTML's tokenizer reads it: a letter
/// (`<b>`), `/` (`</b>`), `!` (`<!-- -->`) or `?`. Any other `<` is just a less-than sign
/// ("Delay < 10 min", "<<<", "a <3 b", or one at the very end).
fn opens_tag(next: Option<char>) -> bool {
    next.is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
}

/// An alert's text without its markup (net.py `strip_html`): tags dropped, entities decoded
/// after that (so escaped markup stays text), whitespace collapsed, at most `max_len`
/// characters (the last one an ellipsis when it was cut). Looks at the first 8192 characters
/// only and does work proportional to what it keeps, so a hostile alert of ten thousand `<`
/// costs nothing. Characters that print as nothing or move the cursor are dropped as well
/// (`printable`; Python leaves them).
///
/// Entities are decoded by the `html-escape` crate (the HTML 5 table of named references; a
/// numeric one that is not a character, or a control code, is left as typed). Differences from
/// Python's `html.unescape`: references without the closing semicolon are left as typed, and
/// so are the numeric ones just mentioned, where Python gives U+FFFD or Windows-1252.
///
/// A `<` opens a tag only when a tag can start there (`opens_tag`); a Python regex would drop
/// "< 10 min" up to the next `>`, which loses a sentence of an alert, so it is kept as text
/// here. This is a deliberate difference from Python (the golden file says so).
pub fn strip_html(text: &str, max_len: usize) -> String {
    if max_len == 0 {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let (mut size, mut in_tag) = (0usize, false);
    let mut word = String::new();
    let mut chars = text
        .chars()
        .take(HTML_LOOK_AT)
        .chain(std::iter::once(' '))
        .peekable();
    'scan: while let Some(c) = chars.next() {
        if in_tag {
            if c == '>' {
                in_tag = false;
            }
            continue;
        }
        let tag = c == '<' && opens_tag(chars.peek().copied());
        if tag || c.is_whitespace() {
            if !word.is_empty() {
                let plain = html_escape::decode_html_entities(&word);
                // A reference can stand for something that prints as nothing: no stray space then.
                let part = printable(
                    &plain.split_whitespace().collect::<Vec<_>>().join(" "),
                    usize::MAX,
                );
                if !part.is_empty() {
                    size += part.chars().count() + 1;
                    parts.push(part);
                    if size > max_len + 1 {
                        break 'scan;
                    }
                }
                word.clear();
            }
            in_tag = tag;
        } else {
            word.push(c);
        }
    }
    let joined = parts.join(" ");
    let cut = if joined.chars().count() <= max_len {
        joined
    } else {
        let head: String = joined.chars().take(max_len - 1).collect();
        format!("{}\u{2026}", head.trim_end())
    };
    printable(&cut, usize::MAX)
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
    fn markup_is_dropped_and_entities_decoded() {
        assert_eq!(
            strip_html("Hello <b>there</b> &amp; goodbye", 120),
            "Hello there & goodbye"
        );
        // Entities are decoded after the tags are gone: escaped markup stays text.
        assert_eq!(strip_html("a &lt;b&gt; c", 120), "a <b> c");
        assert_eq!(
            strip_html(
                "<p>Service&nbsp;perturb&eacute;\n\n sur  la ligne &#49;&#x31;</p>",
                120
            ),
            "Service perturbé sur la ligne 11"
        );
        // Numeric references that aren't characters stay as typed (Python: U+FFFD), and a control
        // code (150 is a C1 control here, Windows-1252's en dash in Python) prints as nothing.
        assert_eq!(
            strip_html("&#0; &#xD800; &#x110000; &#150;", 120),
            "&#0; &#xD800; &#x110000;"
        );
        // The HTML 5 table, not a short list.
        assert_eq!(strip_html("&oacute;&Uuml;&hearts;&frac12;", 120), "óÜ♥½");
        assert_eq!(
            strip_html("a &unknown; b & c &amp", 120),
            "a &unknown; b & c &amp"
        );
        assert_eq!(strip_html("x", 0), "");
    }

    #[test]
    fn long_text_is_cut_with_an_ellipsis_and_hostile_text_costs_little() {
        let cut = strip_html(&"x".repeat(300), 120);
        assert_eq!(cut.chars().count(), 120);
        assert!(cut.ends_with('\u{2026}'));
        let started = std::time::Instant::now();
        // Less-than signs are text, not tags: what is kept is cut like any long text, and the
        // work is bounded by the part of the alert that is looked at.
        assert_eq!(
            strip_html(&"<".repeat(200_000), 120),
            format!("{}\u{2026}", "<".repeat(119))
        );
        assert_eq!(
            strip_html(&format!("Alert {}", "<".repeat(50_000)), 120),
            format!("Alert {}\u{2026}", "<".repeat(113))
        );
        // Many real tags, and many unclosed ones, cost as little.
        assert_eq!(strip_html(&"<b>".repeat(100_000), 120), "");
        assert_eq!(strip_html(&"<b ".repeat(100_000), 120), "");
        assert_eq!(strip_html(&"a".repeat(50_000), 120).chars().count(), 120);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    #[test]
    fn a_less_than_sign_that_cannot_open_a_tag_is_text() {
        assert_eq!(
            strip_html("Delay < 10 min on the Orange line", 120),
            "Delay < 10 min on the Orange line"
        );
        assert_eq!(strip_html("a <3 b", 120), "a <3 b");
        assert_eq!(strip_html("1<2 and 3<4", 120), "1<2 and 3<4");
        // A letter after it is a tag (an unclosed one hides the rest, as it always did).
        assert_eq!(strip_html("x<y and z", 120), "x");
        assert_eq!(strip_html("wait <", 120), "wait <");
        assert_eq!(strip_html("<<b>bold</b>", 120), "< bold");
        assert_eq!(strip_html("5 << 2", 120), "5 << 2");
        assert_eq!(strip_html("<= 3 stops", 120), "<= 3 stops");
        // What can open a tag: a letter, `/`, `!` or `?`.
        assert_eq!(strip_html("a<b>c</b>d", 120), "a c d");
        assert_eq!(strip_html("a<!-- note -->b", 120), "a b");
        assert_eq!(strip_html("a<?xml version='1.0'?>b", 120), "a b");
        assert_eq!(strip_html("a </p> b", 120), "a b");
        // Escaped, it is text either way.
        assert_eq!(strip_html("a &lt; b", 120), "a < b");
    }

    #[test]
    fn control_characters_in_an_alert_do_not_survive() {
        assert_eq!(strip_html("ok\x1b[31m red", 120), "ok[31m red");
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
