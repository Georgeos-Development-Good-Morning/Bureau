//! `bureau screenshot [out.png]` and `bureau perf`: the board's debug pages.
//!
//! They only answer while "Debug pages" is switched on in the board's Settings > Computer (off by
//! default), and only to a paired computer's token (`X-Bureau-Token`, as for `bureau update`). A
//! screenshot shows whatever is on the board's screen. See PROTOCOL.md.
//!
//! Like the firmware update these go straight to the board over the pinned certificate
//! (`BoardHttp`: no proxy, no redirect, no other trust), and the token is never printed.
//!
//! Differences from Python: the screenshot is always converted to PNG when the name ends in
//! `.png` (there is no optional Pillow here, so no ".bmp instead" fallback); the board's own
//! BMP is kept for any other name.

use std::path::{Path, PathBuf};
use std::time::Duration;

use bureau_core::atomic;
use bureau_core::boardhttp::BoardHttp;
use bureau_core::link::LinkError;
use bureau_core::text::{printable, scrub};
use serde_json::{Map, Value};

use crate::console::Console;

const WIDTH: usize = 800;
const HEIGHT: usize = 480;
const BMP_HEADER: usize = 66;
const BMP_PIXELS: usize = WIDTH * HEIGHT * 2;
const MAX_BMP: usize = BMP_HEADER + BMP_PIXELS;
const MAX_JSON: usize = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);
const NOT_ON: &str = "is Settings > Computer > Debug pages on?";
const DASH: &str = "\u{2014}";

