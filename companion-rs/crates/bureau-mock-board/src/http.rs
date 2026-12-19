//! The board's HTTP side: the update endpoints (`ota.c`, `ota_ask.c`) and the debug pages
//! (`/debug/screenshot`, `/debug/perf`), plus the one place a connection is told apart: a
//! WebSocket upgrade goes to `board::session`, everything else is answered here. The firmware
//! serves all of it on one port (esp_http_server), and so does this.
//!
//! What a person does on the board's "Allow?" question is scripted by the `--ota-*` options, so
//! tests don't sleep. Nothing real is written anywhere.

use std::collections::HashMap;
use std::pin::Pin;
use std::task::{Context, Poll};

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::board::{self, Board, Shared, same_secret};
use crate::identity::hex;

const ESP_IMAGE_MAGIC: u8 = 0xE9;
/// `esp_app_desc_t` follows the first segment header.
const DESC_OFFSET: usize = 32;
const DESC_END: usize = 32 + 256;
const MAX_BODY: usize = 16 * 1024 * 1024;
const MAX_HEAD: usize = 64 * 1024;
/// How long a new connection has to finish its TLS handshake and send its request head.
pub const SETUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub struct OtaState {
    /// Headers of each `/update/request`, lower-case names.
    pub requests: Vec<HashMap<String, String>>,
    /// `(version, sha256)` of each image taken.
    pub installed: Vec<(String, String)>,
    /// Why each upload was refused.
    pub refused: Vec<String>,
    id: Option<String>,
    state: &'static str,
    polls: u32,
    spent: bool,
    refused_at_request: bool,
    asked_version: String,
    asked_sha: String,
    allow_downgrade: bool,
}

impl Default for OtaState {
    fn default() -> Self {
        Self {
            requests: vec![],
            installed: vec![],
            refused: vec![],
            id: None,
            state: "unknown",
            polls: 0,
            spent: false,
            refused_at_request: false,
            asked_version: String::new(),
            asked_sha: String::new(),
            allow_downgrade: false,
        }
    }
}

pub struct Reply {
    pub status: u16,
    pub content_type: Option<&'static str>,
    /// One chunk each when `chunked`, else the body is the chunks joined.
    pub chunks: Vec<Vec<u8>>,
    pub chunked: bool,
}

impl Reply {
    fn text(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            content_type: None,
            chunks: vec![body.into().into_bytes()],
            chunked: false,
        }
    }
    fn json(value: &Value) -> Self {
        Self {
            status: 200,
            content_type: Some("application/json"),
            chunks: vec![format!("{value}\n").into_bytes()],
            chunked: false,
        }
    }
}

fn is_version(s: &str) -> bool {
    (1..=31).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The version string in the image's `esp_app_desc_t`.
fn image_version(image: &[u8]) -> String {
    let raw = &image[DESC_OFFSET + 16..DESC_OFFSET + 48];
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    raw[..end]
        .iter()
        .map(|b| if b.is_ascii() { *b as char } else { '\u{FFFD}' })
        .collect()
}

/// The first three numbers in the text, compared as a tuple.
fn version_key(text: &str) -> Vec<u64> {
    let mut out = vec![];
    let mut digits = String::new();
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            digits.push(c);
        } else if !digits.is_empty() {
            out.push(digits.parse().unwrap_or(u64::MAX));
            digits.clear();
        }
    }
    out.truncate(3);
    out
}

impl Board {
    fn settle(&self, st: &mut crate::board::State) {
        let o = &self.opts.ota;
        if st.ota.state != "asking" || st.ota.polls < o.answer_after {
            return;
        }
        st.ota.state = match o.answer.as_str() {
            "allow" => "allowed",
            "deny" => "denied",
            "timeout" => "timeout",
            _ => "asking",
        };
    }

