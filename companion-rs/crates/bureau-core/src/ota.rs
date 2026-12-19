//! Send new firmware to the board over Wi-Fi: the same three-step conversation, none of
//! which holds a connection open while someone decides.
//!
//! 1. `POST /update/request` says who is asking and which version; the board puts "Allow?" on
//!    its screen and answers with an id.
//! 2. `GET /update/status` (about once a second) until the answer is allow, deny or nobody.
//! 3. `POST /update` with the image and that id (`X-Bureau-Grant`): the board writes it to its
//!    spare slot and restarts into it, on trial: until it has run for 30 s on Wi-Fi it is not
//!    kept, and any restart brings the old one back. What became of it is `update_fate`'s to say
//!    (this module only looks, `look_at_board`).
//!
//! A board from before the question answers 404 to step 1: the image is then sent as before.
//! Nothing is ever queued: if the board can't be reached this says so.
//!
//! Every call is `boardhttp`: straight to the board, TLS trusting the pinned certificate alone,
//! the token in `X-Bureau-Token`. Nothing here opens a socket of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use crate::boardhttp::BoardHttp;
use crate::link::{BoardLink, LinkError, Who};
use crate::protocol::Welcome;
use crate::text::{printable, scrub};
use crate::update_fate::Sighting;

pub const ESP_IMAGE_MAGIC: u8 = 0xE9;
/// Each of the board's two firmware slots (partitions.csv); a bigger image can't be installed.
pub const SLOT_BYTES: usize = 7 * 1024 * 1024;
const SIG_SECTOR: usize = 4096;
const SIG_MAGIC: u8 = 0xE7;
const SIG_RSA: u8 = 0x02;
/// esp_image_header_t (24) + the first esp_image_segment_header_t (8): then esp_app_desc_t.
const DESC_OFFSET: usize = 24 + 8;
const APP_DESC_MAGIC: u32 = 0xABCD_5432;

pub const CALL_TIMEOUT: Duration = Duration::from_secs(10);
pub const UPLOAD_TIMEOUT: Duration = Duration::from_secs(180);
pub const POLL: Duration = Duration::from_secs(1);
/// Beyond the board's own limit (`wait_s`), in case a poll or two was slow.
const ASK_SLACK: Duration = Duration::from_secs(15);
pub const NO_ANSWER: &str = "nobody answered on the board";
pub const REFUSED: &str = "refused on the board";

/// True if the image ends with the Secure Boot V2 signature sector that
/// `firmware/tools/signing.sh sign` appends. Only the board can tell whether the key is right.
pub fn is_signed(image: &[u8]) -> bool {
    image.len() >= 2 * SIG_SECTOR
        && image.len().is_multiple_of(SIG_SECTOR)
        && image[image.len() - SIG_SECTOR] == SIG_MAGIC
        && image[image.len() - SIG_SECTOR + 1] == SIG_RSA
}

/// The firmware version inside an image (its esp_app_desc_t), if it has one.
pub fn image_version(image: &[u8]) -> Option<String> {
    if image.len() < DESC_OFFSET + 80 || image[0] != ESP_IMAGE_MAGIC {
        return None;
    }
    let magic = u32::from_le_bytes(image[DESC_OFFSET..DESC_OFFSET + 4].try_into().ok()?);
    if magic != APP_DESC_MAGIC {
        return None;
    }
    let raw = &image[DESC_OFFSET + 16..DESC_OFFSET + 48];
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    let text: String = raw[..end]
        .iter()
        .map(|b| if b.is_ascii() { *b as char } else { '?' })
        .collect();
    let ok = (1..=31).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+_-".contains(&b));
    ok.then_some(text)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ImageProblem {
    #[error("the file is empty")]
    Empty,
    #[error("it doesn't look like ESP32 firmware (expected bureau.bin from the firmware build)")]
    NotFirmware,
    #[error("it is {0} bytes: bigger than the board's {SLOT_BYTES}-byte firmware slot")]
    TooBig(usize),
}

pub fn check_image(image: &[u8]) -> Result<(), ImageProblem> {
    match image.first() {
        None => Err(ImageProblem::Empty),
        Some(&b) if b != ESP_IMAGE_MAGIC => Err(ImageProblem::NotFirmware),
        _ if image.len() > SLOT_BYTES => Err(ImageProblem::TooBig(image.len())),
        // A bootloader.bin or a stray 0xE9 byte has the magic but no app descriptor: it must not
        // reach the board's Allow prompt.
        _ if image_version(image).is_none() => Err(ImageProblem::NotFirmware),
        _ => Ok(()),
    }
}

/// The image's hash, as lower-case hex (the one helper in `tls`).
pub use crate::tls::sha256_hex;

/// What the request to install firmware says about itself (the `X-Bureau-*` headers).
#[derive(Debug, Clone, Default)]
pub struct AskParams {
    pub version: String,
    pub computer: String,
    pub force: bool,
    /// `"github"` words the board's question as an update found online.
    pub source: String,
    pub sha256: Option<String>,
}

/// How a request to install firmware ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// Send the image with this grant.
    Allowed(String),
    Denied,
    Timeout,
    Busy,
    Cooldown,
    /// A board from before the question: it doesn't ask, the image is sent as before.
    Unsupported,
    Unreachable(String),
    Error(String),
    Cancelled,
}