/// The body of GET `path`, or None after saying why.
async fn get(
    http: &BoardHttp,
    token: &str,
    path: &str,
    limit: usize,
    con: &mut dyn Console,
) -> Option<Vec<u8>> {
    let reply = match http.get_keeping(path, &[], TIMEOUT, limit + 1).await {
        Ok(r) => r,
        Err(LinkError::Certificate) => {
            con.say(&format!(
                "couldn't reach the board: {}",
                LinkError::Certificate
            ));
            return None;
        }
        Err(e) => {
            con.say(&format!(
                "couldn't reach the board: {}",
                printable(&scrub(&e.to_string(), &[token]), 200)
            ));
            return None;
        }
    };
    if reply.status != 200 {
        let why = printable(&scrub(&String::from_utf8_lossy(&reply.body), &[token]), 200);
        let hint = if reply.status == 403 {
            format!(" ({NOT_ON})")
        } else {
            String::new()
        };
        con.say(&format!(
            "the board refused: {} {}{hint}",
            reply.status,
            why.trim()
        ));
        return None;
    }
    if reply.body.len() > limit {
        con.say("the board's answer is too big to be right; not using it");
        return None;
    }
    Some(reply.body)
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The firmware emits exactly one BMP layout (`hub_bmp_header` in hub_proto.c): 800 x 480, top
/// down, 16 bits RGB565 with the three bit masks after the header.
fn valid_bmp(bmp: &[u8]) -> bool {
    bmp.len() == MAX_BMP
        && &bmp[..2] == b"BM"
        && u32_at(bmp, 2) as usize == MAX_BMP
        && u32_at(bmp, 6) == 0
        && u32_at(bmp, 10) as usize == BMP_HEADER
        && u32_at(bmp, 14) == 40
        && u32_at(bmp, 18) as i32 == WIDTH as i32
        && u32_at(bmp, 22) as i32 == -(HEIGHT as i32)
        && bmp[26..30] == [1, 0, 16, 0]
        && u32_at(bmp, 30) == 3
        && u32_at(bmp, 34) as usize == BMP_PIXELS
        && bmp[38..54].iter().all(|b| *b == 0)
        && u32_at(bmp, 54) == 0xF800
        && u32_at(bmp, 58) == 0x07E0
        && u32_at(bmp, 62) == 0x001F
}

/// The (valid) BMP as PNG bytes.
fn bmp_to_png(bmp: &[u8]) -> Option<Vec<u8>> {
    use image::ImageEncoder;
    let mut rgb = Vec::with_capacity(WIDTH * HEIGHT * 3);
    let (pixels, _) = bmp[BMP_HEADER..].as_chunks::<2>();
    for px in pixels {
        let v = u16::from_le_bytes(*px);
        let (r, g, b) = ((v >> 11) & 0x1F, (v >> 5) & 0x3F, v & 0x1F);
        // Bits repeated into the low ones, so full scale is 255.
        rgb.push(((r << 3) | (r >> 2)) as u8);
        rgb.push(((g << 2) | (g >> 4)) as u8);
        rgb.push(((b << 3) | (b >> 2)) as u8);
    }
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &rgb,
            WIDTH as u32,
            HEIGHT as u32,
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(out)
}

/// `bureau-screenshot-20261205-143000.png`, from the local time `now` (UNIX seconds).
pub fn default_name(now: f64) -> String {
    format!("bureau-screenshot-{}.png", crate::local_stamp(now))
}

/// `bureau screenshot`: returns the exit code.
pub async fn screenshot(
    http: &BoardHttp,
    token: &str,
    out: Option<&Path>,
    now: f64,
    con: &mut dyn Console,
) -> i32 {
    let Some(bmp) = get(http, token, "/debug/screenshot", MAX_BMP, con).await else {
        return 1;
    };
    if !valid_bmp(&bmp) {
        con.say("the board's answer is not an image");
        return 1;
    }
    let path: PathBuf = out.map_or_else(|| PathBuf::from(default_name(now)), Path::to_path_buf);
    let png = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    let data = if png {
        match bmp_to_png(&bmp) {
            Some(p) => p,
            None => {
                con.say("couldn't convert the board's image to PNG");
                return 1;
            }
        }
    } else {
        bmp
    };
    if let Err(e) = atomic::refuse_link(&path).and_then(|()| atomic::write(&path, &data)) {
        con.say(&format!("can't write {}: {e}", path.display()));
        return 1;
    }
    con.say(&format!(
        "saved {} ({:.0} KB). It shows what is on the board's screen.",
        path.display(),
        data.len() as f64 / 1024.0
    ));
    0
}

/// `1,234` of a whole number, `1,234.5` of one with a fraction digit (Python's `{:,}` / `{:,.1f}`).
fn grouped(text: &str) -> String {
    let (sign, rest) = text.strip_prefix('-').map_or(("", text), |r| ("-", r));
    let (whole, frac) = rest
        .split_once('.')
        .map_or((rest, None), |(w, f)| (w, Some(f)));
    let mut out = String::from(sign);
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// A whole number the board sent as an integer; anything else is unknown ("—", never 0).
fn n(v: Option<&Value>) -> String {
    match v {
        Some(Value::Number(num)) if num.is_i64() || num.is_u64() => grouped(&num.to_string()),
        _ => DASH.into(),
    }
}

fn finite(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|f| f.is_finite())
}

fn kib(v: Option<&Value>) -> String {
    finite(v).map_or_else(
        || DASH.into(),
        |b| format!("{} KiB", grouped(&format!("{:.1}", b / 1024.0))),
    )
}

fn ms(v: Option<&Value>) -> String {
    finite(v).map_or_else(|| DASH.into(), |us| format!("{:.1} ms", us / 1000.0))
}

fn text(v: Option<&Value>, max: usize) -> String {
    match v {
        None => DASH.into(),
        Some(Value::String(s)) => printable(s, max),
        Some(other) => printable(&other.to_string(), max),
    }
}

/// The board's `/debug/perf` as text. Unknown values show as "—", never as 0.
pub fn format_perf(d: &Map<String, Value>) -> String {
    let empty = Map::new();
    let obj = |k: &str| d.get(k).and_then(Value::as_object).unwrap_or(&empty);
    let (heap, f, t) = (obj("heap"), obj("frames"), obj("touch"));
    let rate = finite(f.get("fps")).map_or_else(|| DASH.into(), |fps| format!("{fps:.1}"));
    let mut lines = vec![
        format!(
            "firmware     {}   up {} s   reset {}",
            text(d.get("firmware"), 32),
            n(d.get("uptime_s")),
            text(d.get("reset_reason"), 24)
        ),
        format!(
            "frames       {rate} fps over {} s ({} refreshes; {} since boot)",
            n(f.get("window_s")),
            n(f.get("count")),
            n(f.get("total_since_boot"))
        ),
        format!(
            "  refresh    avg {}   max {}",
            ms(f.get("refresh_avg_us")),
            ms(f.get("refresh_max_us"))
        ),
        format!(
            "  flush      avg {}   max {}   {} areas, {} KiB",
            ms(f.get("flush_avg_us")),
            ms(f.get("flush_max_us")),
            n(f.get("flushes")),
            n(f.get("flush_kb"))
        ),
        format!(
            "  slowest LVGL pass since boot  {}",
            ms(f.get("handler_max_us_since_boot"))
        ),
    ];
    lines.push(if t.contains_key("last_x") {
        format!(
            "touch        {} presses; last at ({}, {}), {} s ago",
            n(t.get("count")),
            n(t.get("last_x")),
            n(t.get("last_y")),
            n(t.get("last_age_s"))
        )
    } else {
        format!(
            "touch        {} presses; none since boot",
            n(t.get("count"))
        )
    });
    lines.push(format!(
        "internal RAM {} free, lowest {}, largest block {}",
        kib(heap.get("internal_free")),
        kib(heap.get("internal_min_free")),
        kib(heap.get("internal_largest"))
    ));
    lines.push(format!(
        "PSRAM        {} free, lowest {}",
        kib(heap.get("psram_free")),
        kib(heap.get("psram_min_free"))
    ));
    lines.push(format!(
        "stacks free  lvgl {} B   httpd {} B",
        n(d.get("lvgl_stack_free")),
        n(d.get("httpd_stack_free"))
    ));
    lines.push(format!(
        "LVGL objects {}   Wi-Fi {} dBm",
        n(d.get("lv_objects")),
        n(d.get("rssi"))
    ));
    lines.join("\n")
}

/// JSON the way Python's `json.dumps(indent=2, ensure_ascii=True)` writes it: two spaces, and
/// every non-ASCII character as `\uXXXX` (outside strings there is none).
fn pretty_ascii(v: &Value) -> String {
    let pretty = serde_json::to_string_pretty(v).unwrap_or_default();
    let mut out = String::with_capacity(pretty.len());
    for c in pretty.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for u in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

/// `bureau perf [--json]`: returns the exit code.
pub async fn perf(http: &BoardHttp, token: &str, as_json: bool, con: &mut dyn Console) -> i32 {
    let Some(body) = get(http, token, "/debug/perf", MAX_JSON, con).await else {
        return 1;
    };
    let Ok(Value::Object(mut data)) = serde_json::from_slice::<Value>(&body) else {
        con.say("the board's answer is not the numbers expected");
        return 1;
    };
    for field in ["firmware", "reset_reason"] {
        if let Some(Value::String(s)) = data.get_mut(field) {
            *s = scrub(s, &[token]);
        }
    }
    let output = if as_json {
        pretty_ascii(&Value::Object(data))
    } else {
        format_perf(&data)
    };
    con.say(&scrub(&output, &[token]));
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Script;
    use bureau_core::credentials::Credentials;
    use bureau_core::secrets::Token;
    use bureau_core::testing::{fixture_cert, tls_server};
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use tokio::io::AsyncWriteExt;

    const TOKEN: &str = "s3cret-token";

    fn board_bmp(first: [u8; 2], rest: [u8; 2]) -> Vec<u8> {
        let mut b = Vec::with_capacity(MAX_BMP);
        b.extend_from_slice(b"BM");
        b.extend_from_slice(&(MAX_BMP as u32).to_le_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&(BMP_HEADER as u32).to_le_bytes());
        b.extend_from_slice(&40u32.to_le_bytes());
        b.extend_from_slice(&(WIDTH as i32).to_le_bytes());
        b.extend_from_slice(&(-(HEIGHT as i32)).to_le_bytes());
        b.extend_from_slice(&[1, 0, 16, 0]);
        b.extend_from_slice(&3u32.to_le_bytes());
        b.extend_from_slice(&(BMP_PIXELS as u32).to_le_bytes());
        b.extend_from_slice(&[0; 16]);
        for mask in [0xF800u32, 0x07E0, 0x001F] {
            b.extend_from_slice(&mask.to_le_bytes());
        }
        assert_eq!(b.len(), BMP_HEADER);
        b.extend_from_slice(&first);
        for _ in 1..WIDTH * HEIGHT {
            b.extend_from_slice(&rest);
        }
        b
    }

    fn perf_json() -> Value {
        json!({
            "firmware": "1.2.3", "uptime_s": 3600, "reset_reason": "poweron",
            "heap": {"internal_free": 90000, "internal_min_free": 80000,
                     "internal_largest": 60000, "psram_free": 5000000, "psram_min_free": 4900000},
            "frames": {"window_s": 10, "count": 25, "fps": 2.5, "refresh_avg_us": 12000,
                       "refresh_max_us": 41000, "flushes": 30, "flush_avg_us": 3000,
                       "flush_max_us": 9000, "flush_kb": 400,
                       "handler_max_us_since_boot": 55000, "total_since_boot": 900},
            "touch": {"count": 4, "last_x": 400, "last_y": 240, "last_age_s": 7},
            "lvgl_stack_free": 5000, "httpd_stack_free": 3000, "lv_objects": 321, "rssi": -60
        })
    }

    type Seen = Arc<Mutex<Vec<(String, Option<String>)>>>;

    /// A fake board with the debug pages on or off, answering with raw bytes.
    async fn board(
        on: bool,
        shot: Vec<u8>,
        perf: Vec<u8>,
    ) -> (bureau_core::testing::TlsServer, Seen) {
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let (shot, perf) = (Arc::new(shot), Arc::new(perf));
        let server = tls_server("test", move |mut conn| {
            let (log, shot, perf) = (log.clone(), shot.clone(), perf.clone());
            async move {
                let (request, _) = read_head(&mut conn).await;
                let mut lines = request.lines();
                let path = lines
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or("")
                    .to_string();
                let token = request.lines().find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("x-bureau-token:")
                        .map(|v| v.trim().to_string())
                });
                log.lock().unwrap().push((path.clone(), token.clone()));
                let (status, body): (&str, &[u8]) = if !on {
                    (
                        "403 Forbidden",
                        b"debug pages are off (Settings > Computer)",
                    )
                } else if token.as_deref() != Some(TOKEN) {
                    ("401 Unauthorized", b"bad token")
                } else if path == "/debug/screenshot" {
                    ("200 OK", &shot)
                } else if path == "/debug/perf" {
                    ("200 OK", &perf)
                } else {
                    ("404 Not Found", b"")
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = conn.write_all(head.as_bytes()).await;
                let _ = conn.write_all(body).await;
                let _ = conn.shutdown().await;
            }
        })
        .await;
        (server, seen)
    }

    async fn read_head(conn: &mut bureau_core::testing::Conn) -> (String, usize) {
        use tokio::io::AsyncReadExt;
        let mut buf = Vec::new();
        let mut piece = [0u8; 2048];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = conn.read(&mut piece).await.unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&piece[..n]);
        }
        (String::from_utf8_lossy(&buf).into_owned(), buf.len())
    }

    async fn http(port: u16, token: &str) -> BoardHttp {
        bureau_core::link::BoardLink::with_credentials(
            "127.0.0.1",
            port,
            Credentials {
                token: Token::new(token),
                pin: fixture_cert("test"),
            },
        )
        .http()
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_screenshot_is_saved_as_png_with_its_colours() {
        let (server, seen) = board(
            true,
            board_bmp([0x00, 0xF8], [0x1F, 0x00]), // red first, then blue
            vec![],
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("shot.png");
        let mut con = Script::default();
        let code = screenshot(
            &http(server.port, TOKEN).await,
            TOKEN,
            Some(&out),
            0.0,
            &mut con,
        )
        .await;
        assert_eq!(code, 0, "{}", con.output());
        assert_eq!(
            *seen.lock().unwrap(),
            [("/debug/screenshot".to_string(), Some(TOKEN.to_string()))]
        );
        let img = image::open(&out).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (800, 480));
        assert_eq!(
            img.get_pixel(0, 0).0,
            [255, 0, 0],
            "red, top-left (top-down)"
        );
        assert_eq!(img.get_pixel(799, 479).0, [0, 0, 255]);
        assert!(con.output().contains("saved"), "{}", con.output());
        assert!(!con.output().contains(TOKEN));
    }

    #[tokio::test]
    async fn a_bmp_name_keeps_the_boards_own_bytes() {
        let bmp = board_bmp([0, 0], [0, 0]);
        let (server, _) = board(true, bmp.clone(), vec![]).await;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("raw.bmp");
        let mut con = Script::default();
        let code = screenshot(
            &http(server.port, TOKEN).await,
            TOKEN,
            Some(&out),
            0.0,
            &mut con,
        )
        .await;
        assert_eq!(code, 0);
        assert_eq!(std::fs::read(&out).unwrap(), bmp);
    }

    #[tokio::test]
    async fn refusals_explain_themselves_and_write_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("a.png");
        let bmp = board_bmp([0, 0], [0, 0]);

        let (off, _) = board(false, bmp.clone(), vec![]).await;
        let mut con = Script::default();
        assert_eq!(
            screenshot(
                &http(off.port, TOKEN).await,
                TOKEN,
                Some(&out),
                0.0,
                &mut con
            )
            .await,
            1
        );
        assert!(con.output().contains("403"), "{}", con.output());
        assert!(con.output().contains("Debug pages on?"), "{}", con.output());

        let (on, _) = board(true, bmp, vec![]).await;
        let mut con = Script::default();
        assert_eq!(
            screenshot(
                &http(on.port, "wrong-token").await,
                "wrong-token",
                Some(&out),
                0.0,
                &mut con
            )
            .await,
            1
        );
        assert!(con.output().contains("401"), "{}", con.output());
        assert!(!con.output().contains("wrong-token"));

        let (junk, _) = board(true, vec![0u8; 1000], vec![]).await;
        let mut con = Script::default();
        assert_eq!(
            screenshot(
                &http(junk.port, TOKEN).await,
                TOKEN,
                Some(&out),
                0.0,
                &mut con
            )
            .await,
            1
        );
        assert!(con.output().contains("not an image"), "{}", con.output());

        let (big, _) = board(true, vec![0u8; MAX_BMP + 5000], vec![]).await;
        let mut con = Script::default();
        assert_eq!(
            screenshot(
                &http(big.port, TOKEN).await,
                TOKEN,
                Some(&out),
                0.0,
                &mut con
            )
            .await,
            1
        );
        assert!(con.output().contains("too big"), "{}", con.output());
        assert!(!out.exists(), "nothing was written");
    }

    #[tokio::test]
    async fn a_board_that_cannot_be_reached_is_said_so() {
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = dead.local_addr().unwrap().port();
        drop(dead);
        let mut con = Script::default();
        assert_eq!(
            perf(&http(port, TOKEN).await, TOKEN, false, &mut con).await,
            1
        );
        assert!(
            con.output().starts_with("couldn't reach the board"),
            "{}",
            con.output()
        );
    }

    #[tokio::test]
    async fn perf_prints_the_numbers_as_text() {
        let (server, _) = board(true, vec![], perf_json().to_string().into_bytes()).await;
        let mut con = Script::default();
        assert_eq!(
            perf(&http(server.port, TOKEN).await, TOKEN, false, &mut con).await,
            0
        );
        let out = con.output();
        assert!(
            out.contains("firmware     1.2.3   up 3,600 s   reset poweron"),
            "{out}"
        );
        assert!(
            out.contains("frames       2.5 fps over 10 s (25 refreshes; 900 since boot)"),
            "{out}"
        );
        assert!(
            out.contains("refresh    avg 12.0 ms   max 41.0 ms"),
            "{out}"
        );
        assert!(out.contains("30 areas, 400 KiB"), "{out}");
        assert!(out.contains("last at (400, 240), 7 s ago"), "{out}");
        assert!(
            out.contains("internal RAM 87.9 KiB free, lowest 78.1 KiB"),
            "{out}"
        );
        assert!(out.contains("PSRAM        4,882.8 KiB free"), "{out}");
        assert!(out.contains("LVGL objects 321   Wi-Fi -60 dBm"), "{out}");
    }

    #[test]
    fn missing_or_odd_values_show_as_a_dash_never_zero() {
        let d = json!({"firmware": "1", "frames": {"fps": "fast", "count": 2.5}, "rssi": null});
        let text = format_perf(d.as_object().unwrap());
        assert!(
            text.contains("frames       \u{2014} fps over \u{2014} s (\u{2014} refreshes"),
            "{text}"
        );
        assert!(text.contains("none since boot"), "{text}");
        assert!(text.contains("internal RAM \u{2014} free"), "{text}");
        assert!(text.contains("Wi-Fi \u{2014} dBm"), "{text}");
    }

    #[tokio::test]
    async fn perf_json_is_ascii_and_never_shows_the_token() {
        let mut data = perf_json();
        data["firmware"] = json!(format!("1.2.3 {TOKEN} \u{e9}\u{1f600}"));
        let (server, _) = board(true, vec![], data.to_string().into_bytes()).await;
        let mut con = Script::default();
        assert_eq!(
            perf(&http(server.port, TOKEN).await, TOKEN, true, &mut con).await,
            0
        );
        let out = con.output();
        assert!(out.is_ascii(), "{out}");
        assert!(out.contains("\\u00e9\\ud83d\\ude00"), "{out}");
        assert!(!out.contains(TOKEN) && out.contains("[redacted]"), "{out}");
        assert!(out.starts_with("{\n  \"firmware\""), "{out}");
    }

    #[tokio::test]
    async fn perf_that_is_not_a_json_object_is_refused() {
        let (server, _) = board(true, vec![], b"[1,2]".to_vec()).await;
        let mut con = Script::default();
        assert_eq!(
            perf(&http(server.port, TOKEN).await, TOKEN, false, &mut con).await,
            1
        );
        assert!(con.output().contains("not the numbers expected"));
    }

    #[test]
    fn the_default_name_is_stamped_with_the_time() {
        let name = default_name(1_800_000_000.0);
        assert!(name.starts_with("bureau-screenshot-20"), "{name}");
        assert!(
            name.ends_with(".png") && name.len() == "bureau-screenshot-20261205-143000.png".len()
        );
    }
}