    fn ota_request(&self, h: &HashMap<String, String>) -> Reply {
        let o = &self.opts.ota;
        let (version, sha) = (h.get("x-bureau-version"), h.get("x-bureau-sha256"));
        if version.is_some_and(|v| !is_version(v)) {
            return Reply::text(400, "invalid X-Bureau-Version\n");
        }
        if sha.is_some_and(|s| !is_sha256(s)) {
            return Reply::text(400, "invalid X-Bureau-Sha256\n");
        }
        let mut st = self.state();
        if st.ota.state == "asking" {
            return Reply::text(
                409,
                "another update is waiting for an answer on the board\n",
            );
        }
        if o.cooldown && st.ota.refused_at_request {
            return Reply::text(
                429,
                "the board refused a moment ago; try again in a little while\n",
            );
        }
        st.ota.requests.push(h.clone());
        st.ota.asked_version = version.cloned().unwrap_or_default();
        st.ota.asked_sha = sha.cloned().unwrap_or_default();
        st.ota.allow_downgrade = h.get("x-bureau-force").is_some_and(|f| f == "1");
        st.ota.id = Some(format!(
            "{:016x}",
            0x1234_5678_9ABC_DEF0u64 + st.ota.requests.len() as u64
        ));
        st.ota.polls = 0;
        st.ota.spent = false;
        st.ota.state = if o.confirm { "asking" } else { "allowed" };
        if st.ota.state == "asking" {
            self.settle(&mut st);
        }
        st.ota.refused_at_request = matches!(st.ota.state, "denied" | "timeout");
        let body = json!({"id": st.ota.id, "state": st.ota.state, "wait_s": o.wait_s});
        Reply::text(200, format!("{body}\n"))
    }

    fn ota_status(&self, h: &HashMap<String, String>) -> Reply {
        let mut st = self.state();
        if h.get("x-bureau-grant") != st.ota.id.as_ref() || st.ota.id.is_none() {
            return Reply::text(200, "{\"state\": \"unknown\", \"remaining_s\": 0}\n");
        }
        st.ota.polls += 1;
        self.settle(&mut st);
        st.ota.refused_at_request = matches!(st.ota.state, "denied" | "timeout");
        let left = if st.ota.state == "asking" {
            self.opts.ota.wait_s
        } else {
            0
        };
        let body = json!({"state": st.ota.state, "remaining_s": left});
        Reply::text(200, format!("{body}\n"))
    }

    /// `None` when the image may be taken, else why not (403).
    fn admit(&self, st: &mut crate::board::State, h: &HashMap<String, String>) -> Option<String> {
        let o = &self.opts.ota;
        let forced = h.get("x-bureau-force").is_some_and(|f| f == "1");
        let allow_downgrade;
        if let Some(grant) = h.get("x-bureau-grant") {
            if Some(grant) != st.ota.id.as_ref() || st.ota.state != "allowed" || st.ota.spent {
                return Some("not allowed on the board (ask again)".into());
            }
            st.ota.spent = true;
            allow_downgrade = st.ota.allow_downgrade;
        } else if o.confirm || forced {
            // A companion from before the question: the board asks on its own and holds the request.
            if o.answer != "allow" {
                return Some(
                    if o.answer == "deny" {
                        "refused on the board"
                    } else {
                        "nobody answered on the board"
                    }
                    .into(),
                );
            }
            allow_downgrade = forced;
            st.ota.asked_version.clear();
            st.ota.asked_sha.clear();
        } else {
            allow_downgrade = false;
        }
        if forced && !allow_downgrade {
            return Some("downgrade was not approved on the board".into());
        }
        st.ota.allow_downgrade = allow_downgrade;
        None
    }

    fn no(st: &mut crate::board::State, status: u16, why: &str) -> Reply {
        st.ota.refused.push(why.to_string());
        Reply::text(status, format!("{why}\n"))
    }

    fn ota_install(&self, h: &HashMap<String, String>, image: &[u8]) -> Reply {
        let mut st = self.state();
        if image.len() < DESC_END || image.len() > self.opts.ota.slot_bytes {
            return Self::no(&mut st, 400, "wrong size for a firmware file");
        }
        if let Some(why) = self.admit(&mut st, h) {
            return Self::no(&mut st, 403, &why);
        }
        if image[0] != ESP_IMAGE_MAGIC {
            return Self::no(&mut st, 400, "not a valid firmware image");
        }
        let theirs = image_version(image);
        if !st.ota.asked_version.is_empty() && theirs != st.ota.asked_version {
            return Self::no(
                &mut st,
                400,
                "firmware version differs from the approved version",
            );
        }
        let running = st.view(&self.opts.ota).firmware;
        if !st.ota.allow_downgrade && version_key(&theirs) < version_key(&running) {
            return Self::no(
                &mut st,
                400,
                "older than this firmware: request downgrade approval with bureau update --force",
            );
        }
        let digest = hex(ring::digest::digest(&ring::digest::SHA256, image).as_ref());
        if !st.ota.asked_sha.is_empty() && digest != st.ota.asked_sha {
            return Self::no(
                &mut st,
                400,
                "firmware SHA-256 differs from the approved digest",
            );
        }
        st.ota.installed.push((theirs.clone(), digest));
        // What the board runs from here on, and for how long, is `State::view`'s.
        st.firmware = running;
        st.restarted_with(theirs);
        st.ota.state = "unknown";
        Reply::text(200, "updated; the board is restarting\n")
    }