impl Asked {
    /// What to tell the person for the endings that stop an update (None for those that go on).
    pub fn problem(&self) -> Option<String> {
        Some(match self {
            Asked::Denied => REFUSED.into(),
            Asked::Timeout => NO_ANSWER.into(),
            Asked::Busy => "another update is waiting for an answer on the board".into(),
            Asked::Cooldown => "the board refused a moment ago; try again in a little while".into(),
            Asked::Unreachable(m) | Asked::Error(m) => m.clone(),
            Asked::Cancelled => "cancelled".into(),
            Asked::Allowed(_) | Asked::Unsupported => return None,
        })
    }
}

fn is_grant(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn ascii(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii() { c } else { '?' })
        .collect()
}

fn wait_seconds(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => match n.as_f64() {
            Some(w) if w.is_finite() => w.clamp(1.0, 120.0),
            _ => 60.0,
        },
        _ => 60.0,
    }
}

/// A board's text, made safe to show: the token scrubbed out, control characters dropped.
fn board_text(http: &BoardHttp, text: &str) -> String {
    printable(&scrub(text, &[http.token()]), 200)
        .trim()
        .to_string()
}

fn failure(http: &BoardHttp, e: &LinkError) -> String {
    match e {
        LinkError::Certificate => e.to_string(),
        other => {
            board_text(http, &other.to_string())
                .replace('\n', " ")
                .trim()
                .to_string()
                + &format!(" ({})", http.host())
        }
    }
}

fn cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

fn with_grant<'a>(
    headers: &'a [(&'a str, String)],
    grant: Option<&'a str>,
) -> Vec<(&'a str, &'a str)> {
    let mut v: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
    if let Some(g) = grant {
        v.push(("X-Bureau-Grant", g));
    }
    v
}

