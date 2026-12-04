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

/// The most of an alert's text that `strip_html` looks at.
const HTML_LOOK_AT: usize = 8192;

/// The characters of the HTML 5 named references that alerts from transit agencies use (the
/// French accents, quotes, dashes, spaces). Python's `html.unescape` knows over two thousand;
/// one not listed here stays as typed (`&foo;`), which is still readable.
const ENTITIES: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("apos", '\''),
    ("nbsp", '\u{a0}'),
    ("laquo", '\u{ab}'),
    ("raquo", '\u{bb}'),
    ("deg", '\u{b0}'),
    ("middot", '\u{b7}'),
    ("ndash", '\u{2013}'),
    ("mdash", '\u{2014}'),
    ("lsquo", '\u{2018}'),
    ("rsquo", '\u{2019}'),
    ("ldquo", '\u{201c}'),
    ("rdquo", '\u{201d}'),
    ("hellip", '\u{2026}'),
    ("euro", '\u{20ac}'),
    ("agrave", '\u{e0}'),
    ("aacute", '\u{e1}'),
    ("acirc", '\u{e2}'),
    ("auml", '\u{e4}'),
    ("ccedil", '\u{e7}'),
    ("egrave", '\u{e8}'),
    ("eacute", '\u{e9}'),
    ("ecirc", '\u{ea}'),
    ("euml", '\u{eb}'),
    ("igrave", '\u{ec}'),
    ("iacute", '\u{ed}'),
    ("icirc", '\u{ee}'),
    ("iuml", '\u{ef}'),
    ("ocirc", '\u{f4}'),
    ("ouml", '\u{f6}'),
    ("ugrave", '\u{f9}'),
    ("uacute", '\u{fa}'),
    ("ucirc", '\u{fb}'),
    ("uuml", '\u{fc}'),
    ("Agrave", '\u{c0}'),
    ("Acirc", '\u{c2}'),
    ("Ccedil", '\u{c7}'),
    ("Egrave", '\u{c8}'),
    ("Eacute", '\u{c9}'),
    ("Ecirc", '\u{ca}'),
    ("Icirc", '\u{ce}'),
    ("Ocirc", '\u{d4}'),
    ("Ugrave", '\u{d9}'),
    ("Ucirc", '\u{db}'),
    ("oelig", '\u{153}'),
];

/// Windows-1252 for the numeric references 128-159, as HTML 5 (and Python) read them.
const CP1252: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
];

/// What `&name;`, `&#123;` or `&#x7B;` stands for (the text between `&` and `;`).
fn entity(name: &str) -> Option<char> {
    if let Some(num) = name.strip_prefix('#') {
        let (digits, radix) = match num.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16),
            None => (num, 10),
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
            return None;
        }
        // A value too big for a u32 is as invalid as one past U+10FFFF.
        let code = u32::from_str_radix(digits, radix).unwrap_or(u32::MAX);
        return Some(match code {
            0x80..=0x9f => CP1252[(code - 0x80) as usize],
            _ => char::from_u32(code)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{fffd}'),
        });
    }
    ENTITIES.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

/// `html.unescape` for one word: references are replaced, anything else is kept.
fn unescape(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut rest = word;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // A reference is short: look a few bytes ahead, never through the whole word.
        let end = rest
            .char_indices()
            .take(34)
            .find(|(_, c)| *c == ';')
            .map(|(i, _)| i);
        match end.and_then(|e| entity(&rest[1..e]).map(|c| (c, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// An alert's text without its markup (net.py `strip_html`): tags dropped, entities decoded
/// after that (so escaped markup stays text), whitespace collapsed, at most `max_len`
/// characters (the last one an ellipsis when it was cut). Looks at the first 8192 characters
/// only and does work proportional to what it keeps, so a hostile alert of ten thousand `<`
/// costs nothing. Characters that print as nothing or move the cursor are dropped as well
/// (`printable`; Python leaves them). Entities: see `ENTITIES`; Python also decodes a few
/// references that lack the closing semicolon (`&amp`), which are left as typed here.
pub fn strip_html(text: &str, max_len: usize) -> String {
    if max_len == 0 {
        return String::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let (mut size, mut in_tag) = (0usize, false);
    let mut word = String::new();
    'scan: for c in text.chars().take(HTML_LOOK_AT).chain(std::iter::once(' ')) {
        if in_tag {
            if c == '>' {
                in_tag = false;
            }
            continue;
        }
        if c == '<' || c.is_whitespace() {
            if !word.is_empty() {
                let plain = unescape(&word);
                let part = plain.split_whitespace().collect::<Vec<_>>().join(" ");
                if !part.is_empty() {
                    size += part.chars().count() + 1;
                    parts.push(part);
                    if size > max_len + 1 {
                        break 'scan;
                    }
                }
                word.clear();
            }
            in_tag = c == '<';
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
        assert_eq!(
            strip_html("&#0; &#xD800; &#x110000; &#150;", 120),
            "\u{fffd} \u{fffd} \u{fffd} \u{2013}"
        );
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
        assert_eq!(strip_html(&"<".repeat(200_000), 120), "");
        assert_eq!(
            strip_html(&format!("Alert {}", "<".repeat(50_000)), 120),
            "Alert"
        );
        assert_eq!(strip_html(&"a".repeat(50_000), 120).chars().count(), 120);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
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