    /// The debug pages (PROTOCOL.md, "Debug pages"): off unless the switch is on.
    fn debug(&self, path: &str, h: &HashMap<String, String>) -> Reply {
        if !self.opts.debug_pages {
            return Reply::text(403, "switched off (Settings > Computer)\n");
        }
        if h.contains_key("origin") {
            return Reply::text(403, "not from a web page\n");
        }
        let token = self.state().token.clone();
        if token.is_empty() {
            return Reply::text(403, "pair a computer first\n");
        }
        let given = h.get("x-bureau-token").map_or("", String::as_str);
        if !same_secret(given, &token) {
            return Reply::text(401, "bad token\n");
        }
        match path {
            "/debug/screenshot" => screenshot(),
            "/debug/perf" => Reply::json(&perf(&self.view().firmware)),
            _ => Reply::text(404, "not found\n"),
        }
    }

    pub fn handle(
        &self,
        method: &str,
        path: &str,
        headers: &HashMap<String, String>,
        body: &[u8],
    ) -> Reply {
        if method == "GET" && path.starts_with("/debug/") {
            return self.debug(path, headers);
        }
        let given = headers.get("x-bureau-token").map_or("", String::as_str);
        let token = self.state().token.clone();
        if !same_secret(given, &token) {
            return Reply::text(401, "unauthorized\n");
        }
        let legacy = self.opts.ota.legacy;
        match (method, path) {
            ("POST", "/update/request") if !legacy => self.ota_request(headers),
            ("GET", "/update/status") if !legacy => self.ota_status(headers),
            ("POST", "/update") => self.ota_install(headers, body),
            _ => Reply::text(404, "not found\n"),
        }
    }
}

/// What `diag` says, plus the `frames`, `touch` and `lvgl_stack_free` of `/debug/perf`.
fn perf(firmware: &str) -> Value {
    let mut v = board::sample_diag();
    v["firmware"] = Value::from(firmware);
    v["frames"] = json!({"window_s": 10, "count": 120, "fps": 12.0,
                         "refresh_avg_us": 8200, "refresh_max_us": 31000,
                         "flushes": 120, "flush_avg_us": 5100, "flush_max_us": 12000,
                         "flush_kb": 940, "handler_max_us_since_boot": 45000,
                         "total_since_boot": 7200});
    v["touch"] = json!({"count": 3, "last_x": 400, "last_y": 240, "last_age_s": 17});
    v["lvgl_stack_free"] = Value::from(3800);
    v
}

/// 800 x 480, RGB565 (`BI_BITFIELDS`, masks F800 07E0 001F), top-down rows (negative height),
/// 66 bytes of header and then the frame buffer, 8 rows at a time. The picture is three
/// vertical bands, red, green and blue, so a test can see the colours came through.
fn screenshot() -> Reply {
    const W: usize = 800;
    const H: usize = 480;
    let mut head = Vec::with_capacity(66);
    head.extend_from_slice(b"BM");
    head.extend_from_slice(&(66u32 + (W * H * 2) as u32).to_le_bytes());
    head.extend_from_slice(&0u32.to_le_bytes());
    head.extend_from_slice(&66u32.to_le_bytes());
    head.extend_from_slice(&40u32.to_le_bytes());
    head.extend_from_slice(&(W as i32).to_le_bytes());
    head.extend_from_slice(&(-(H as i32)).to_le_bytes());
    head.extend_from_slice(&1u16.to_le_bytes());
    head.extend_from_slice(&16u16.to_le_bytes());
    head.extend_from_slice(&3u32.to_le_bytes());
    head.extend_from_slice(&((W * H * 2) as u32).to_le_bytes());
    head.extend_from_slice(&[0u8; 16]);
    for mask in [0xF800u32, 0x07E0, 0x001F] {
        head.extend_from_slice(&mask.to_le_bytes());
    }
    let mut chunks = vec![head];
    let row: Vec<u8> = (0..W)
        .flat_map(|x| {
            let px: u16 = match x * 3 / W {
                0 => 0xF800,
                1 => 0x07E0,
                _ => 0x001F,
            };
            px.to_le_bytes()
        })
        .collect();
    for _ in 0..H / 8 {
        chunks.push(row.repeat(8));
    }
    Reply {
        status: 200,
        content_type: Some("image/bmp"),
        chunks,
        chunked: true,
    }
}