/// Steps 1 and 2: asks the board and waits for the tap. `on_wait` is called once, when the
/// question is on the board's screen. `poll` is how often the answer is looked for.
pub async fn ask_board(
    http: &BoardHttp,
    p: &AskParams,
    poll: Duration,
    on_wait: &mut (dyn FnMut() + Send),
    cancel: &AtomicBool,
) -> Asked {
    let odd = |s: &str| s.chars().any(|c| c.is_control());
    if odd(&p.version) || odd(&p.computer) || odd(&p.source) {
        return Asked::Error("invalid character in update request header".into());
    }
    let mut headers: Vec<(&str, String)> = Vec::new();
    if let Some(sha) = &p.sha256 {
        if !is_sha256(sha) {
            return Asked::Error("invalid update SHA-256".into());
        }
        headers.push(("X-Bureau-Sha256", sha.clone()));
    }
    if !p.computer.is_empty() {
        headers.push(("X-Bureau-Computer", ascii(&p.computer)));
    }
    if !p.version.is_empty() {
        headers.push(("X-Bureau-Version", ascii(&p.version)));
    }
    if p.force {
        headers.push(("X-Bureau-Force", "1".into()));
    }
    if !p.source.is_empty() {
        headers.push(("X-Bureau-Source", p.source.clone()));
    }
    if cancelled(cancel) {
        return Asked::Cancelled;
    }
    let first = http
        .request(
            "POST",
            "/update/request",
            &with_grant(&headers, None),
            &[],
            CALL_TIMEOUT,
            &mut |_| {},
        )
        .await;
    let reply = match first {
        Ok(r) => r,
        Err(e @ LinkError::Certificate) => return Asked::Error(e.to_string()),
        Err(e) => {
            return Asked::Unreachable(format!(
                "can't reach the board at {} ({})",
                http.host(),
                failure(http, &e)
            ));
        }
    };
    if cancelled(cancel) {
        return Asked::Cancelled;
    }
    let body = String::from_utf8_lossy(&reply.body).into_owned();
    match reply.status {
        404 => return Asked::Unsupported,
        409 => return Asked::Busy,
        429 => return Asked::Cooldown,
        200 => {}
        status => {
            return Asked::Error(format!(
                "the board answered {status} {}",
                board_text(http, &body)
            ));
        }
    }
    let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(&body) else {
        return Asked::Error("the board's answer made no sense".into());
    };
    let (Some(Value::String(grant)), Some(Value::String(state))) =
        (obj.get("id"), obj.get("state"))
    else {
        return Asked::Error("the board's answer made no sense".into());
    };
    if !is_grant(grant) {
        return Asked::Error("the board returned an invalid update grant".into());
    }
    let grant = grant.clone();
    let mut state = state.clone();
    let wait = Duration::from_secs_f64(wait_seconds(obj.get("wait_s")));
    let deadline = tokio::time::Instant::now() + wait + ASK_SLACK;
    let mut told = false;
    while !cancelled(cancel) {
        match state.as_str() {
            "allowed" => return Asked::Allowed(grant),
            "denied" => return Asked::Denied,
            "timeout" => return Asked::Timeout,
            "asking" => {}
            _ => return Asked::Error("the board forgot the question; try again".into()),
        }
        if tokio::time::Instant::now() >= deadline {
            return Asked::Timeout;
        }
        if !told {
            told = true;
            on_wait();
        }
        tokio::time::sleep(poll).await;
        if cancelled(cancel) {
            break;
        }
        let status = http
            .request(
                "GET",
                "/update/status",
                &with_grant(&headers, Some(&grant)),
                &[],
                CALL_TIMEOUT,
                &mut |_| {},
            )
            .await;
        let reply = match status {
            Ok(r) => r,
            Err(e) => {
                return Asked::Unreachable(format!(
                    "lost the board while waiting ({})",
                    failure(http, &e)
                ));
            }
        };
        let body = String::from_utf8_lossy(&reply.body).into_owned();
        if reply.status != 200 {
            return Asked::Error(format!(
                "the board answered {} {}",
                reply.status,
                board_text(http, &body)
            ));
        }
        state = match serde_json::from_str::<Value>(&body) {
            Ok(v) => match v.get("state") {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => "None".into(),
            },
            Err(_) => return Asked::Error("the board's answer made no sense".into()),
        };
    }
    Asked::Cancelled
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Upload {
    Installed(String),
    /// The board said no (4xx).
    Rejected(String),
    /// Transport failure or 5xx.
    Failed(String),
    Cancelled,
}

/// Step 3. A board's refusal and a broken connection are told apart.
#[allow(clippy::too_many_arguments)] // the plan's public shape
pub async fn post_image(
    http: &BoardHttp,
    image: &[u8],
    grant: &str,
    force: bool,
    timeout: Duration,
    progress: &mut (dyn FnMut(usize) + Send),
    cancel: &AtomicBool,
) -> Upload {
    let mut headers = vec![("Content-Type", "application/octet-stream")];
    if force {
        headers.push(("X-Bureau-Force", "1")); // install even if older than the board's firmware
    }
    if !grant.is_empty() {
        if !is_grant(grant) {
            return Upload::Failed("invalid update grant".into());
        }
        headers.push(("X-Bureau-Grant", grant));
    }
    if cancelled(cancel) {
        return Upload::Cancelled;
    }
    let reply = match http
        .request("POST", "/update", &headers, image, timeout, progress)
        .await
    {
        Ok(r) => r,
        Err(e) => return Upload::Failed(format!("update failed: {}", failure(http, &e))),
    };
    let text = board_text(http, &String::from_utf8_lossy(&reply.body));
    match reply.status {
        200..=299 => Upload::Installed(if text.is_empty() { "done".into() } else { text }),
        400..=499 => Upload::Rejected(format!(
            "the board refused the update: {} {text}",
            reply.status
        )),
        status => Upload::Failed(format!("update failed: the board answered {status} {text}")),
    }
}

/// One sign-in that takes the board from no one: `Err` when it could not be made (the text says
/// why), else what the board answered.
async fn hello_once_to(
    link: &BoardLink,
    who: &Who<'_>,
) -> Result<Result<Welcome, LinkError>, String> {
    // The credentials are read again for each attempt, as for every connection.
    let (mut ws, creds) = link.connect().await.map_err(|e| e.to_string())?;
    let said = BoardLink::hello_once(&mut ws, &creds, who).await;
    let _ = futures_util::SinkExt::close(&mut ws).await;
    Ok(said)
}

/// One look at the board after an install, for `update_fate`: a `hello` that takes the board from
/// no one (`yield`), ending within `within`. `welcome` and `busy` both say which firmware runs and
/// whether it is on trial (`busy` of an older firmware says nothing of it: `Mute`); a connection
/// that can't be made, or breaks, is `Absent`. This changes nothing on the board.
pub async fn look_at_board(
    link: &BoardLink,
    version: &str,
    computer: &str,
    within: Duration,
) -> Sighting {
    let who = Who {
        version,
        os: std::env::consts::OS,
        computer,
    };
    let looked = tokio::time::timeout(within, hello_once_to(link, &who)).await;
    let running = |firmware: Option<String>, trial| match firmware {
        Some(firmware) if !firmware.is_empty() => Sighting::Running { firmware, trial },
        _ => Sighting::Mute,
    };
    match looked {
        Ok(Ok(Ok(w))) => running(w.firmware, w.trial),
        Ok(Ok(Err(LinkError::Busy {
            firmware, trial, ..
        }))) => running(firmware, trial),
        // The board is up and turned the token away: it says nothing of its firmware.
        Ok(Ok(Err(LinkError::Refused(_)))) => Sighting::Mute,
        Ok(Ok(Err(_)) | Err(_)) | Err(_) => Sighting::Absent,
    }
}

/// After an install: does the board come back, and on which firmware? Signs in with `hello`
/// over the pinned connection until it is welcomed or `within` is up. `Ok(None)`: it came back
/// but told no version. This changes nothing on the board; it is only a read of `welcome`.
pub async fn board_firmware(
    link: &BoardLink,
    version: &str,
    computer: &str,
    within: Duration,
    retry_every: Duration,
) -> Result<Option<String>, String> {
    let deadline = tokio::time::Instant::now() + within;
    let who = Who {
        version,
        os: std::env::consts::OS,
        computer,
    };
    let mut last: String;
    loop {
        let attempt = async {
            match hello_once_to(link, &who).await? {
                Ok(w) => Ok(w.firmware),
                // Another companion has it: the token works and the board is up, but this
                // says nothing about the firmware.
                Err(LinkError::Busy { .. }) => Ok(None),
                Err(LinkError::Refused(code)) => {
                    Err(format!("the board refused the sign-in: {code}"))
                }
                Err(e) => Err(e.to_string()),
            }
        };
        // The whole attempt (connect, send, wait, close) ends at the deadline: a board that
        // keeps pinging and never answers must not hold this longer than `within`.
        match tokio::time::timeout_at(deadline, attempt).await {
            Ok(Ok(found)) => return Ok(found),
            Ok(Err(e)) => last = e,
            Err(_) => return Err("the board did not answer in time".to_string()),
        }
        if tokio::time::Instant::now() + retry_every >= deadline {
            return Err(last);
        }
        tokio::time::sleep(retry_every).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::Credentials;
    use crate::protocol::Message;
    use crate::secrets::Token;
    use crate::testing::{HttpRequest, fixture_cert, http_board};
    use std::sync::{Arc, Mutex};

    const GRANT: &str = "0123456789abcdef";

    fn creds(identity: &str) -> Credentials {
        Credentials {
            token: Token::new("s3cret-token"),
            pin: fixture_cert(identity),
        }
    }

    fn board(port: u16) -> BoardHttp {
        BoardHttp::new("127.0.0.1", port, creds("test"))
    }

    /// A fake image: magic, then an app descriptor with `version` at the offset the board uses.
    fn image(version: &str, len: usize) -> Vec<u8> {
        let mut im = vec![0u8; len.max(DESC_OFFSET + 80)];
        im[0] = ESP_IMAGE_MAGIC;
        im[DESC_OFFSET..DESC_OFFSET + 4].copy_from_slice(&APP_DESC_MAGIC.to_le_bytes());
        im[DESC_OFFSET + 16..DESC_OFFSET + 16 + version.len()].copy_from_slice(version.as_bytes());
        im
    }

    #[test]
    fn the_version_is_read_from_the_app_descriptor() {
        assert_eq!(
            image_version(&image("0.3.17", 200)).as_deref(),
            Some("0.3.17")
        );
        assert_eq!(
            image_version(&image("0.3.17+dirty-1_b", 200)).as_deref(),
            Some("0.3.17+dirty-1_b")
        );
        let mut no_magic = image("0.3.17", 200);
        no_magic[DESC_OFFSET] ^= 1;
        assert_eq!(image_version(&no_magic), None);
        assert_eq!(
            image_version(&image("0.3 17", 200)),
            None,
            "a space is not a version"
        );
        assert_eq!(image_version(&image("", 200)), None);
        assert_eq!(image_version(&[0xE9; 10]), None);
        let mut not_esp = image("0.3.17", 200);
        not_esp[0] = 0;
        assert_eq!(image_version(&not_esp), None);
    }

    #[test]
    fn a_signature_sector_is_recognised_only_where_the_signer_puts_it() {
        let mut im = vec![0u8; 3 * SIG_SECTOR];
        assert!(!is_signed(&im));
        im[2 * SIG_SECTOR] = SIG_MAGIC;
        im[2 * SIG_SECTOR + 1] = SIG_RSA;
        assert!(is_signed(&im));
        im.push(0);
        assert!(!is_signed(&im), "not a whole number of sectors");
        assert!(!is_signed(&[SIG_MAGIC, SIG_RSA]));
    }

    #[test]
    fn what_may_be_sent_is_checked_first() {
        assert_eq!(check_image(&[]), Err(ImageProblem::Empty));
        assert_eq!(check_image(b"MZ"), Err(ImageProblem::NotFirmware));
        assert_eq!(check_image(&image("1.0.0", 300)), Ok(()));
        // The magic byte alone is not enough: an app descriptor with a version must be there.
        assert_eq!(check_image(&[0xE9]), Err(ImageProblem::NotFirmware));
        assert_eq!(check_image(&[0xE9; 10]), Err(ImageProblem::NotFirmware));
        let mut bootloader = vec![0u8; 20_000];
        bootloader[0] = 0xE9; // a second-stage bootloader starts with the same magic
        assert_eq!(check_image(&bootloader), Err(ImageProblem::NotFirmware));
        assert_eq!(check_image(&image("", 300)), Err(ImageProblem::NotFirmware));
        let mut big = image("1.0.0", SLOT_BYTES + 1);
        assert_eq!(check_image(&big), Err(ImageProblem::TooBig(SLOT_BYTES + 1)));
        big.pop();
        assert_eq!(check_image(&big), Ok(()));
    }

    #[test]
    fn the_hash_is_sha256_in_lower_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    // ---- asking ---------------------------------------------------------------------------

    fn params() -> AskParams {
        AskParams {
            version: "0.3.17".into(),
            computer: "Laptop".into(),
            force: false,
            source: String::new(),
            sha256: Some("a".repeat(64)),
        }
    }

    async fn ask(port: u16, p: &AskParams) -> (Asked, usize) {
        let waits = Arc::new(Mutex::new(0usize));
        let w = waits.clone();
        let no = AtomicBool::new(false);
        let got = ask_board(
            &board(port),
            p,
            Duration::from_millis(10),
            &mut move || *w.lock().unwrap() += 1,
            &no,
        )
        .await;
        let n = *waits.lock().unwrap();
        (got, n)
    }

    /// A board that answers the request with `first` and then each poll from `states`.
    async fn asking(
        first: (u16, &'static str),
        states: Vec<&'static str>,
    ) -> (crate::testing::TlsServer, Arc<Mutex<Vec<HttpRequest>>>) {
        let log = Arc::new(Mutex::new(Vec::<HttpRequest>::new()));
        let seen = log.clone();
        let polls = Arc::new(Mutex::new(0usize));
        let server = http_board("test", move |r| {
            seen.lock().unwrap().push(r.clone());
            match r.path.as_str() {
                "/update/request" => (first.0, first.1.to_string()),
                "/update/status" => {
                    let mut n = polls.lock().unwrap();
                    let state = states.get(*n).copied().unwrap_or("asking");
                    *n += 1;
                    (200, format!(r#"{{"state":"{state}"}}"#))
                }
                _ => (404, String::new()),
            }
        })
        .await;
        (server, log)
    }

    fn asking_reply(state: &str, wait: &str) -> String {
        format!(r#"{{"id":"{GRANT}","state":"{state}"{wait}}}"#)
    }

    #[tokio::test]
    async fn the_board_is_asked_with_who_and_what() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let (server, log) = asking((200, body), vec![]).await;
        let (got, _) = ask(server.port, &params()).await;
        assert_eq!(got, Asked::Allowed(GRANT.into()));
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 1);
        let r = &log[0];
        assert_eq!(
            (r.method.as_str(), r.path.as_str()),
            ("POST", "/update/request")
        );
        assert_eq!(r.header("x-bureau-token"), Some("s3cret-token"));
        assert_eq!(r.header("x-bureau-computer"), Some("Laptop"));
        assert_eq!(r.header("x-bureau-version"), Some("0.3.17"));
        assert_eq!(r.header("x-bureau-sha256"), Some("a".repeat(64).as_str()));
        assert_eq!(r.header("x-bureau-force"), None);
        assert_eq!(r.header("x-bureau-source"), None);
        assert_eq!(r.header("content-length"), Some("0"));
    }

    #[tokio::test]
    async fn force_and_source_are_only_sent_when_asked_for() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let (server, log) = asking((200, body), vec![]).await;
        let mut p = params();
        p.force = true;
        p.source = "github".into();
        p.computer = "Zoë".into();
        ask(server.port, &p).await;
        let r = log.lock().unwrap()[0].clone();
        assert_eq!(r.header("x-bureau-force"), Some("1"));
        assert_eq!(r.header("x-bureau-source"), Some("github"));
        assert_eq!(
            r.header("x-bureau-computer"),
            Some("Zo?"),
            "headers are ASCII"
        );
    }

    #[tokio::test]
    async fn the_person_taps_allow_while_it_waits() {
        let body: &'static str =
            Box::leak(asking_reply("asking", r#","wait_s":60"#).into_boxed_str());
        let (server, log) = asking((200, body), vec!["asking", "asking", "allowed"]).await;
        let (got, waits) = ask(server.port, &params()).await;
        assert_eq!(got, Asked::Allowed(GRANT.into()));
        assert_eq!(waits, 1, "the person is told once");
        let log = log.lock().unwrap();
        assert_eq!(log.iter().filter(|r| r.path == "/update/status").count(), 3);
        let poll = log.iter().find(|r| r.path == "/update/status").unwrap();
        assert_eq!(poll.method, "GET");
        assert_eq!(poll.header("x-bureau-grant"), Some(GRANT));
    }

    #[tokio::test]
    async fn the_board_can_say_no_or_nobody() {
        let body: &'static str = Box::leak(asking_reply("asking", "").into_boxed_str());
        let (server, _) = asking((200, body), vec!["denied"]).await;
        assert_eq!(ask(server.port, &params()).await.0, Asked::Denied);
        let (server, _) = asking((200, body), vec!["timeout"]).await;
        assert_eq!(ask(server.port, &params()).await.0, Asked::Timeout);
        let (server, _) = asking((200, body), vec!["rubbish"]).await;
        assert!(
            matches!(ask(server.port, &params()).await.0, Asked::Error(m) if m.contains("forgot"))
        );
    }

    #[tokio::test(start_paused = false)]
    async fn nobody_answering_ends_when_the_boards_own_limit_and_the_slack_are_up() {
        // wait_s is clamped to at least 1 s; the slack is 15 s, so shrink time instead of waiting.
        let body: &'static str =
            Box::leak(asking_reply("asking", r#","wait_s":1"#).into_boxed_str());
        let (server, _) = asking((200, body), vec![]).await;
        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let no = AtomicBool::new(false);
        let got = tokio::time::timeout(
            Duration::from_secs(60),
            ask_board(
                &board(server.port),
                &params(),
                Duration::from_secs(1),
                &mut || {},
                &no,
            ),
        )
        .await
        .unwrap();
        assert_eq!(got, Asked::Timeout);
        assert!(
            started.elapsed() >= Duration::from_secs(16),
            "waited {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn the_boards_other_answers_are_named() {
        for (status, want) in [
            (404, Asked::Unsupported),
            (409, Asked::Busy),
            (429, Asked::Cooldown),
        ] {
            let (server, _) = asking((status, ""), vec![]).await;
            assert_eq!(ask(server.port, &params()).await.0, want, "{status}");
        }
        let (server, _) = asking((401, "bad s3cret-token"), vec![]).await;
        let (got, _) = ask(server.port, &params()).await;
        let Asked::Error(m) = got else {
            panic!("{got:?}")
        };
        assert!(m.contains("401") && !m.contains("s3cret-token"), "{m}");
    }

    #[tokio::test]
    async fn an_answer_that_makes_no_sense_is_not_believed() {
        for body in [
            "not json",
            "[]",
            r#"{"id":"x","state":"asking"}"#,
            r#"{"id":"0123456789ABCDEF","state":"allowed"}"#,
            r#"{"state":"allowed"}"#,
        ] {
            let (server, _) = asking((200, body), vec![]).await;
            assert!(
                matches!(ask(server.port, &params()).await.0, Asked::Error(_)),
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn a_board_that_is_gone_is_unreachable_and_nothing_is_queued() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let (got, _) = ask(port, &params()).await;
        let Asked::Unreachable(m) = got else {
            panic!("{got:?}")
        };
        assert!(m.contains("127.0.0.1"), "{m}");
    }

    #[tokio::test]
    async fn headers_that_could_split_a_request_never_leave() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let (server, log) = asking((200, body), vec![]).await;
        let mut p = params();
        p.computer = "a\r\nX-Evil: 1".into();
        assert!(matches!(ask(server.port, &p).await.0, Asked::Error(_)));
        let mut p = params();
        p.sha256 = Some("xyz".into());
        assert!(matches!(ask(server.port, &p).await.0, Asked::Error(_)));
        assert!(log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn another_certificate_is_not_asked_anything() {
        let body: &'static str = Box::leak(asking_reply("allowed", "").into_boxed_str());
        let log = Arc::new(Mutex::new(0));
        let n = log.clone();
        let server = http_board("other", move |_| {
            *n.lock().unwrap() += 1;
            (200, body.to_string())
        })
        .await;
        let (got, _) = ask(server.port, &params()).await;
        let Asked::Error(m) = got else {
            panic!("{got:?}")
        };
        assert!(m.contains("pair again"), "{m}");
        assert_eq!(
            *log.lock().unwrap(),
            0,
            "no request, so no token, reached it"
        );
    }

    #[tokio::test]
    async fn cancelling_stops_the_wait() {
        let body: &'static str = Box::leak(asking_reply("asking", "").into_boxed_str());
        let (server, _) = asking((200, body), vec![]).await;
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        let mut on_wait = move || c.store(true, Ordering::Relaxed);
        let got = ask_board(
            &board(server.port),
            &params(),
            Duration::from_millis(10),
            &mut on_wait,
            &cancel,
        )
        .await;
        assert_eq!(got, Asked::Cancelled);
        let before = AtomicBool::new(true);
        let none = ask_board(
            &board(server.port),
            &params(),
            Duration::from_millis(10),
            &mut || {},
            &before,
        )
        .await;
        assert_eq!(none, Asked::Cancelled);
    }

    // ---- uploading ------------------------------------------------------------------------

    async fn upload(port: u16, im: &[u8], grant: &str, force: bool) -> (Upload, Vec<usize>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        let no = AtomicBool::new(false);
        let got = post_image(
            &board(port),
            im,
            grant,
            force,
            Duration::from_secs(20),
            &mut move |n| s.lock().unwrap().push(n),
            &no,
        )
        .await;
        let v = seen.lock().unwrap().clone();
        (got, v)
    }

    #[tokio::test]
    async fn the_image_the_person_chose_is_sent_whole_with_the_grant() {
        let log = Arc::new(Mutex::new(Vec::<HttpRequest>::new()));
        let seen = log.clone();
        let server = http_board("test", move |r| {
            seen.lock().unwrap().push(r);
            (200, "ok, restarting".to_string())
        })
        .await;
        let im = image("0.3.18", 100_000);
        let (got, progress) = upload(server.port, &im, GRANT, true).await;
        assert_eq!(got, Upload::Installed("ok, restarting".into()));
        let r = log.lock().unwrap()[0].clone();
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/update"));
        assert_eq!(r.body, im);
        assert_eq!(r.header("x-bureau-grant"), Some(GRANT));
        assert_eq!(r.header("x-bureau-force"), Some("1"));
        assert_eq!(r.header("x-bureau-token"), Some("s3cret-token"));
        assert_eq!(r.header("content-type"), Some("application/octet-stream"));
        assert_eq!(
            progress.last(),
            Some(&im.len()),
            "progress ends at the whole image"
        );
        assert!(progress.windows(2).all(|w| w[0] <= w[1]));
    }

    #[tokio::test]
    async fn a_legacy_board_gets_the_image_without_a_grant() {
        let log = Arc::new(Mutex::new(Vec::<HttpRequest>::new()));
        let seen = log.clone();
        let server = http_board("test", move |r| {
            seen.lock().unwrap().push(r);
            (200, String::new())
        })
        .await;
        let (got, _) = upload(server.port, &image("0.1.0", 500), "", false).await;
        assert_eq!(got, Upload::Installed("done".into()));
        let r = log.lock().unwrap()[0].clone();
        assert_eq!(r.header("x-bureau-grant"), None);
        assert_eq!(r.header("x-bureau-force"), None);
    }

    #[tokio::test]
    async fn the_boards_refusals_and_failures_are_told_apart() {
        for (status, kind) in [
            (400, "rejected"),
            (401, "rejected"),
            (403, "rejected"),
            (409, "rejected"),
            (500, "failed"),
            (503, "failed"),
        ] {
            let server =
                http_board("test", move |_| (status, "no way s3cret-token".to_string())).await;
            let (got, _) = upload(server.port, &image("1", 300), GRANT, false).await;
            let (name, text) = match got {
                Upload::Rejected(t) => ("rejected", t),
                Upload::Failed(t) => ("failed", t),
                other => panic!("{other:?}"),
            };
            assert_eq!(name, kind, "{status}");
            assert!(
                text.contains(&status.to_string()) && !text.contains("s3cret-token"),
                "{text}"
            );
        }
    }

    #[tokio::test]
    async fn a_bad_grant_is_not_sent() {
        let server = http_board("test", |_| panic!("must not be reached")).await;
        let (got, _) = upload(server.port, &image("1", 300), "../x", false).await;
        assert_eq!(got, Upload::Failed("invalid update grant".into()));
    }

    #[tokio::test]
    async fn a_connection_that_breaks_mid_upload_is_a_failure_not_an_install() {
        use tokio::io::AsyncReadExt;
        let server = crate::testing::tls_server("test", |mut conn| async move {
            let mut piece = [0u8; 1024];
            let _ = conn.read(&mut piece).await;
            // hang up without answering
        })
        .await;
        let (got, _) = upload(server.port, &image("1", 200_000), GRANT, false).await;
        assert!(matches!(got, Upload::Failed(_)), "{got:?}");
    }

    // ---- after the install ----------------------------------------------------------------

    async fn welcoming(firmware: Option<&'static str>) -> crate::testing::TlsServer {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Ws;
        crate::testing::tls_server("test", move |conn| async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else {
                return;
            };
            let Some(Ok(Ws::Text(_))) = ws.next().await else {
                return;
            };
            let data = match firmware {
                Some(f) => serde_json::json!({"firmware": f}),
                None => serde_json::json!({}),
            };
            let m = Message::new("welcome", data.as_object().unwrap().clone());
            let _ = ws.send(Ws::text(m.encode())).await;
            let _ = ws.close(None).await;
        })
        .await
    }

    #[tokio::test]
    async fn after_an_install_the_board_says_which_firmware_it_runs() {
        let server = welcoming(Some("0.3.18")).await;
        let got = board_firmware(
            &BoardLink::with_credentials("127.0.0.1", server.port, creds("test")),
            "0.3.0",
            "PC",
            Duration::from_secs(5),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(got, Ok(Some("0.3.18".into())));
        let server = welcoming(None).await;
        let got = board_firmware(
            &BoardLink::with_credentials("127.0.0.1", server.port, creds("test")),
            "0.3.0",
            "PC",
            Duration::from_secs(5),
            Duration::from_millis(50),
        )
        .await;
        assert_eq!(got, Ok(None));
    }

    #[tokio::test]
    async fn a_board_that_pings_and_never_answers_is_given_up_on_at_the_deadline() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as Ws;
        let server = crate::testing::tls_server("test", |conn| async move {
            let Ok(mut ws) = tokio_tungstenite::accept_async(conn).await else {
                return;
            };
            let Some(Ok(Ws::Text(_))) = ws.next().await else {
                return;
            };
            // Each ping restarts the 5 s wait for a frame, so only the deadline can end this.
            loop {
                if ws.send(Ws::Ping(Vec::new().into())).await.is_err() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        let started = std::time::Instant::now();
        let got = board_firmware(
            &BoardLink::with_credentials("127.0.0.1", server.port, creds("test")),
            "0.3.0",
            "PC",
            Duration::from_millis(800),
            Duration::from_millis(100),
        )
        .await;
        assert!(got.is_err(), "{got:?}");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_board_that_never_comes_back_is_reported_after_the_time_given() {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let started = std::time::Instant::now();
        let got = board_firmware(
            &BoardLink::with_credentials("127.0.0.1", port, creds("test")),
            "0.3.0",
            "PC",
            Duration::from_millis(400),
            Duration::from_millis(100),
        )
        .await;
        assert!(got.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