// ---- one connection -----------------------------------------------------------------------------

/// A stream that first replays bytes already read from it.
struct Prefixed<S> {
    head: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.at < self.head.len() {
            let n = (self.head.len() - self.at).min(buf.remaining());
            let (from, to) = (self.at, self.at + n);
            buf.put_slice(&self.head[from..to]);
            self.at = to;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

struct Head {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    /// Bytes read past the end of the head.
    rest: Vec<u8>,
    /// The head itself, for replaying to the WebSocket handshake.
    raw: Vec<u8>,
}

async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Option<Head> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if buf.len() > MAX_HEAD {
            return None;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let text = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split_whitespace();
    let (method, path) = (first.next()?.to_string(), first.next()?.to_string());
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Some(Head {
        method,
        path,
        headers,
        rest: buf[end..].to_vec(),
        raw: buf[..end].to_vec(),
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        429 => "Too Many Requests",
        _ => "Unknown",
    }
}

async fn respond<S: AsyncWrite + Unpin>(stream: &mut S, reply: Reply) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\n", reply.status, reason(reply.status));
    if let Some(t) = reply.content_type {
        head.push_str(&format!("Content-Type: {t}\r\n"));
    }
    if reply.chunked {
        head.push_str("Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n");
        stream.write_all(head.as_bytes()).await?;
        for c in &reply.chunks {
            stream
                .write_all(format!("{:x}\r\n", c.len()).as_bytes())
                .await?;
            stream.write_all(c).await?;
            stream.write_all(b"\r\n").await?;
        }
        stream.write_all(b"0\r\n\r\n").await?;
    } else {
        let body: Vec<u8> = reply.chunks.concat();
        head.push_str(&format!(
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        ));
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&body).await?;
    }
    stream.flush().await
}

/// One connection, plain or already through TLS: a WebSocket upgrade is a companion's session,
/// anything else is one HTTP request.
pub async fn serve_conn<S>(board: Shared, mut stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if !board.view().up {
        return; // restarting or gone: the connection is dropped, nothing answers
    }
    let Ok(Some(head)) = tokio::time::timeout(SETUP_TIMEOUT, read_head(&mut stream)).await else {
        return;
    };
    let upgrade = head
        .headers
        .get("upgrade")
        .is_some_and(|u| u.eq_ignore_ascii_case("websocket"));
    if upgrade {
        let mut replay = head.raw.clone();
        replay.extend_from_slice(&head.rest);
        let stream = Prefixed {
            head: replay,
            at: 0,
            inner: stream,
        };
        // The board's own limit is what `frame_problem` enforces; this is only a ceiling.
        let config = WebSocketConfig::default()
            .max_message_size(Some(1 << 20))
            .max_frame_size(Some(1 << 20));
        if let Ok(ws) = tokio_tungstenite::accept_async_with_config(stream, Some(config)).await {
            board::session(board, ws).await;
        }
        return;
    }
    let length = head
        .headers
        .get("content-length")
        .and_then(|l| l.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = head.rest;
    let body = if 0 < length && length <= MAX_BODY {
        while body.len() < length {
            let mut chunk = vec![0u8; (length - body.len()).min(64 * 1024)];
            match stream.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => body.extend_from_slice(&chunk[..n]),
            }
        }
        body.truncate(length);
        body
    } else {
        Vec::new()
    };
    let reply = board.handle(&head.method, &head.path, &head.headers, &body);
    let _ = respond(&mut stream, reply).await;
    let _ = stream.shutdown().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_as_their_first_three_numbers() {
        assert!(version_key("0.3.10") < version_key("0.3.17"));
        assert!(version_key("0.3.9") < version_key("0.3.10"));
        assert_eq!(version_key("v1.2.3-4"), vec![1, 2, 3]);
        assert_eq!(version_key("mock"), Vec::<u64>::new());
    }

    #[test]
    fn version_and_digest_shapes() {
        assert!(is_version("0.3.18") && is_version("1.0+rc_1-x"));
        assert!(!is_version("") && !is_version("a b") && !is_version(&"1".repeat(32)));
        assert!(is_sha256(&"a0".repeat(32)) && !is_sha256(&"A0".repeat(32)));
    }
}
